//! The window: events in, frames out. What is open, and what an action does to it, is [`Session`]'s.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, PhysicalPosition, PhysicalSize, Position};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState};
use winit::monitor::MonitorHandle;
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::raw_window_handle::HasWindowHandle;
use winit::window::{CursorIcon, Fullscreen, ResizeDirection, Window, WindowId};

use crate::actions::{Action, VOLUME_STEP};
use crate::gpu::{self, Gpu, GpuError, Prepared, TextureId, Vertex};
use crate::image::Picture;
use crate::keys::{Caught, caught, main_and_system};
use crate::media::MediaKind;
use crate::overlay::Overlay;
use crate::platform::UpdateNews;
use crate::session::{Layer, SHOW_ANYWAY, Session, Shown};
use crate::settings::{Category, Last, LastWindow, Notches, Place, Startup, Store, Switch, whole_notches};
use crate::timings::{self, mark};
use crate::ui::{AutoHide, Panel, TITLE_HEIGHT, UiModel};
use crate::video::Player;
use crate::view::{Area, initial_window_size, part_of_screen, remembered_window_size};

/// What is behind the picture.
const BACKGROUND: [f32; 4] = [0.07, 0.07, 0.07, 1.0];
/// The window's size when its first file has none, because it could not be opened.
const PLAIN_SIZE: (u32, u32) = (960, 540);
/// How long the first file stays before `--then` opens the second one: long enough for the first to settle.
const BEFORE_THEN: Duration = Duration::from_millis(500);
/// How far from the window's edge the mouse still takes hold of it, in points.
const EDGE: f64 = 6.0;
/// A press that moves further than this is a drag, in points.
const DRAG_FROM: f64 = 4.0;
/// Two clicks within this time are a double-click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// The settings say how the window starts. They are read long before that, and later than this it starts without them.
const FOR_SETTINGS: Duration = Duration::from_millis(100);

/// If ending takes longer than this, something is stuck, and the process is ended from outside.
const LAST_MOMENT: Duration = Duration::from_secs(3);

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
enum Wake {
    /// A file, a picture or mpv has come further.
    Update,
    /// The controls look different now.
    Redraw,
    /// The settings were read or saved.
    Settings,
    /// Finder or the menu bar asked for something.
    #[cfg(target_os = "macos")]
    Asked,
}

/// Opens the window and runs until it is closed.
pub fn run(options: Options) -> Result<(), String> {
    crate::platform::note_open_window();
    let prepared = gpu::prepare();
    let mut builder = EventLoop::<Wake>::with_user_event();
    #[cfg(target_os = "macos")]
    winit::platform::macos::EventLoopBuilderExtMacOS::with_default_menu(&mut builder, false);
    let event_loop = builder.build().map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    {
        let proxy = event_loop.create_proxy();
        crate::platform::connect(move || _ = proxy.send_event(Wake::Asked));
    }
    let mut app = App::new(options, event_loop.create_proxy(), prepared);
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    app.failed.map_or(Ok(()), Err)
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
            "played {} frames at {rate:.2} a second, longest gap {:.1} ms, dropped {}, sound off by {:.0} ms, decoder {}",
            self.frames,
            self.longest_gap.as_secs_f64() * 1000.0,
            state.dropped_frames,
            state.sync * 1000.0,
            state.hardware_decoder.as_deref().unwrap_or("software"),
        );
    }
}

/// The window's drawing surface, and the pictures that are on the graphics card.
struct Canvas {
    gpu: Box<dyn Gpu>,
    /// Pictures with their texture and the frame that is in it.
    textures: Vec<(Arc<Picture>, TextureId, usize)>,
}

impl Canvas {
    fn new(prepared: Prepared, window: &Window) -> Result<Canvas, GpuError> {
        let handle = window.window_handle().map_err(|e| GpuError::Other(e.to_string()))?.as_raw();
        let size = window.inner_size();
        Ok(Canvas { gpu: gpu::create(prepared, handle, size.width, size.height)?, textures: Vec::new() })
    }

    /// The texture with this frame of the picture, made now if there is none.
    fn texture(&mut self, picture: &Arc<Picture>, frame: usize) -> Result<TextureId, GpuError> {
        let pixels = &picture.frames[frame];
        if let Some((_, texture, shows)) = self.textures.iter_mut().find(|(other, ..)| Arc::ptr_eq(other, picture)) {
            if *shows != frame {
                self.gpu.update_texture(*texture, 0, 0, pixels.width, pixels.height, &pixels.rgba)?;
                *shows = frame;
            }
            return Ok(*texture);
        }
        // (an animation's texture changes all the time, and only ones without smaller copies can)
        let still = picture.frames.len() == 1;
        let texture = self.gpu.create_texture(pixels.width, pixels.height, &pixels.rgba, still)?;
        self.textures.push((picture.clone(), texture, frame));
        Ok(texture)
    }

    /// Frees the textures of all other pictures.
    fn keep_only(&mut self, pictures: &[Arc<Picture>]) {
        self.textures.retain(|(picture, texture, _)| {
            let wanted = pictures.iter().any(|other| Arc::ptr_eq(other, picture));
            if !wanted {
                self.gpu.destroy_texture(*texture);
            }
            wanted
        });
    }

    fn draw(&mut self, layer: &Layer) -> Result<(), GpuError> {
        let texture = self.texture(&layer.picture, layer.frame)?;
        let [a, b, c, d] = layer.corners;
        let corner = |pos, uv| Vertex { pos, uv, color: [255; 4] };
        let corners = [corner(a, [0.0, 0.0]), corner(b, [1.0, 0.0]), corner(c, [1.0, 1.0]), corner(d, [0.0, 1.0])];
        self.gpu.draw(texture, &corners, &[0, 1, 2, 0, 2, 3], None, layer.filter);
        Ok(())
    }
}

