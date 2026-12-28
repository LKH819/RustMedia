//! Video, played by mpv.
//!
//! mpv is controlled from one thread of its own. The window's thread only sends it messages and reads the latest
//! [`PlayerState`], because a blocking call there could stop the window, or deadlock while mpv waits for a frame to be
//! drawn.

mod ffi;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use ffi::{Event, Format, Mpv, RenderContext, Value};

use crate::gpu::VideoTarget;
use crate::{platform, timings};

/// mpv's file name on this system.
const LIBRARY: &str = if cfg!(windows) { "libmpv-2.dll" } else { "libmpv.2.dylib" };
/// Where the scripts put it.
const VENDORED: &str = if cfg!(windows) { "vendor/mpv/windows-x64" } else { "vendor/mpv/macos-arm64" };

/// Something for mpv to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Plays a file from its start.
    Open(PathBuf),
    /// Closes the file.
    Stop,
    /// Pauses or plays. At the end it plays from the start again.
    TogglePlay,
    /// Jumps to a time. Not `exact` lands on the nearest key frame, which is much quicker.
    SeekTo { seconds: f64, exact: bool },
    /// Jumps by a number of seconds, backwards when negative.
    SeekBy(f64),
    /// 0 to 100.
    SetVolume(f64),
    SetMute(bool),
    /// 1.0 is normal.
    SetSpeed(f64),
    /// Whether every video starts again when it ends.
    SetRepeat(bool),
    /// Plays the audio track with this [`Track::id`].
    SelectAudio(i64),
    /// Shows the subtitle track with this [`Track::id`], or none.
    SelectSubtitle(Option<i64>),
    /// Enlarges and moves the picture, as [`crate::view::View::for_mpv`] says it. The next file starts without.
    SetZoom(f32, f32, f32),
    /// Turns the picture clockwise by quarter turns, 0 to 3, on top of what the file asks for. The next file starts without.
    SetTurns(i32),
}

/// An audio or subtitle track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub id: i64,
    pub title: String,
    pub selected: bool,
}

/// What is playing, as last reported.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerState {
    /// The file that the rest is about. `None` when nothing is open, or when mpv itself failed.
    pub path: Option<PathBuf>,
    pub playing: bool,
    /// The last frame is shown and nothing follows.
    pub ended: bool,
    /// Seconds.
    pub position: f64,
    /// Seconds. 0 while it is not known.
    pub duration: f64,
    /// 0 to 100.
    pub volume: f64,
    pub muted: bool,
    pub speed: f64,
    /// The picture's size as it is shown, turned (also by [`Command::SetTurns`]) and with its proportions right.
    pub size: Option<(u32, u32)>,
    pub audio: Vec<Track>,
    pub subtitles: Vec<Track>,
    /// How the graphics card decodes the video. `None` when the processor does it.
    pub hardware_decoder: Option<String>,
    /// Frames that were left out because they came too late.
    pub dropped_frames: u64,
    /// How many seconds the sound is ahead of the picture. Only known with `--timings`.
    pub sync: f64,
    /// It is an image, with nothing to play.
    pub still: bool,
    /// How many files had been asked for when this one was opened. See [`Player::is_current`].
    pub opens: u64,
    /// Why the file, or mpv itself, could not be opened.
    pub error: Option<String>,
}

impl Default for PlayerState {
    fn default() -> PlayerState {
        PlayerState {
            path: None,
            playing: false,
            ended: false,
            position: 0.0,
            duration: 0.0,
            volume: 100.0,
            muted: false,
            speed: 1.0,
            size: None,
            audio: Vec::new(),
            subtitles: Vec::new(),
            hardware_decoder: None,
            dropped_frames: 0,
            sync: 0.0,
            still: false,
            opens: 0,
            error: None,
        }
    }
}

/// A message to mpv's thread.
enum Message {
    Command(Command),
    /// The window can take frames now: files may be opened.
    Attached,
    Quit,
}

