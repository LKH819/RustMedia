//! The window: events in, frames out.

use std::path::{Path, PathBuf};
use std::sync::Arc;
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
use crate::media::{MediaKind, kind_of};
use crate::timings::{self, mark};
use crate::video::{Command, Player};

/// What is behind the picture.
const BACKGROUND: [f32; 4] = [0.07, 0.07, 0.07, 1.0];
/// How long the first file stays before `--then` opens the second one: long enough for the first to settle.
const BEFORE_THEN: Duration = Duration::from_millis(500);
/// A video that takes longer than this to show its first frame gets its window without one.
const SHOW_ANYWAY: Duration = Duration::from_millis(500);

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
    /// Quit this long after the first file shows, for measuring playback.
    pub exit_after: Option<Duration>,
    /// Start without sound.
    pub mute: bool,
}

/// Wakes the window's thread when another thread has something for it.
#[derive(Clone, Copy, Debug)]
struct Wake;

/// A decoded picture: width, height, premultiplied RGBA.
type Pixels = (u32, u32, Vec<u8>);

/// What the decoding thread sends back.
type Decoded = Result<Pixels, String>;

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

/// How evenly frames came, for `--timings`.
#[derive(Default)]
struct Pace {
    frames: u32,
    first: Option<Instant>,
    last: Option<Instant>,
    longest_gap: Duration,
}

impl Pace {
    /// Counts a video frame that was just presented.
    fn count(&mut self) {
        let now = Instant::now();
        if let Some(last) = self.last {
            self.longest_gap = self.longest_gap.max(now - last);
        }
        self.first.get_or_insert(now);
        self.last = Some(now);
        self.frames += 1;
    }

    /// Prints what was counted, with how mpv decoded and what it left out.
    fn print(&self, player: &Player) {
        let (Some(first), Some(last), Some(_)) = (self.first, self.last, timings::elapsed()) else { return };
        let rate = f64::from(self.frames.saturating_sub(1)) / (last - first).as_secs_f64().max(0.001);
        let state = player.state();
        println!(
            "played {} frames at {rate:.2} a second, longest gap {:.1} ms, dropped {}, decoder {}",
            self.frames,
            self.longest_gap.as_secs_f64() * 1000.0,
            state.dropped_frames,
            state.hardware_decoder.as_deref().unwrap_or("software"),
        );
    }
}

struct App {
    options: Options,
    proxy: EventLoopProxy<Wake>,
    // (dropped in this order: mpv lets go of the surface, and the surface has to go before its window)
    /// Made when the first video is opened, never for an image.
    player: Option<Player>,
    gpu: Option<Box<dyn Gpu>>,
    window: Option<Window>,
    decoded: (Sender<Decoded>, Receiver<Decoded>),
    picture: Option<(TextureId, u32, u32)>,
    /// What the window shows: the picture above, or mpv's video.
    showing_video: bool,
    /// A video was asked for and has not shown yet, since when.
    video_since: Option<Instant>,
    /// mpv has a frame that is not on screen yet.
    frame_due: bool,
    /// The window has the size of its first file. Later files do not change it.
    sized: bool,
    /// A white pixel, for plain shapes.
    white: Option<TextureId>,
    pace: Pace,
    /// When `--then` is due.
    then_at: Option<Instant>,
    /// Why the app had to stop.
    failed: Option<String>,
}

impl App {
    fn new(options: Options, proxy: EventLoopProxy<Wake>) -> App {
        App {
            options,
            proxy,
            player: None,
            gpu: None,
            window: None,
            decoded: channel(),
            picture: None,
            showing_video: false,
            video_since: None,
            frame_due: false,
            sized: false,
            white: None,
            pace: Pace::default(),
            then_at: None,
            failed: None,
        }
    }

    /// Starts opening a file on another thread.
    fn open(&mut self, path: &Path) {
        mark("requested");
        if kind_of(path) == Some(MediaKind::Video) {
            let (proxy, mute) = (self.proxy.clone(), self.options.mute);
            let player = self.player.get_or_insert_with(|| {
                let player = Player::load(Arc::new(move || {
                    let _ = proxy.send_event(Wake);
                }));
                if mute {
                    player.send(Command::SetMute(true));
                }
                player
            });
            player.send(Command::Open(path.to_owned()));
            self.video_since = Some(Instant::now());
            self.frame_due = false;
            return;
        }
        if let Some(player) = &self.player {
            player.send(Command::Stop);
        }
        self.video_since = None;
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
        let mut gpu = gpu::create(handle, size.width, size.height).map_err(|e| e.to_string())?;
        self.white = Some(gpu.create_texture(1, 1, &[255; 4], false).map_err(|e| e.to_string())?);
        self.gpu = Some(gpu);
        mark("device");
        self.window = Some(window);
        Ok(())
    }