/// What the left button went down on.
#[derive(Clone, Copy, PartialEq)]
enum Hold {
    /// A button, a slider, a menu.
    Control,
    Title,
    Picture,
    /// The picture, which moves with the mouse now.
    Panning,
}

/// What the mouse is doing.
#[derive(Default)]
struct Mouse {
    /// `None` until it is known, and while it is outside.
    at: Option<PhysicalPosition<f64>>,
    /// What the left button holds since when it went down where, until it goes up or the drag is the system's.
    pressed: Option<(Hold, PhysicalPosition<f64>)>,
    last_click: Option<(Instant, PhysicalPosition<f64>)>,
    /// What the wheel turned since the last whole notch.
    notches: Notches,
}

/// Whether two places are further apart than `points`.
fn apart(a: PhysicalPosition<f64>, b: PhysicalPosition<f64>, points: f64, scale: f64) -> bool {
    (a.x - b.x).hypot(a.y - b.y) > points * scale
}

/// The pixels in one unit of the desktop. Windows lays its screens out in pixels. A Mac does it in points: counted in pixels, a
/// Retina screen would lie over the ones beside it.
fn desktop_unit(scale: f64) -> f64 {
    if cfg!(target_os = "macos") { scale } else { 1.0 }
}

/// A place on the desktop, for winit.
fn on_desktop(at: (i32, i32)) -> Position {
    if cfg!(target_os = "macos") { LogicalPosition::<i32>::from(at).into() } else { PhysicalPosition::<i32>::from(at).into() }
}

/// The whole screen, in the desktop's units.
fn screen_area(monitor: &MonitorHandle) -> Area {
    Area { corner: monitor.position().into(), size: monitor.size().into() }.in_units(desktop_unit(monitor.scale_factor()))
}

/// Where the window is, in the desktop's units.
fn window_area(window: &Window) -> Option<Area> {
    let area = Area { corner: window.outer_position().ok()?.into(), size: window.inner_size().into() };
    Some(area.in_units(desktop_unit(window.scale_factor())))
}

struct App {
    options: Options,
    proxy: EventLoopProxy<Wake>,
    // (dropped in this order: mpv lets go of the surface, and the surface has to go before its window)
    session: Option<Session>,
    canvas: Option<Canvas>,
    /// The first canvas's device, started before the window.
    prepared: Option<Prepared>,
    window: Option<Window>,
    /// The title bar and controls. Made when they first show, so that a first picture does not wait for them.
    overlay: Option<Overlay>,
    auto_hide: AutoHide,
    /// How visible they were when last drawn.
    opacity: f32,
    /// When they have to be drawn again.
    overlay_at: Option<Instant>,
    /// What was asked for with them, to be done after drawing.
    actions: Vec<Action>,
    settings: Store,
    /// Their panel is open.
    settings_open: bool,
    /// The tab it shows, or will show.
    category: Category,
    /// The shortcut that gets the next key. Only while the panel is open.
    catching: Option<usize>,
    /// What came of looking for a newer version, once that was asked for. Another thread writes it.
    update_news: Arc<Mutex<Option<UpdateNews>>>,
    modifiers: ModifiersState,
    mouse: Mouse,
    /// The screen is kept on.
    awake: bool,
    /// mpv has a frame that is not on screen yet.
    frame_due: bool,
    /// The window is on the screen.
    visible: bool,
    /// It has the size of its first file. Later files do not change it.
    sized: bool,
    /// Where the program itself put the window.
    placed: Option<Area>,
    /// How large the window is when it is neither maximized nor fullscreen, and whether it is maximized. For the next start.
    last_window: Option<LastWindow>,
    /// Where its middle is, once someone has moved it. For the next start too.
    last_place: Option<Place>,
    pace: Pace,
    /// When `--then` is due.
    then_at: Option<Instant>,
    /// Why the app had to stop.
    failed: Option<String>,
}

impl App {
    fn new(options: Options, proxy: EventLoopProxy<Wake>, prepared: Prepared) -> App {
        let redraw = proxy.clone();
        let settings = Store::open(crate::platform::settings_file(), Arc::new(move || _ = redraw.send_event(Wake::Settings)));
        App {
            settings,
            settings_open: false,
            category: Category::default(),
            catching: None,
            update_news: Arc::default(),
            options,
            proxy,
            prepared: Some(prepared),
            session: None,
            canvas: None,
            window: None,
            overlay: None,
            auto_hide: AutoHide::default(),
            opacity: 0.0,
            overlay_at: None,
            actions: Vec::new(),
            awake: false,
            modifiers: ModifiersState::empty(),
            mouse: Mouse::default(),
            frame_due: false,
            visible: false,
            sized: false,
            placed: None,
            last_window: None,
            last_place: None,
            pace: Pace::default(),
            then_at: None,
            failed: None,
        }
    }

