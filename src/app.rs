//! The window: events in, frames out.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::raw_window_handle::HasWindowHandle;
use winit::window::{Window, WindowId};

use crate::gpu::{self, Filter, Gpu, GpuError, TextureId, Vertex};
use crate::timings::mark;

/// What is behind the picture.
const BACKGROUND: [f32; 4] = [0.07, 0.07, 0.07, 1.0];
/// How long the first file stays before `--then` opens the second one: long enough for the first to settle.
const BEFORE_THEN: Duration = Duration::from_millis(500);

/// What the command line asked for.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The file to open.
    pub file: Option<PathBuf>,
    /// A second file, opened once the first one shows. It measures opening a file in a running app.
    pub then: Option<PathBuf>,
    /// Print how long each step took.
    pub timings: bool,
    /// Quit once everything asked for has been shown.
    pub exit_after_first_frame: bool,
}

/// Wakes the window's thread when another thread has something for it.
#[derive(Clone, Copy, Debug)]
struct Wake;

/// A decoded picture: width, height, premultiplied RGBA.
type Pixels = (u32, u32, Vec<u8>);

/// Opens the window and runs until it is closed.
pub fn run(options: Options) -> Result<(), String> {
    let event_loop = EventLoop::<Wake>::with_user_event().build().map_err(|e| e.to_string())?;
    let mut app = App::new(options, event_loop.create_proxy());
    // (the decoder starts before the window exists: neither needs the other)
    if let Some(file) = app.options.file.clone() {
        app.open(&file);
    }
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    app.failed.map_or(Ok(()), Err)
}