    /// Gives the window the size of the first file, in the middle of the screen.
    fn size_window(&mut self, media: (u32, u32)) {
        let Some(window) = self.window.as_ref().filter(|_| !self.sized) else { return };
        self.sized = true;
        let Some(monitor) = window.current_monitor() else { return };
        let (screen, corner) = (monitor.size(), monitor.position());
        let size = first_size(media, (screen.width, screen.height));
        let _ = window.request_inner_size(size);
        let middle = |start: i32, screen: u32, size: u32| start + (screen.saturating_sub(size) / 2) as i32;
        window.set_outer_position(winit::dpi::PhysicalPosition::new(
            middle(corner.x, screen.width, size.width),
            middle(corner.y, screen.height, size.height),
        ));
    }

    /// Takes in what mpv reported, and draws its new frame if there is one.
    fn update_video(&mut self) -> Result<(), String> {
        let (Some(player), Some(gpu)) = (&mut self.player, &self.gpu) else { return Ok(()) };
        if player.ready() && !player.attached() {
            mark("mpv loaded");
            player.attach(&gpu.video_target())?;
        }
        let state = player.state();
        if let Some(error) = state.error {
            return Err(error);
        }
        self.frame_due |= player.frame_ready();
        if let (Some(_), Some(size)) = (self.video_since, state.size) {
            self.video_since = None;
            self.showing_video = true;
            self.pace = Pace::default();
            self.size_window(size);
            self.redraw().map_err(|e| e.to_string())?;
            mark("first video frame");
            self.shown();
        } else if self.frame_due && (self.showing_video || self.video_since.is_some()) {
            // Always drawn as soon as it is announced, also before the window shows: mpv waits for each frame to be taken.
            self.showing_video = true;
            self.redraw().map_err(|e| e.to_string())?;
        } else if let Some(window) = &self.window
            && self.video_since.is_some_and(|since| since.elapsed() >= SHOW_ANYWAY)
        {
            window.set_visible(true);
        }
        Ok(())
    }

    /// Takes a finished picture, sizes the window to the first one, and shows it.
    fn take_picture(&mut self, (w, h, rgba): Pixels) -> Result<(), GpuError> {
        let Some(gpu) = &mut self.gpu else { return Ok(()) };
        let texture = gpu.create_texture(w, h, &rgba, true)?;
        if let Some((old, ..)) = self.picture.replace((texture, w, h)) {
            gpu.destroy_texture(old);
        }
        self.showing_video = false;
        self.size_window((w, h));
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
        if let Some(player) = self.player.as_mut().filter(|_| self.showing_video) {
            player.render(&gpu.video_target()).map_err(GpuError::Other)?;
            // (a plain progress bar until the real controls exist: it shows that drawing over the video works)
            let state = player.state();
            let done = if state.duration > 0.0 { (state.position / state.duration).clamp(0.0, 1.0) as f32 } else { 0.0 };
            let (w, h) = (size.width as f32, size.height as f32);
            let mut bar = |width: f32, color: [u8; 4]| {
                let corner = |x, y| Vertex { pos: [x, y], uv: [0.5, 0.5], color };
                let corners = [corner(0.0, h - 8.0), corner(width, h - 8.0), corner(width, h), corner(0.0, h)];
                if let Some(white) = self.white {
                    gpu.draw(white, &corners, &[0, 1, 2, 0, 2, 3], None, Filter::Linear);
                }
            };
            bar(w, [60, 60, 60, 160]);
            bar(w * done, [255, 255, 255, 255]);
            gpu.present()?;
            player.swapped();
            if std::mem::take(&mut self.frame_due) {
                self.pace.count();
            }
            return Ok(());
        }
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
        } else if let Some(after) = self.options.exit_after {
            self.then_at = Some(Instant::now() + after);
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
        if self.video_since.is_some_and(|since| since.elapsed() >= SHOW_ANYWAY) {
            let result = self.update_video();
            self.check(event_loop, result);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, _: Wake) {
        while let Ok(result) = self.decoded.1.try_recv() {
            let result = result.and_then(|picture| self.take_picture(picture).map_err(|e| e.to_string()));
            self.check(event_loop, result);
        }
        let result = self.update_video();
        self.check(event_loop, result);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && event.logical_key == Key::Named(NamedKey::Escape) =>
            {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && event.logical_key == Key::Named(NamedKey::Space) =>
            {
                if let Some(player) = &self.player {
                    player.send(Command::TogglePlay);
                }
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
        // (a video that is still opening is looked at once more when its time is up, then only when mpv reports something)
        let show_anyway = self.video_since.map(|since| since + SHOW_ANYWAY).filter(|at| *at > Instant::now());
        let next = [self.then_at, show_anyway].into_iter().flatten().min();
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(player) = &self.player {
            self.pace.print(player);
        }
    }
}