    /// Starts opening the file, then makes the window: neither has to wait for the other.
    fn start(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            crate::platform::make_menu();
            // (a file that the program was started for comes this way, and not on the command line)
            if let Some(crate::platform::Request::Open(file)) = crate::platform::asked() {
                self.options.file = Some(file);
            }
        }
        let proxy = self.proxy.clone();
        let wake = Arc::new(move || {
            let _ = proxy.send_event(Wake::Update);
        });
        let decode = Arc::new(|path: &std::path::Path, fit| {
            let picture = crate::image::decode(path, fit);
            mark(if fit.is_some() { "decoded" } else { "decoded in full" });
            picture
        });
        self.settings.wait(FOR_SETTINGS);
        // The screen that the last window was on, if it is still there.
        let last = self.settings.last();
        let last_screen = last.place.and_then(|Place(x, y)| event_loop.available_monitors().find(|monitor| screen_area(monitor).contains((x, y))));
        let screen = last_screen.clone().or_else(|| event_loop.primary_monitor()).or_else(|| event_loop.available_monitors().next());
        let scale = screen.as_ref().map_or(1.0, |monitor| monitor.scale_factor());
        let screen = screen.map_or((1920, 1080), |monitor| monitor.size().into());
        // (the first picture is made for this size, before the window is there)
        let room = match (self.settings.get().startup, last.window) {
            (Startup::Maximized | Startup::Fullscreen, _) | (Startup::Last, Some(LastWindow { maximized: true, .. })) => screen,
            (Startup::Last, Some(last)) => remembered_window_size(last.size, screen, scale),
            _ => part_of_screen(screen),
        };
        let mut session = Session::new(room, decode, Box::new(Player::load), wake);
        if let Some(sound) = last.sound {
            session.set_sound(sound);
        }
        session.set_repeat(self.settings.get().repeat == Switch::On);
        if self.options.mute {
            session.mute();
        }
        session.only_first(true);
        if let Some(file) = &self.options.file {
            session.open(file, Instant::now());
        }
        self.session = Some(session);