/// What the window's thread and mpv's thread share.
struct Shared {
    state: Mutex<PlayerState>,
    /// Set once mpv runs.
    mpv: OnceLock<Mpv>,
    /// mpv is about to be destroyed: nobody may touch it any more.
    ended: Mutex<bool>,
    /// How many files the player was asked to open.
    opens: AtomicU64,
    /// Tells the window's thread that something changed.
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, PlayerState> {
        // (a panic elsewhere leaves a state that is still whole: every change is a plain assignment)
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// mpv, loaded and running on its own thread.
pub struct Player {
    shared: Arc<Shared>,
    messages: Sender<Message>,
    render: Option<RenderContext>,
}

impl Player {
    /// Starts loading mpv and returns at once. `wake` is called, from any thread, when there is something new to show. If
    /// mpv cannot be loaded, [`PlayerState::error`] says why.
    pub fn load(wake: Arc<dyn Fn() + Send + Sync>) -> Player {
        // (mpv translates its shaders for Direct3D, which takes longer than opening a video. With this it does so only once)
        let cache = platform::cache_folder().and_then(|folder| folder.join("shaders").into_os_string().into_string().ok());
        let cache = cache.map(|folder| (SHADER_CACHE, folder));
        Player::start(wake, [("vo", "libmpv".to_owned())].into_iter().chain(cache).collect())
    }

    /// A player without sound for the tests, and without a picture when `headless`.
    #[doc(hidden)]
    pub fn load_for_tests(headless: bool, wake: Arc<dyn Fn() + Send + Sync>) -> Player {
        let picture = if headless { "null" } else { "libmpv" };
        Player::start(wake, vec![("vo", picture.to_owned()), ("ao", "null".to_owned())])
    }

    fn start(wake: Arc<dyn Fn() + Send + Sync>, output: Vec<(&'static str, String)>) -> Player {
        let shared = Arc::new(Shared { state: Mutex::default(), mpv: OnceLock::new(), ended: Mutex::default(), opens: AtomicU64::new(0), wake });
        let (messages, inbox) = channel();
        let theirs = shared.clone();
        std::thread::spawn(move || {
            if let Err(message) = control(&theirs, &inbox, &output) {
                *theirs.state() = PlayerState { error: Some(message), ..PlayerState::default() };
                (theirs.wake)();
            }
        });
        Player { shared, messages, render: None }
    }

    /// Passes a command on. Never waits. Commands sent while mpv is loading are done once it runs.
    pub fn send(&self, command: Command) {
        if matches!(command, Command::Open(_)) {
            self.shared.opens.fetch_add(1, Relaxed);
        }
        self.post(Message::Command(command));
    }

    fn post(&self, message: Message) {
        // (it fails when mpv could not be loaded, which the state says)
        let _ = self.messages.send(message);
        // (mpv's thread may have got the message already. When it was the last one, mpv is going away)
        let ended = self.shared.ended.lock().unwrap_or_else(PoisonError::into_inner);
        if let (Some(mpv), false) = (self.shared.mpv.get(), *ended) {
            mpv.wake();
        }
    }

    /// Whether a state is about the file that was asked for last, and not still about one before it.
    pub fn is_current(&self, state: &PlayerState) -> bool {
        state.opens == self.shared.opens.load(Relaxed)
    }

    /// Whether mpv runs, so [`Player::attach`] can be called.
    pub fn ready(&self) -> bool {
        self.shared.mpv.get().is_some()
    }

    /// Lets mpv draw on the target's device. Files wait until this is done. After [`Player::detach`] the open file goes on
    /// where it was.
    pub fn attach(&mut self, target: &VideoTarget) -> Result<(), String> {
        let mpv = *self.shared.mpv.get().ok_or("the video engine is not running yet")?;
        self.render = None; // (there can be only one at a time)
        self.render = Some(RenderContext::new(mpv, target, self.shared.wake.clone())?);
        self.post(Message::Attached);
        Ok(())
    }

    /// Whether [`Player::attach`] has been done.
    pub fn attached(&self) -> bool {
        self.render.is_some()
    }

    /// Lets go of the graphics device, before it goes away. The video stops being drawn.
    pub fn detach(&mut self) {
        self.render = None;
    }

    /// Whether there is a new frame to draw. Each frame is announced once.
    pub fn frame_ready(&self) -> bool {
        self.render.as_ref().is_some_and(RenderContext::frame_ready)
    }

    /// Draws the newest frame over the whole target, with black around it where the shapes differ.
    pub fn render(&mut self, target: &VideoTarget) -> Result<(), String> {
        self.render.as_ref().map_or(Ok(()), |render| render.render(target))
    }

    /// Call after the frame drawn by [`Player::render`] was presented.
    pub fn swapped(&self) {
        if let Some(render) = &self.render {
            render.swapped();
        }
    }

    /// What is playing now.
    pub fn state(&self) -> PlayerState {
        self.shared.state().clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // (the drawing side has to go before mpv itself)
        self.detach();
        self.post(Message::Quit);
    }
}

/// Finds mpv: where `RUSTMEDIA_MPV` says, beside the program, or, while developing, where scripts/fetch-mpv.ps1 or .sh puts it.
/// Only full paths are tried, so a library of the same name elsewhere is never picked up.
fn library() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("RUSTMEDIA_MPV") {
        let path = std::path::absolute(path).map_err(|e| e.to_string())?;
        return if path.is_file() { Ok(path) } else { Err(format!("the video engine is missing: {}", path.display())) };
    }
    let folder = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.to_owned()));
    // (a Mac app has a folder of its own for libraries, beside the program's)
    let in_app = folder.as_ref().filter(|_| cfg!(target_os = "macos")).and_then(|folder| Some(folder.parent()?.join("Frameworks").join(LIBRARY)));
    let beside = folder.map(|folder| folder.join(LIBRARY));
    let vendored = cfg!(debug_assertions).then(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(VENDORED).join(LIBRARY));
    let found = beside.into_iter().chain(in_app).chain(vendored).find(|path| path.is_file());
    found.ok_or_else(|| format!("the video engine is missing: {LIBRARY} should be beside the program"))
}