/// Reads a picture. Replaced by `image::decode` once that exists.
fn decode(path: &Path) -> Result<Pixels, String> {
    let picture = image::ImageReader::open(path).and_then(|r| r.with_guessed_format()).map_err(|e| e.to_string())?;
    let mut pixels = picture.decode().map_err(|e| e.to_string())?.into_rgba8();
    for pixel in pixels.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel.0[..3] {
            *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
    Ok((pixels.width(), pixels.height(), pixels.into_raw()))
}

/// The window's first size: the picture's own, at most 80% of the screen.
fn first_size(picture: (u32, u32), screen: (u32, u32)) -> PhysicalSize<u32> {
    let scale = (screen.0 as f32 * 0.8 / picture.0 as f32).min(screen.1 as f32 * 0.8 / picture.1 as f32).min(1.0);
    PhysicalSize::new((picture.0 as f32 * scale).round() as u32, (picture.1 as f32 * scale).round() as u32)
}

struct App {
    options: Options,
    proxy: EventLoopProxy<Wake>,
    // (dropped in this order: the surface has to go before its window)
    gpu: Option<Box<dyn Gpu>>,
    window: Option<Window>,
    decoded: (Sender<Result<Pixels, String>>, Receiver<Result<Pixels, String>>),
    picture: Option<(TextureId, u32, u32)>,
    /// When `--then` is due.
    then_at: Option<Instant>,
    /// Why the app had to stop.
    failed: Option<String>,
}

impl App {
    fn new(options: Options, proxy: EventLoopProxy<Wake>) -> App {
        App { options, proxy, gpu: None, window: None, decoded: channel(), picture: None, then_at: None, failed: None }
    }

    /// Starts opening a file on another thread.
    fn open(&mut self, path: &Path) {
        mark("requested");
        let (path, proxy, sender) = (path.to_owned(), self.proxy.clone(), self.decoded.0.clone());
        std::thread::spawn(move || {
            let picture = decode(&path);
            mark("decoded");
            let _ = sender.send(picture);
            let _ = proxy.send_event(Wake);
        });
    }

    /// Makes the window, hidden until there is something in it, so no empty frame flashes up.
    fn make_window(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        #[allow(unused_mut)]
        let mut attributes = Window::default_attributes()
            .with_title("RustMedia")
            .with_decorations(false)
            .with_visible(false)
            .with_inner_size(PhysicalSize::new(1280, 720));
        #[cfg(windows)]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attributes = attributes.with_undecorated_shadow(true);
        }
        let window = event_loop.create_window(attributes).map_err(|e| e.to_string())?;
        mark("window");
        let handle = window.window_handle().map_err(|e| e.to_string())?.as_raw();
        let size = window.inner_size();
        self.gpu = Some(gpu::create(handle, size.width, size.height).map_err(|e| e.to_string())?);
        mark("device");
        self.window = Some(window);
        Ok(())
    }

    /// Takes a finished picture, sizes the window to the first one, and shows it.
    fn take_picture(&mut self, (w, h, rgba): Pixels) -> Result<(), GpuError> {
        let (Some(window), Some(gpu)) = (&self.window, &mut self.gpu) else { return Ok(()) };
        let texture = gpu.create_texture(w, h, &rgba, true)?;
        if let Some((old, ..)) = self.picture.replace((texture, w, h)) {
            gpu.destroy_texture(old);
        } else if let Some(monitor) = window.current_monitor() {
            let (screen, corner) = (monitor.size(), monitor.position());
            let size = first_size((w, h), (screen.width, screen.height));
            let _ = window.request_inner_size(size);
            let middle = |start: i32, screen: u32, size: u32| start + (screen.saturating_sub(size) / 2) as i32;
            window.set_outer_position(winit::dpi::PhysicalPosition::new(
                middle(corner.x, screen.width, size.width),
                middle(corner.y, screen.height, size.height),
            ));
        }
        self.redraw()?;
        self.shown();
        Ok(())
    }

    /// Draws one frame.
    fn redraw(&mut self) -> Result<(), GpuError> {
        let (Some(window), Some(gpu)) = (&self.window, &mut self.gpu) else { return Ok(()) };
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(()); // minimised
        }
        gpu.resize(size.width, size.height)?;
        gpu.begin_frame(BACKGROUND)?;
        if let Some((texture, w, h)) = self.picture {
            let (window_w, window_h) = (size.width as f32, size.height as f32);
            let scale = (window_w / w as f32).min(window_h / h as f32).min(1.0);
            let (w, h) = ((w as f32 * scale).round(), (h as f32 * scale).round());
            let (x, y) = (((window_w - w) / 2.0).floor(), ((window_h - h) / 2.0).floor());
            let corner = |px, py, u, v| Vertex { pos: [px, py], uv: [u, v], color: [255; 4] };
            let corners = [corner(x, y, 0.0, 0.0), corner(x + w, y, 1.0, 0.0), corner(x + w, y + h, 1.0, 1.0), corner(x, y + h, 0.0, 1.0)];
            gpu.draw(texture, &corners, &[0, 1, 2, 0, 2, 3], None, Filter::Linear);
        }
        gpu.present()
    }

    /// The file asked for is on screen: shows the window the first time, and goes on to `--then` or the end.
    fn shown(&mut self) {
        if let Some(window) = &self.window {
            window.set_visible(true);
        }
        mark("presented");
        if self.options.then.is_some() {
            self.then_at = Some(Instant::now() + BEFORE_THEN);
        } else if self.options.exit_after_first_frame {
            self.then_at = Some(Instant::now());
        }
    }

    /// Stops the app when something it cannot do without failed.
    fn check(&mut self, event_loop: &ActiveEventLoop, result: Result<(), String>) {
        if let Err(message) = result {
            self.failed = Some(message);
            event_loop.exit();
        }
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            let result = self.make_window(event_loop);
            self.check(event_loop, result);
        }
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, _cause: StartCause) {
        if self.then_at.is_some_and(|at| Instant::now() >= at) {
            self.then_at = None;
            match self.options.then.take() {
                Some(file) => self.open(&file),
                None => event_loop.exit(),
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, _: Wake) {
        while let Ok(result) = self.decoded.1.try_recv() {
            let result = result.and_then(|picture| self.take_picture(picture).map_err(|e| e.to_string()));
            self.check(event_loop, result);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && event.logical_key == Key::Named(NamedKey::Escape) =>
            {
                event_loop.exit();
            }
            WindowEvent::RedrawRequested => {
                let result = self.redraw().map_err(|e| e.to_string());
                self.check(event_loop, result);
            }
            WindowEvent::Resized(_) => {
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(self.then_at.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}