        // Hidden until there is something in it, so no empty frame flashes up.
        let mut attributes = Window::default_attributes()
            .with_title("RustMedia")
            .with_decorations(false)
            .with_visible(false)
            .with_inner_size(PhysicalSize::new(PLAIN_SIZE.0, PLAIN_SIZE.1));
        let corner = last_screen.map(|monitor| on_desktop(screen_area(&monitor).corner));
        if let Some(corner) = corner {
            attributes = attributes.with_position(corner);
        }
        #[cfg(windows)]
        {
            use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
            // (the icon that the program has in Explorer, see build.rs)
            let icon = winit::window::Icon::from_resource(1, None).ok();
            attributes = attributes.with_undecorated_shadow(true).with_window_icon(icon);
        }
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::WindowAttributesExtMacOS;
            // It looks the same as without a frame, and macOS does the rest: the edges can be dragged, and it can be asked whether
            // it is maximized without changing it.
            attributes = attributes.with_decorations(true).with_fullsize_content_view(true);
            attributes = attributes.with_titlebar_transparent(true).with_title_hidden(true).with_titlebar_buttons_hidden(true);
            // In fullscreen macOS would lay its own title bar over this one's buttons when the mouse comes near.
            attributes = attributes.with_borderless_game(true);
        }
        let window = event_loop.create_window(attributes).map_err(|e| e.to_string())?;
        // (macOS makes every window on the main screen, whatever its position says)
        #[cfg(target_os = "macos")]
        if let Some(corner) = corner {
            window.set_outer_position(corner);
        }
        mark("window");
        let prepared = self.prepared.take().unwrap_or_else(gpu::prepare);
        self.canvas = Some(Canvas::new(prepared, &window).map_err(|e| e.to_string())?);
        mark("device");
        self.window = Some(window);
        if self.options.file.is_none() {
            self.appear(None);
        }
        Ok(())
    }

    /// Shows the window where the last one was, or in the middle of the screen, as large as the settings say. `media`: the size
    /// of its first file, if there is one yet.
    fn appear(&mut self, media: Option<(u32, u32)>) {
        let Some(window) = &self.window else { return };
        if self.sized || (self.visible && media.is_none()) {
            return;
        }
        let startup = self.settings.get().startup;
        let last = self.settings.last().window.filter(|_| startup == Startup::Last);
        // (a size that does not come from the file is right from the start)
        self.sized = media.is_some() || last.is_some() || matches!(startup, Startup::Maximized | Startup::Fullscreen);
        // (someone who waited for a slow file may have put the window where they want it by now)
        let untouched = window.fullscreen().is_none() && !window.is_maximized() && (!self.visible || self.placed == window_area(window));
        if let Some(monitor) = window.current_monitor().filter(|_| untouched) {
            let (screen, pixels, scale) = (screen_area(&monitor), monitor.size().into(), window.scale_factor());
            let size = match last {
                Some(last) => remembered_window_size(last.size, pixels, scale),
                None => initial_window_size(media.unwrap_or(PLAIN_SIZE), pixels, scale),
            };
            let _ = window.request_inner_size(PhysicalSize::<u32>::from(size));
            let middle = self.settings.last().place.map(|Place(x, y)| (x, y)).filter(|at| screen.contains(*at));
            let unit = desktop_unit(scale);
            let free = crate::platform::free_area(&monitor).map_or(screen, |free| free.in_units(unit));
            let taken = Area { corner: (0, 0), size }.in_units(unit).size;
            window.set_outer_position(on_desktop(free.place(taken, middle.unwrap_or(screen.middle()))));
            self.placed = window_area(window);
        }
        let points = window.inner_size().to_logical(window.scale_factor());
        self.last_window = Some(LastWindow { size: (points.width, points.height), maximized: false });
        // Now it has the size that it goes back to from these.
        let cloaked = !self.visible && (startup == Startup::Maximized || last.is_some_and(|last| last.maximized));
        if cloaked {
            // (Windows shows a window to maximize it, and there is nothing in it yet)
            crate::platform::cloak(window, true);
            window.set_maximized(true);
        } else if !self.visible && startup == Startup::Fullscreen {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        let size = window.inner_size();
        if let Some(session) = &mut self.session {
            session.resize((size.width, size.height), Instant::now());
        }
        // (drawn first: the window appears with its picture)
        self.redraw();
        if let (Some(window), false) = (&self.window, self.visible) {
            window.set_visible(true);
            if cloaked {
                crate::platform::cloak(window, false);
            }
            window.focus_window();
            // Now there is time for the full picture and the neighbours.
            if let Some(session) = &mut self.session {
                session.only_first(false);
            }
        }
        self.visible = true;
    }

    /// Takes in what other threads have done, and draws it.
    fn update(&mut self) {
        let (Some(session), Some(canvas)) = (&mut self.session, &self.canvas) else { return };
        let was_opening = session.opening_since().is_some();
        let (wanted, mut attached) = (session.needs_player(), Ok(()));
        if let Some(player) = session.player() {
            if wanted && player.ready() && !player.attached() {
                mark("mpv loaded");
                attached = player.attach(&canvas.gpu.video_target());
            }
            if player.frame_ready() {
                self.frame_due = true;
                session.frame_arrived();
            }
        }
        let mut changed = session.update(Instant::now());
        if let Err(reason) = attached {
            session.fail(reason);
            changed = true;
        }
        let opened = was_opening && session.opening_since().is_none();
        let size = match session.shown() {
            _ if !opened || self.sized => None,
            Shown::Image(image) => Some(image.size()),
            Shown::Video { .. } => session.player().and_then(|player| player.state().size),
            Shown::Nothing | Shown::Error(_) => None,
        };
        if opened && (size.is_some() || !self.visible) {
            self.appear(size);
        } else if changed || self.frame_due {
            // (a video's frames are drawn as soon as they come, also before the window shows: mpv waits for each to be taken)
            self.redraw();
        }
        if opened {
            self.pace = Pace::default();
            self.opened();
        }
    }

    /// Notes where the window is and how large, for the next start.
    fn note_window(&mut self) {
        let (Some(window), Some(last)) = (&self.window, &mut self.last_window) else { return };
        if !self.visible || window.is_minimized() == Some(true) {
            return;
        }
        if window.fullscreen().is_some() || window.is_maximized() {
            // (it goes back to where it was, unless it fills another screen now)
            let was = self.last_place.map(|Place(x, y)| (x, y)).or(self.placed.map(|placed| placed.middle()));
            if let Some(screen) = window.current_monitor().map(|monitor| screen_area(&monitor))
                && was.is_none_or(|was| !screen.contains(was))
            {
                let (x, y) = screen.middle();
                self.last_place = Some(Place(x, y));
            }
        } else if let Some(area) = window_area(window)
            && (self.last_place.is_some() || self.placed != Some(area))
        {
            // (where the program itself put it is not worth keeping: an edge may have been in the way)
            let (x, y) = area.middle();
            self.last_place = Some(Place(x, y));
        }
        if window.fullscreen().is_some() {
            return;
        }
        last.maximized = window.is_maximized();
        if !last.maximized {
            let points = window.inner_size().to_logical(window.scale_factor());
            last.size = (points.width, points.height);
        }
    }

    /// The file asked for is on screen: goes on to `--then` or the end.
    fn opened(&mut self) {
        mark("presented");
        let after = match &self.options {
            Options { then: Some(_), .. } => BEFORE_THEN,
            Options { exit_after_first_frame: true, .. } => Duration::ZERO,
            Options { exit_after: Some(after), .. } => *after,
            _ => return,
        };
        self.then_at = Some(Instant::now() + after);
    }

    /// Draws one frame. After a loss of the graphics device it makes everything again, and draws on the new one. When that is
    /// not it, the file is to blame, and the window says so instead of showing it.
    fn redraw(&mut self) {
        let mut result = self.draw_frame();
        let lost = self.canvas.as_ref().is_some_and(|canvas| canvas.gpu.is_lost());
        if result.is_err() && (lost || matches!(result, Err(GpuError::DeviceLost))) {
            result = self.replace_canvas().and_then(|()| self.draw_frame());
        }
        if let (Err(error), Some(_), Some(session)) = (&result, &self.canvas, &mut self.session)
            && matches!(session.shown(), Shown::Image(_) | Shown::Video { .. })
        {
            session.fail(error.to_string());
            result = self.draw_frame();
        }
        if let Err(error) = result {
            self.failed = Some(error.to_string());
        }
    }

    fn replace_canvas(&mut self) -> Result<(), GpuError> {
        let (Some(window), Some(session)) = (&self.window, &mut self.session) else { return Ok(()) };
        let mut player = session.player().filter(|player| player.attached());
        if let Some(player) = &mut player {
            player.detach();
        }
        self.canvas = None; // (a window can have one surface at a time)
        self.overlay = None; // (its fonts were on the old device)
        let canvas = self.canvas.insert(Canvas::new(gpu::prepare(), window)?);
        if let Some(player) = player {
            player.attach(&canvas.gpu.video_target()).map_err(GpuError::Other)?;
            session.video_reopened();
        }
        Ok(())
    }

    fn draw_frame(&mut self) -> Result<(), GpuError> {
        let (Some(window), Some(canvas), Some(session)) = (&self.window, &mut self.canvas, &mut self.session) else { return Ok(()) };
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(()); // minimised
        }
        canvas.gpu.resize(size.width, size.height)?;
        canvas.gpu.begin_frame(BACKGROUND)?;
        let layer = if let Shown::Image(image) = session.shown() { image.layer() } else { None };
        let video = matches!(session.shown(), Shown::Video { .. });
        if let Some(layer) = &layer {
            canvas.draw(layer)?;
        }
        if let Some(player) = session.player().filter(|_| video) {
            player.render(&canvas.gpu.video_target()).map_err(GpuError::Other)?;
        }
        self.draw_overlay((size.width, size.height))?;
        let (Some(canvas), Some(session)) = (&mut self.canvas, &mut self.session) else { return Ok(()) };
        canvas.gpu.present()?;
        if let Some(player) = session.player().filter(|_| video) {
            player.swapped();
            if std::mem::take(&mut self.frame_due) {
                self.pace.count();
            }
        }

        // After the frame is out, the images beside this one go to the graphics card, so that showing one takes no upload.
        let mut wanted = session.neighbours();
        wanted.extend(layer.map(|layer| layer.picture));
        canvas.keep_only(&wanted);
        for picture in &wanted {
            canvas.texture(picture, canvas.shown_frame(picture))?;
        }
        Ok(())
    }

    /// Draws the title bar, the controls and messages into the frame, if any of them shows now.
    fn draw_overlay(&mut self, size: (u32, u32)) -> Result<(), GpuError> {
        let (Some(window), Some(canvas), Some(session)) = (&self.window, &mut self.canvas, &self.session) else { return Ok(()) };
        let now = Instant::now();
        let on_control = self.overlay.as_ref().is_some_and(|overlay| {
            overlay.menu_open() || self.mouse.at.is_some_and(|at| self.opacity > 0.0 && overlay.is_at(at.x as f32, at.y as f32))
        });
        let held = on_control || self.settings_open || self.mouse.pressed.is_some_and(|(hold, _)| hold == Hold::Control);
        self.opacity = self.auto_hide.opacity(now, held);
        self.overlay_at = self.auto_hide.next_change(now).filter(|_| !held);
        let fullscreen = window.fullscreen().is_some();
        window.set_cursor_visible(!fullscreen || self.opacity > 0.0);

        let (name, video) = (session.name(), session.player_state());
        let news = self.update_news.lock().unwrap_or_else(PoisonError::into_inner);
        let model = UiModel {
            name: &name,
            position: session.position(),
            image: if let Shown::Image(image) = session.shown() { Some((image.size(), image.view.scale())) } else { None },
            video: video.as_ref(),
            turnable: matches!(session.shown(), Shown::Image(_) | Shown::Video { .. }),
            jump: self.settings.get().jump.seconds(),
            // (while the next file opens, the name is that file's already)
            error: if let (Shown::Error(reason), None) = (session.shown(), session.opening_since()) { Some(reason) } else { None },
            settings: self.settings_open.then(|| Panel {
                settings: self.settings.get(),
                error: self.settings.error(),
                category: self.category,
                catching: self.catching,
                can_check: crate::platform::can_check_for_updates(),
                update: news.as_ref(),
            }),
            can_be_default: crate::platform::can_be_default(),
            fullscreen,
            opacity: self.opacity,
        };
        if model.opacity == 0.0 && model.error.is_none() && !model.name.is_empty() {
            return Ok(());
        }
        let proxy = &self.proxy;
        let overlay = self.overlay.get_or_insert_with(|| {
            let proxy = proxy.clone();
            Overlay::new(Arc::new(move || {
                let _ = proxy.send_event(Wake::Redraw);
            }))
        });
        overlay.set_scale(window.scale_factor() as f32);
        let (actions, again) = overlay.draw(&mut *canvas.gpu, size, &model)?;
        self.actions.extend(actions);
        if let Some(again) = now.checked_add(again).filter(|_| again < Duration::from_secs(60)) {
            self.overlay_at = Some(self.overlay_at.map_or(again, |at| at.min(again)));
        }
        Ok(())
    }

    fn act(&mut self, event_loop: &ActiveEventLoop, action: Action) {
        let action = match action {
            Action::Jump(way) => Action::SeekBy(f64::from(way) * f64::from(self.settings.get().jump.seconds())),
            action => action,
        };
        let (Some(window), Some(session)) = (&self.window, &mut self.session) else { return };
        if session.act(action, Instant::now()) {
            window.request_redraw();
            // (an image that was ready is shown already)
            self.update();
            return;
        }
        let menu = self.overlay.as_ref().filter(|overlay| overlay.menu_open());
        match action {
            Action::Back if menu.is_some() => {
                menu.inspect(|overlay| overlay.close_menus());
                window.request_redraw();
            }
            Action::ToggleSettings | Action::Back if self.settings_open => {
                self.settings_open = false;
                self.catching = None;
                self.auto_hide.moved(Instant::now());
                window.request_redraw();
            }
            Action::ToggleSettings => {
                self.settings_open = true;
                // (another window may have changed them)
                self.settings.reload();
                // (what was so when it was last open may not be so any more. A version that is ready still is)
                let mut news = self.update_news.lock().unwrap_or_else(PoisonError::into_inner);
                news.take_if(|news| matches!(news, UpdateNews::Newest | UpdateNews::Failed(_)));
                window.request_redraw();
            }
            Action::ChooseDefaultApps => crate::platform::choose_default_apps(),
            Action::CheckForUpdates => {
                let busy = self.update_news.lock().unwrap_or_else(PoisonError::into_inner).as_ref().is_some_and(UpdateNews::is_busy);
                if !busy {
                    let (news, proxy) = (self.update_news.clone(), self.proxy.clone());
                    crate::platform::check_for_updates(move |step| {
                        *news.lock().unwrap_or_else(PoisonError::into_inner) = Some(step);
                        let _ = proxy.send_event(Wake::Redraw);
                    });
                }
            }
            Action::ShowCategory(category) => {
                (self.category, self.catching) = (category, None);
                window.request_redraw();
            }
            Action::CatchKey(shortcut) => {
                self.catching = shortcut;
                window.request_redraw();
            }
            Action::ChangeSettings(settings) => {
                self.catching = None;
                self.settings.set(settings);
                session.set_repeat(settings.repeat == Switch::On);
                window.request_redraw();
            }
            Action::Back if window.fullscreen().is_none() => event_loop.exit(),
            Action::Close => event_loop.exit(),
            Action::Back | Action::ToggleFullscreen => {
                let on = window.fullscreen().is_none();
                window.set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
            }
            Action::Minimize => window.set_minimized(true),
            Action::ToggleMaximize => window.set_maximized(!window.is_maximized()),
            _ => {}
        }
    }

    /// The edge or corner of the window at a place, if it can be dragged there.
    fn edge_at(&self, at: PhysicalPosition<f64>) -> Option<ResizeDirection> {
        if cfg!(target_os = "macos") {
            return None; // (macOS drags them)
        }
        let window = self.window.as_ref().filter(|window| window.fullscreen().is_none() && !window.is_maximized())?;
        let (size, edge) = (window.inner_size(), EDGE * window.scale_factor());
        let (w, h) = (f64::from(size.width), f64::from(size.height));
        let (left, right, top, bottom) = (at.x < edge, at.x >= w - edge, at.y < edge, at.y >= h - edge);
        Some(match (left, right, top, bottom) {
            (true, _, true, _) => ResizeDirection::NorthWest,
            (_, true, true, _) => ResizeDirection::NorthEast,
            (true, _, _, true) => ResizeDirection::SouthWest,
            (_, true, _, true) => ResizeDirection::SouthEast,
            (true, ..) => ResizeDirection::West,
            (_, true, ..) => ResizeDirection::East,
            (_, _, true, _) => ResizeDirection::North,
            (_, _, _, true) => ResizeDirection::South,
            _ => return None,
        })
    }

    fn mouse_moved(&mut self, at: PhysicalPosition<f64>) {
        let edge = self.edge_at(at);
        let (Some(window), Some(session)) = (&self.window, &mut self.session) else { return };
        let Some(before) = self.mouse.at.replace(at) else {
            // The mouse came in, or the window appeared below it. That alone is no reason to cover the picture.
            return;
        };
        if at == before {
            return; // (Windows says so now and then)
        }
        self.auto_hide.moved(Instant::now());
        window.request_redraw();
        if let Some(overlay) = &mut self.overlay {
            overlay.pointer_moved(at.x as f32, at.y as f32);
        }
        let Some((hold, pressed)) = self.mouse.pressed else {
            window.set_cursor(edge.map_or(CursorIcon::Default, CursorIcon::from));
            return;
        };
        match hold {
            Hold::Control => {}
            Hold::Panning => session.pan((at.x - before.x) as f32, (at.y - before.y) as f32),
            Hold::Title | Hold::Picture if !apart(at, pressed, DRAG_FROM, window.scale_factor()) => {}
            Hold::Picture if session.zoomed() => {
                self.mouse.pressed = Some((Hold::Panning, pressed));
                session.pan((at.x - pressed.x) as f32, (at.y - pressed.y) as f32);
            }
            Hold::Title | Hold::Picture => {
                // There is nothing to pan, so the window moves. From here on the drag is the system's.
                self.mouse.pressed = None;
                if window.fullscreen().is_none() {
                    let _ = window.drag_window();
                }
            }
        }
    }

    /// Gives a press or release to the controls, and draws them at once: a press and its release have to be seen apart.
    fn press_control(&mut self, at: PhysicalPosition<f64>, pressed: bool) {
        if let Some(overlay) = &mut self.overlay {
            overlay.button(at.x as f32, at.y as f32, pressed);
        }
        self.redraw();
    }

    fn mouse_button(&mut self, event_loop: &ActiveEventLoop, state: ElementState) {
        let Some(at) = self.mouse.at else { return };
        let Some(scale) = self.window.as_ref().map(Window::scale_factor) else { return };
        // (what a click did shows on the controls)
        self.auto_hide.moved(Instant::now());
        if state == ElementState::Pressed {
            if let (Some(edge), Some(window)) = (self.edge_at(at), &self.window) {
                let _ = window.drag_resize_window(edge);
                return;
            }
            let shown = self.overlay.as_ref().filter(|_| self.opacity > 0.0);
            // (an open menu takes the click beside it too, which closes it)
            let hold = if shown.is_some_and(|overlay| overlay.menu_open() || overlay.is_at(at.x as f32, at.y as f32)) {
                Hold::Control
            } else if shown.is_some() && at.y < f64::from(TITLE_HEIGHT) * scale {
                Hold::Title
            } else {
                Hold::Picture
            };
            if hold == Hold::Picture && self.settings_open {
                // A click beside the panel closes it, and does nothing else.
                self.act(event_loop, Action::ToggleSettings);
                return;
            }
            self.mouse.pressed = Some((hold, at));
            if hold == Hold::Control {
                self.mouse.last_click = None;
                self.press_control(at, true);
            }
            return;
        }
        let Some((hold, _)) = self.mouse.pressed.take() else { return };
        if hold == Hold::Control {
            self.press_control(at, false);
            return;
        }
        if hold == Hold::Panning {
            return;
        }
        let now = Instant::now();
        let double = self.mouse.last_click.take().is_some_and(|(then, there)| now - then < DOUBLE_CLICK && !apart(at, there, DRAG_FROM, scale));
        if !double {
            self.mouse.last_click = Some((now, at));
        }
        let (settings, place) = (self.settings.get(), (at.x as f32, at.y as f32));
        // At once, without waiting for a second click: that one undoes it.
        if let Some(action) = settings.click.action(place).filter(|_| hold == Hold::Picture) {
            self.act(event_loop, action);
        }
        if double {
            let fullscreen = self.window.as_ref().is_some_and(|window| window.fullscreen().is_some());
            let action = match hold {
                Hold::Title if fullscreen => Some(Action::ToggleFullscreen),
                Hold::Title => Some(Action::ToggleMaximize),
                _ => settings.double_click.action(place),
            };
            if let Some(action) = action {
                self.act(event_loop, action);
            }
        }
    }

    /// The middle button and the two at the side, when they go down.
    fn other_button(&mut self, event_loop: &ActiveEventLoop, button: MouseButton) {
        let Some(at) = self.mouse.at.map(|at| (at.x as f32, at.y as f32)) else { return };
        // (on the controls and in an open list they mean nothing)
        if self.overlay.as_ref().is_some_and(|overlay| overlay.menu_open() || self.opacity > 0.0 && overlay.is_at(at.0, at.1)) {
            return;
        }
        let settings = self.settings.get();
        let action = match button {
            MouseButton::Middle => settings.middle_click.action(at),
            MouseButton::Back => settings.side_buttons.button(-1),
            MouseButton::Forward => settings.side_buttons.button(1),
            _ => None,
        };
        if let Some(action) = action {
            self.by_mouse(event_loop, action);
        }
    }

    /// Does what the wheel or a further button asked for.
    fn by_mouse(&mut self, event_loop: &ActiveEventLoop, action: Action) {
        // (what it did shows on the controls. Another file is seen without them)
        if !matches!(action, Action::Next | Action::Previous | Action::ToggleFullscreen) {
            self.auto_hide.moved(Instant::now());
        }
        self.act(event_loop, action);
    }

    fn wheel(&mut self, event_loop: &ActiveEventLoop, delta: MouseScrollDelta) {
        let (Some(window), Some(session)) = (&self.window, &self.session) else { return };
        let steps = match delta {
            MouseScrollDelta::LineDelta(_, lines) if cfg!(target_os = "macos") => whole_notches(lines),
            MouseScrollDelta::LineDelta(_, lines) => lines,
            // (a touchpad: this many points are about one notch)
            MouseScrollDelta::PixelDelta(by) => (by.y / (50.0 * window.scale_factor())) as f32,
        };
        let at = self.mouse.at.map(|at| (at.x as f32, at.y as f32));
        let on_panel = |overlay: &Overlay| self.settings_open && at.is_some_and(|(x, y)| overlay.is_at(x, y));
        if let Some(overlay) = self.overlay.as_mut().filter(|overlay| overlay.menu_open() || on_panel(overlay)) {
            overlay.wheel(steps);
            window.request_redraw();
            return;
        }
        // (the fingers have let go: a flick shows the next file or two, and not the whole folder)
        #[cfg(target_os = "macos")]
        if crate::platform::scroll_coasts() {
            return;
        }
        let on_volume = |overlay: &Overlay| self.opacity > 0.0 && at.is_some_and(|(x, y)| overlay.is_volume_at(x, y));
        if self.overlay.as_ref().is_some_and(on_volume) {
            // (who turns it up wants to hear something)
            if steps > 0.0 && session.player_state().is_some_and(|state| state.muted) {
                self.act(event_loop, Action::ToggleMute);
            }
            return self.by_mouse(event_loop, Action::VolumeBy(f64::from(steps) * VOLUME_STEP));
        }
        let settings = self.settings.get();
        let turn = if main_and_system(self.modifiers).0 { settings.ctrl_scroll } else { settings.scroll };
        let Some(action) = turn.wheel(steps, at, &mut self.mouse.notches) else { return };
        // (each file is seen before the next one, however fast the wheel turns)
        if matches!(action, Action::Next | Action::Previous) && session.opening_since().is_some() {
            return;
        }
        self.by_mouse(event_loop, action);
    }

    /// Does what Finder and the menu bar asked for.
    #[cfg(target_os = "macos")]
    fn take_requests(&mut self, event_loop: &ActiveEventLoop) {
        use crate::platform::Request;
        // (before there is a window they wait: the start takes the first)
        while self.window.is_some()
            && let Some(request) = crate::platform::asked()
        {
            match request {
                Request::Open(file) => {
                    if let Some(session) = &mut self.session {
                        session.open(&file, Instant::now());
                    }
                    if let Some(window) = &self.window {
                        window.set_minimized(false);
                        window.focus_window();
                    }
                    self.update();
                }
                Request::Do(action) => self.act(event_loop, action),
            }
        }
    }

    /// Does what the controls asked for while they were drawn, and stops the app when something it cannot do without failed.
    fn finish(&mut self, event_loop: &ActiveEventLoop) {
        for action in std::mem::take(&mut self.actions) {
            self.act(event_loop, action);
        }
        if self.failed.is_some() {
            event_loop.exit();
        }
    }
}