/// The properties that make up [`PlayerState`]. A property's place here is its id in events.
const OBSERVED: [(&str, Format); 14] = [
    ("pause", Format::Flag),
    ("eof-reached", Format::Flag),
    ("time-pos", Format::Double),
    ("duration", Format::Double),
    ("volume", Format::Double),
    ("mute", Format::Flag),
    ("speed", Format::Double),
    ("dwidth", Format::Double),
    ("dheight", Format::Double),
    ("track-list", Format::Node),
    ("hwdec-current", Format::Text),
    ("frame-drop-count", Format::Double),
    ("decoder-frame-drop-count", Format::Double),
    (SYNC, Format::Double),
];

/// mpv's option for the folder with its translated shaders.
const SHADER_CACHE: &str = "gpu-shader-cache-dir";

/// Changes with every frame, so it is only asked for when someone measures.
const SYNC: &str = "avsync";

/// Loads mpv and runs it until the player is dropped.
fn control(shared: &Shared, inbox: &Receiver<Message>, output: &[(&str, String)]) -> Result<(), String> {
    let mpv = Mpv::load(&library()?)?;
    if let Some((_, folder)) = output.iter().find(|(name, _)| *name == SHADER_CACHE) {
        // (mpv does not make it. Without it everything works, only slower)
        let _ = std::fs::create_dir_all(folder);
    }
    let options = [
        // nothing of the user's own mpv, no scripts, no keys and no output of its own
        ("config", "no"),
        ("load-scripts", "no"),
        ("osc", "no"),
        ("terminal", "no"),
        ("input-default-bindings", "no"),
        ("input-vo-keyboard", "no"),
        // no network: no yt-dlp, and a file cannot name others to open
        ("ytdl", "no"),
        ("access-references", "no"),
        ("autocreate-playlist", "no"),
        ("idle", "yes"),
        // the last frame stays at the end
        ("keep-open", "yes"),
        // a frame is announced when it is due, not ahead of time: the window's thread does not wait inside mpv
        ("video-timing-offset", "0"),
        // subtitles beside the video, when their name starts with the video's
        ("sub-auto", "fuzzy"),
        ("hwdec", "auto"),
        ("reset-on-next-file", "video-zoom,video-pan-x,video-pan-y,video-rotate"),
        // an image stays (mpv gets the ones that no image decoder could read)
        ("image-display-duration", "inf"),
    ];
    for (name, value) in options.into_iter().chain(output.iter().map(|(name, value)| (*name, value.as_str()))) {
        mpv.option(name, value)?;
    }
    mpv.initialize()?;
    for (id, (name, format)) in OBSERVED.iter().enumerate() {
        if *name == SYNC && timings::elapsed().is_none() {
            continue;
        }
        mpv.observe(id as u64, name, *format)?;
    }
    let _ = shared.mpv.set(mpv);
    let mut file = File::default();
    // Without a window to draw in, mpv would open the video without its picture, so files wait for one.
    let mut attached = output.iter().any(|(name, value)| *name == "vo" && value == "null");
    let mut waiting = None;
    'run: loop {
        // (first the messages: one may have come before `shared.mpv` was set, with nobody to wake)
        for message in inbox.try_iter() {
            match &message {
                Message::Command(Command::Open(_)) => file.opens += 1,
                // (it was left before it could be opened)
                Message::Command(Command::Stop) => waiting = None,
                _ => {}
            }
            let message = match message {
                Message::Attached if attached => {
                    // Another graphics device. mpv closed the picture with the old one, so the file is opened again.
                    let (path, resume) = (shared.state().path.clone(), (file.position, file.paused));
                    if let Some(path) = path
                        && let Err(reason) = open(&mpv, shared, &mut file, &path, Some(resume))
                    {
                        shared.state().error = Some(reason);
                    }
                    continue;
                }
                Message::Attached => {
                    attached = true;
                    let Some(open) = waiting.take() else { continue };
                    Message::Command(open)
                }
                Message::Command(open @ Command::Open(_)) if !attached => {
                    waiting = Some(open);
                    // (the window's thread may have to try again to attach)
                    (shared.wake)();
                    continue;
                }
                other => other,
            };
            match message {
                Message::Attached => {}
                Message::Command(command) => {
                    if let Err(reason) = run(&mpv, shared, &mut file, command) {
                        shared.state().error = Some(reason);
                    }
                    (shared.wake)();
                }
                Message::Quit => break 'run,
            }
        }
        match mpv.wait() {
            // (nothing here asks mpv to quit. If it does, it is left as it is: the player may still wake it)
            Event::Shutdown => return Err("the video engine stopped".into()),
            Event::Opening { entry } => file.opening = Some(entry),
            // (two files opened in a row: the first one's events still come)
            Event::FileLoaded => file.loaded = file.entry.is_some() && file.opening == file.entry,
            Event::Playing => file.started = file.loaded,
            // (a file that was replaced before it failed says nothing about the one that replaced it)
            Event::Failed { entry, reason } if Some(entry) == file.entry => shared.state().error = Some(reason),
            Event::Property { id, value } => file.take(id, value),
            Event::None | Event::Other | Event::Failed { .. } => continue,
        }
        file.report(&mut shared.state());
        (shared.wake)();
    }
    *shared.ended.lock().unwrap_or_else(PoisonError::into_inner) = true;
    // SAFETY: the player sent `Quit` when it was dropped, after its last use of mpv but for waking it, which `ended` stops.
    unsafe { mpv.destroy() };
    Ok(())
}