impl Canvas {
    /// The frame of a picture that its texture has, the first one when there is no texture yet.
    fn shown_frame(&self, picture: &Arc<Picture>) -> usize {
        self.textures.iter().find(|(other, ..)| Arc::ptr_eq(other, picture)).map_or(0, |(_, _, frame)| *frame)
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            if let Err(message) = self.start(event_loop) {
                self.failed = Some(message);
            }
            self.finish(event_loop);
        }
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, _cause: StartCause) {
        let now = Instant::now();
        if self.then_at.is_some_and(|at| now >= at) {
            self.then_at = None;
            match (self.options.then.take(), &mut self.session) {
                (Some(file), Some(session)) => {
                    session.open(&file, now);
                    if session.opening_since().is_none() {
                        self.redraw();
                        self.opened(); // (it was ready)
                    }
                }
                _ => event_loop.exit(),
            }
        }
        let Some(session) = &mut self.session else { return };
        let tick = session.tick(now) | self.overlay_at.take_if(|at| now >= *at).is_some();
        if session.opening_since().is_some_and(|since| now >= since + SHOW_ANYWAY) {
            // It takes long. The window shows that the program is there.
            self.appear(None);
            self.update();
        } else if tick {
            self.redraw();
        }
        self.finish(event_loop);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, wake: Wake) {
        match wake {
            Wake::Update => self.update(),
            Wake::Redraw => self.redraw(),
            #[cfg(target_os = "macos")]
            Wake::Asked => self.take_requests(event_loop),
            Wake::Settings => {
                // (they were read late, or another window changed them)
                if self.settings.update() {
                    if let Some(session) = &mut self.session {
                        session.set_repeat(self.settings.get().repeat == Switch::On);
                    }
                    if self.settings_open || self.opacity > 0.0 {
                        self.redraw();
                    }
                }
            }
        }
        self.finish(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            // (when the window gets the focus, winit makes up a press for every key that is held. The Esc that just closed another
            // window is not meant for this one)
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } if event.state == ElementState::Pressed => {
                let Some(session) = &self.session else { return };
                // (winit misses the letter of a key that is let go very quickly. The keyboard's layout has it too)
                let key = match &event.logical_key {
                    Key::Unidentified(_) => event.key_without_modifiers(),
                    key => key.clone(),
                };
                if let Some(shortcut) = self.catching {
                    let mut settings = self.settings.get();
                    let action = match caught(&key, self.modifiers) {
                        // (a key that is still held from before is not an answer)
                        _ if event.repeat => return,
                        Caught::Waiting => return,
                        Caught::Cancelled => Action::CatchKey(None),
                        Caught::Chosen(combo) => {
                            settings.keys.set(shortcut, combo);
                            Action::ChangeSettings(settings)
                        }
                    };
                    self.act(event_loop, action);
                    return;
                }
                let Some(action) = self.settings.get().keys.action(&key, self.modifiers, session.kind()) else { return };
                let browses = matches!(action, Action::Next | Action::Previous);
                let steady = matches!(action, Action::Zoom { .. } | Action::VolumeBy(_) | Action::Jump(_));
                // A held key browses as fast as files open, so each of them is seen. Keys that switch something count once.
                if event.repeat && !(steady || browses && session.opening_since().is_none()) {
                    return;
                }
                // (what a key did to a video shows on the controls)
                if session.kind() == MediaKind::Video && !browses && action != Action::ToggleFullscreen {
                    self.auto_hide.moved(Instant::now());
                }
                self.act(event_loop, action);
            }
            WindowEvent::CursorLeft { .. } => {
                self.mouse.at = None;
                self.auto_hide.left(Instant::now());
                if let (Some(overlay), Some(window)) = (&mut self.overlay, &self.window) {
                    overlay.pointer_left();
                    window.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => self.mouse_moved(position),
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => self.mouse_button(event_loop, state),
            WindowEvent::MouseInput { state: ElementState::Pressed, button, .. } => self.other_button(event_loop, button),
            WindowEvent::MouseWheel { delta, .. } => self.wheel(event_loop, delta),
            // (only a Mac's touchpad says so)
            WindowEvent::PinchGesture { delta, .. } => {
                let on_control = self.settings_open || self.overlay.as_ref().is_some_and(Overlay::menu_open);
                if delta.is_finite() && delta != 0.0 && !on_control {
                    let at = self.mouse.at.map(|at| (at.x as f32, at.y as f32));
                    self.by_mouse(event_loop, Action::Zoom { steps: crate::view::steps_for(delta as f32), at });
                }
            }
            WindowEvent::DroppedFile(path) => {
                if let Some(session) = &mut self.session {
                    session.open(&path, Instant::now());
                }
                self.update();
            }
            WindowEvent::RedrawRequested => self.redraw(),
            WindowEvent::Resized(size) => {
                if let (Some(window), Some(session)) = (&self.window, &mut self.session) {
                    session.resize((size.width, size.height), Instant::now());
                    window.request_redraw();
                }
            }
            _ => {}
        }
        self.finish(event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        #[cfg(target_os = "macos")]
        let leaving = self.window.as_ref().is_some_and(crate::platform::finish_leaving_fullscreen);
        #[cfg(not(target_os = "macos"))]
        let leaving = false;
        // (it is still as large as the screen then)
        if !leaving {
            self.note_window();
        }
        let session = self.session.as_ref();
        let awake = session.is_some_and(Session::keeps_awake);
        if awake != self.awake {
            self.awake = awake;
            crate::platform::keep_display_awake(awake);
        }
        // (a file that is still opening is looked at once more when its time is up, then only when a thread reports something)
        let show_anyway = session.and_then(Session::opening_since).map(|since| since + SHOW_ANYWAY).filter(|at| *at > now);
        let next = [self.then_at, show_anyway, self.overlay_at, session.and_then(Session::next_tick)].into_iter().flatten().min();
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        let window = self.last_window.filter(|_| self.settings.get().startup == Startup::Last);
        // (--mute is for this once)
        let sound = self.session.as_ref().and_then(Session::changed_sound).filter(|_| !self.options.mute);
        self.settings.remember(Last { window, place: self.last_place, sound });
        // The window goes at once. mpv takes a moment longer, and nothing is lost if it never finishes.
        if let Some(window) = &self.window {
            window.set_visible(false);
        }
        crate::platform::end_process_after(LAST_MOMENT);
        // (when macOS ends the program, for the Dock or at logging out, nothing after this is sure to run)
        #[cfg(target_os = "macos")]
        self.settings.finish();
        crate::platform::after_closing(self.settings.get().auto_update == Switch::On);
        if let Some(player) = self.session.as_mut().and_then(Session::player) {
            self.pace.print(player);
        }
    }
}