/// The file mpv has open, as its events describe it.
///
/// mpv reports a property only when it changes. A second file of the same size and length reports neither, so the values are
/// kept from one file to the next, and `loaded` and `started` say when they are the open file's.
#[derive(Default)]
struct File {
    /// How many files were asked for until now.
    opens: u64,
    /// mpv's number for it, to tell its events from an earlier file's.
    entry: Option<i64>,
    /// The number of the file its events are about now.
    opening: Option<i64>,
    /// Its length and tracks are known.
    loaded: bool,
    /// Its picture is there.
    started: bool,
    paused: bool,
    ended: bool,
    position: f64,
    duration: f64,
    size: (f64, f64),
    tracks: Value,
    hardware_decoder: Option<String>,
    /// Dropped before showing, and while decoding.
    dropped: (f64, f64),
    sync: f64,
    volume: f64,
    muted: bool,
    speed: f64,
}

impl File {
    /// Takes in a change of the property at `id` in [`OBSERVED`].
    fn take(&mut self, id: u64, value: Value) {
        let number = if let Value::Double(number) = value { number } else { 0.0 };
        match OBSERVED[id as usize].0 {
            "pause" => self.paused = value.is_set(),
            "eof-reached" => self.ended = value.is_set(),
            "time-pos" => self.position = number,
            "duration" => self.duration = number,
            "volume" => self.volume = number,
            "mute" => self.muted = value.is_set(),
            "speed" => self.speed = number,
            "dwidth" => self.size.0 = number,
            "dheight" => self.size.1 = number,
            "track-list" => self.tracks = value,
            "frame-drop-count" => self.dropped.0 = number,
            "decoder-frame-drop-count" => self.dropped.1 = number,
            SYNC => self.sync = number,
            "hwdec-current" => self.hardware_decoder = value.text().filter(|name| *name != "no").map(str::to_owned),
            _ => {}
        }
    }

    /// Writes what is known to the shared state. The error stays: only opening a file clears it.
    fn report(&self, state: &mut PlayerState) {
        state.playing = self.loaded && !self.paused && !self.ended;
        state.ended = self.loaded && self.ended;
        (state.position, state.duration) = if self.loaded { (self.position, self.duration) } else { (0.0, 0.0) };
        (state.volume, state.muted, state.speed) = (self.volume, self.muted, self.speed);
        state.size = (self.started && self.size.0 >= 1.0 && self.size.1 >= 1.0).then_some((self.size.0 as u32, self.size.1 as u32));
        state.audio = self.tracks("audio");
        state.subtitles = self.tracks("sub");
        state.still = self.is_still();
        state.hardware_decoder.clone_from(&self.hardware_decoder);
        state.dropped_frames = (self.dropped.0 + self.dropped.1) as u64;
        state.sync = self.sync;
    }

    /// Whether there is only a picture, with nothing to play.
    fn is_still(&self) -> bool {
        let Value::List(tracks) = &self.tracks else { return false };
        let is = |track: &Value, kind| track.get("type").and_then(Value::text) == Some(kind);
        let mut pictures = tracks.iter().filter(|track| is(track, "video")).peekable();
        self.loaded
            && pictures.peek().is_some()
            && pictures.all(|track| track.get("image").is_some_and(Value::is_set))
            && !tracks.iter().any(|track| is(track, "audio"))
    }

    /// The tracks of one type.
    fn tracks(&self, kind: &str) -> Vec<Track> {
        let Value::List(tracks) = &self.tracks else { return Vec::new() };
        if !self.loaded {
            return Vec::new();
        }
        let of_kind = tracks.iter().filter(|track| track.get("type").and_then(Value::text) == Some(kind));
        let track = |track: &Value| {
            let id = track.get("id")?.int()?;
            let named = ["title", "lang"].iter().find_map(|key| track.get(key)?.text());
            let title = named.map_or_else(|| format!("Track {id}"), str::to_owned);
            Some(Track { id, title, selected: track.get("selected").is_some_and(Value::is_set) })
        };
        of_kind.filter_map(track).collect()
    }
}

/// Opens a file, at its start or where it was: seconds, and whether it was paused.
fn open(mpv: &Mpv, shared: &Shared, file: &mut File, path: &Path, resume: Option<(f64, bool)>) -> Result<(), String> {
    (file.entry, file.loaded, file.started) = (None, false, false);
    {
        let mut state = shared.state();
        (state.path, state.error, state.opens) = (Some(path.to_owned()), None, file.opens);
        file.report(&mut state);
    }
    // (a full path: a relative name could read as an option or an address)
    let path = std::path::absolute(path).map_err(|e| e.to_string())?;
    let path = path.to_str().ok_or("the file's name is not valid text")?;
    let (seconds, paused) = resume.unwrap_or((0.0, false));
    mpv.command(&["set", "pause", if paused { "yes" } else { "no" }])?;
    let opened = mpv.command(&["loadfile", path, "replace", "-1", &format!("start={seconds}")])?;
    file.entry = opened.get("playlist_entry_id").and_then(Value::int);
    Ok(())
}

/// Does one command.
fn run(mpv: &Mpv, shared: &Shared, file: &mut File, command: Command) -> Result<(), String> {
    let set = |name: &str, value: &str| mpv.command(&["set", name, value]).map(drop);
    match command {
        Command::Open(path) => open(mpv, shared, file, &path, None),
        Command::Stop => {
            (file.entry, file.loaded, file.started) = (None, false, false);
            {
                let mut state = shared.state();
                (state.path, state.error) = (None, None);
                file.report(&mut state);
            }
            mpv.command(&["stop"]).map(drop)
        }
        Command::TogglePlay if file.ended => {
            mpv.command(&["seek", "0", "absolute+exact"])?;
            set("pause", "no")
        }
        Command::TogglePlay => mpv.command(&["cycle", "pause"]).map(drop),
        // (a seek fails when nothing is open: there is nothing to say about it)
        Command::SeekTo { seconds, exact } => {
            let how = if exact { "absolute+exact" } else { "absolute+keyframes" };
            let _ = mpv.command(&["seek", &seconds.to_string(), how]);
            Ok(())
        }
        Command::SeekBy(seconds) => {
            let _ = mpv.command(&["seek", &seconds.to_string(), "relative+exact"]);
            Ok(())
        }
        Command::SetVolume(volume) => set("volume", &volume.clamp(0.0, 100.0).to_string()),
        Command::SetMute(muted) => set("mute", if muted { "yes" } else { "no" }),
        Command::SetSpeed(speed) => set("speed", &speed.to_string()),
        // (an image never ends, so this leaves it alone)
        Command::SetRepeat(repeat) => set("loop-file", if repeat { "inf" } else { "no" }),
        Command::SetZoom(zoom, x, y) => {
            set("video-zoom", &zoom.to_string())?;
            set("video-pan-x", &x.to_string())?;
            set("video-pan-y", &y.to_string())
        }
        Command::SetTurns(turns) => set("video-rotate", &(turns.rem_euclid(4) * 90).to_string()),
        Command::SelectAudio(id) => set("aid", &id.to_string()),
        Command::SelectSubtitle(id) => set("sid", &id.map_or("no".into(), |id| id.to_string())),
    }
}
