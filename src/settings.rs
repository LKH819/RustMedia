//! What the person chose: what the mouse and the keys do, how videos play, and how the window starts. And the file that keeps it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::actions::{Action, VOLUME_STEP};
use crate::keys::{self, Combo, Keys, SHORTCUTS};

/// Something that a setting can be set to.
pub trait Choice: Copy + PartialEq + 'static {
    /// In the file.
    fn key(self) -> &'static str;
    /// In the panel.
    fn label(self) -> &'static str;
}

/// What a click does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Play,
    Fullscreen,
    /// Between the whole picture and its actual size.
    Fit,
    NextFile,
    Mute,
    Close,
    Nothing,
}

impl Choice for Press {
    fn key(self) -> &'static str {
        match self {
            Press::Play => "play",
            Press::Fullscreen => "fullscreen",
            Press::Fit => "fit",
            Press::NextFile => "next",
            Press::Mute => "mute",
            Press::Close => "close",
            Press::Nothing => "nothing",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Press::Play => "Play or pause",
            Press::Fullscreen => "Fullscreen",
            Press::Fit => "Fit / actual size",
            Press::NextFile => "Next file",
            Press::Mute => "Mute",
            Press::Close => "Close",
            Press::Nothing => "Nothing",
        }
    }
}

impl Press {
    /// `at`: where the mouse is.
    pub fn action(self, at: (f32, f32)) -> Option<Action> {
        Some(match self {
            Press::Play => Action::TogglePlay,
            Press::Fullscreen => Action::ToggleFullscreen,
            Press::Fit => Action::ToggleFit { at },
            Press::NextFile => Action::Next,
            Press::Mute => Action::ToggleMute,
            Press::Close => Action::Close,
            Press::Nothing => return None,
        })
    }
}

/// What something with two directions does: the wheel, or the two buttons at the mouse's side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Files,
    Zoom,
    Volume,
    Jump,
    Nothing,
}

impl Choice for Turn {
    fn key(self) -> &'static str {
        match self {
            Turn::Files => "files",
            Turn::Zoom => "zoom",
            Turn::Volume => "volume",
            Turn::Jump => "jump",
            Turn::Nothing => "nothing",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Turn::Files => "Previous / next file",
            Turn::Zoom => "Zoom",
            Turn::Volume => "Volume",
            Turn::Jump => "Jump back / forward",
            Turn::Nothing => "Nothing",
        }
    }
}

/// Adds up the wheel. A touchpad sends many small parts of a notch, and files only change by whole ones.
#[derive(Clone, Copy, Debug, Default)]
pub struct Notches(f32);

impl Notches {
    /// Adds a turn. Returns 1 or -1 when a notch is full, else 0. A turn by several at once counts as one, so that no file is
    /// passed unseen.
    fn add(&mut self, steps: f32) -> i32 {
        if self.0 * steps < 0.0 {
            self.0 = 0.0; // (it goes the other way now)
        }
        self.0 += steps;
        // (a little less than a notch counts: thirds of one do not add up to exactly 1)
        if self.0.abs() < 0.99 {
            return 0;
        }
        let way = self.0.signum() as i32;
        self.0 = 0.0;
        way
    }
}

/// The notches of a mouse wheel on a Mac, which speeds the wheel up: a slow notch arrives as a small part of a line.
pub fn whole_notches(lines: f32) -> f32 {
    if lines == 0.0 { 0.0 } else { lines.signum() * lines.abs().max(1.0) }
}

impl Turn {
    /// What the wheel does. `steps`: notches, away from the person when positive. `at`: where the mouse is.
    pub fn wheel(self, steps: f32, at: Option<(f32, f32)>, notches: &mut Notches) -> Option<Action> {
        match self {
            Turn::Zoom => Some(Action::Zoom { steps, at }),
            Turn::Volume => Some(Action::VolumeBy(f64::from(steps) * VOLUME_STEP)),
            // Towards the person is on through the folder, as it is down a page. For a jump, away is ahead, as it is more volume.
            Turn::Files => self.button(-notches.add(steps)),
            Turn::Jump => self.button(notches.add(steps)),
            Turn::Nothing => None,
        }
    }

    /// What a side button does: 1 for forward, -1 for back.
    pub fn button(self, way: i32) -> Option<Action> {
        match self {
            _ if way == 0 => None,
            Turn::Files => Some(if way > 0 { Action::Next } else { Action::Previous }),
            Turn::Jump => Some(Action::Jump(way)),
            Turn::Zoom | Turn::Volume | Turn::Nothing => None,
        }
    }
}

/// How far a jump in a video goes: the seconds, and how the file and the panel write them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Jump(u8, &'static str, &'static str);

impl Jump {
    pub fn seconds(self) -> u8 {
        self.0
    }
}

impl Choice for Jump {
    fn key(self) -> &'static str {
        self.1
    }

    fn label(self) -> &'static str {
        self.2
    }
}

/// Something that is on or off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    Off,
    On,
}

impl Choice for Switch {
    fn key(self) -> &'static str {
        match self {
            Switch::Off => "off",
            Switch::On => "on",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Switch::Off => "Off",
            Switch::On => "On",
        }
    }
}

/// How large the window is when it opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Startup {
    /// As large as its first file, as far as the screen allows.
    File,
    /// As it was when a window was last closed.
    Last,
    Maximized,
    Fullscreen,
}

impl Choice for Startup {
    fn key(self) -> &'static str {
        match self {
            Startup::File => "file",
            Startup::Last => "last",
            Startup::Maximized => "maximized",
            Startup::Fullscreen => "fullscreen",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Startup::File => "Fit the file",
            Startup::Last => "Same as last time",
            Startup::Maximized => "Maximized",
            Startup::Fullscreen => "Fullscreen",
        }
    }
}

/// How large the window was when it was closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastWindow {
    /// In points, so it looks as large on a screen with another scaling. When it was maximized or fullscreen, its size before.
    pub size: (u32, u32),
    pub maximized: bool,
}

/// Its name in the file. The panel does not show it.
const LAST_WINDOW: &str = "last_window";

impl LastWindow {
    /// From 960x600, or 960x600 maximized.
    fn parse(text: &str) -> Option<LastWindow> {
        let (size, state) = text.split_once(' ').unwrap_or((text, ""));
        let (w, h) = size.split_once('x')?;
        let side = |side: &str| side.parse().ok().filter(|side| (1..=100_000).contains(side));
        Some(LastWindow { size: (side(w)?, side(h)?), maximized: state == "maximized" })
    }

    fn text(self) -> String {
        let (w, h) = self.size;
        format!("{w}x{h}{}", if self.maximized { " maximized" } else { "" })
    }
}

/// How loud videos were, for the next start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sound {
    /// 0 to 100.
    pub volume: u8,
    pub muted: bool,
}

/// Its name in the file.
const SOUND: &str = "last_volume";

impl Sound {
    /// From 55, or 55 muted.
    fn parse(text: &str) -> Option<Sound> {
        let (volume, state) = text.split_once(' ').unwrap_or((text, ""));
        Some(Sound { volume: volume.parse().ok().filter(|volume| *volume <= 100)?, muted: state == "muted" })
    }

    fn text(self) -> String {
        format!("{}{}", self.volume, if self.muted { " muted" } else { "" })
    }
}

/// Where the window's middle was when it was closed, in pixels of the whole desktop, or on a Mac in points. The middle, because the next file may need
/// a window of another size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place(pub i32, pub i32);

/// Its name in the file.
const PLACE: &str = "last_place";

impl Place {
    /// From 1920,1080. A screen left of the main one has negative numbers.
    fn parse(text: &str) -> Option<Place> {
        let (x, y) = text.split_once(',')?;
        let along = |along: &str| along.trim().parse().ok().filter(|along| (-1_000_000..=1_000_000).contains(along));
        Some(Place(along(x)?, along(y)?))
    }

    fn text(self) -> String {
        format!("{},{}", self.0, self.1)
    }
}

/// What the last window left for the next one, as far as it was kept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Last {
    pub window: Option<LastWindow>,
    pub place: Option<Place>,
    pub sound: Option<Sound>,
}

/// Everything that can be set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub click: Press,
    pub double_click: Press,
    pub middle_click: Press,
    pub scroll: Turn,
    pub ctrl_scroll: Turn,
    pub side_buttons: Turn,
    pub keys: Keys,
    pub jump: Jump,
    /// Whether a video starts again when it ends.
    pub repeat: Switch,
    pub startup: Startup,
    /// Whether newer versions are installed by themselves.
    pub auto_update: Switch,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            click: Press::Play,
            double_click: Press::Fullscreen,
            middle_click: Press::Fit,
            scroll: Turn::Files,
            ctrl_scroll: Turn::Zoom,
            side_buttons: Turn::Files,
            keys: Keys::default(),
            jump: FIVE_SECONDS,
            repeat: Switch::Off,
            startup: Startup::File,
            auto_update: Switch::On,
        }
    }
}

/// The settings that belong together: a tab of the panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Category {
    #[default]
    Playback,
    Mouse,
    Keys,
    General,
}

impl Category {
    /// In the panel's order.
    pub const ALL: [Category; 4] = [Category::Playback, Category::Mouse, Category::Keys, Category::General];

    /// On its tab.
    pub fn label(self) -> &'static str {
        match self {
            Category::Playback => "Playback",
            Category::Mouse => "Mouse",
            Category::Keys => "Keys",
            Category::General => "General",
        }
    }
}

/// Something that goes through settings: the file's reader and writer, and the panel.
pub trait Visitor {
    /// `key`: its name in the file. `name`: its name in the panel. `offered`: what it can be set to.
    fn setting<T: Choice>(&mut self, key: &str, name: &str, offered: &[T], value: &mut T);
    /// The key of the shortcut at this place in [`SHORTCUTS`].
    fn shortcut(&mut self, at: usize, combo: &mut Option<Combo>);
}

/// A click acts at once, before it can be known whether a second one follows. So it only does what a second one undoes.
const CLICK: &[Press] = &[Press::Play, Press::Nothing];
const PRESS: &[Press] = &[Press::Fullscreen, Press::Fit, Press::Play, Press::NextFile, Press::Mute, Press::Close, Press::Nothing];
const WHEEL: &[Turn] = &[Turn::Files, Turn::Zoom, Turn::Volume, Turn::Jump, Turn::Nothing];
const SIDE: &[Turn] = &[Turn::Files, Turn::Jump, Turn::Nothing];
const FIVE_SECONDS: Jump = Jump(5, "5", "5 seconds");
const JUMP: &[Jump] = &[
    Jump(3, "3", "3 seconds"),
    FIVE_SECONDS,
    Jump(10, "10", "10 seconds"),
    Jump(15, "15", "15 seconds"),
    Jump(30, "30", "30 seconds"),
    Jump(60, "60", "60 seconds"),
];
const SWITCH: &[Switch] = &[Switch::Off, Switch::On];
const STARTUP: &[Startup] = &[Startup::File, Startup::Last, Startup::Maximized, Startup::Fullscreen];

/// The file's lines, as names with what they are set to.
fn entries(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.trim_start_matches('\u{FEFF}').lines().filter_map(|line| {
        let (key, value) = line.split('#').next()?.split_once('=')?;
        Some((key.trim(), value.trim().trim_matches(['"', '\''])))
    })
}

/// Takes what the file's lines say. What is missing or not understood stays as it was.
struct Reader<'a>(Vec<(&'a str, &'a str)>);

impl Reader<'_> {
    fn written(&self, key: &str) -> Option<&str> {
        self.0.iter().find(|(other, _)| *other == key).map(|(_, written)| *written)
    }
}

impl Visitor for Reader<'_> {
    fn setting<T: Choice>(&mut self, key: &str, _: &str, offered: &[T], value: &mut T) {
        let Some(written) = self.written(key) else { return };
        *value = offered.iter().copied().find(|choice| choice.key() == written).unwrap_or(*value);
    }

    fn shortcut(&mut self, at: usize, combo: &mut Option<Combo>) {
        *combo = self.written(SHORTCUTS[at].key).and_then(keys::parse).unwrap_or(*combo);
    }
}

/// Writes the file's lines.
struct Writer(String);

impl Visitor for Writer {
    fn setting<T: Choice>(&mut self, key: &str, _: &str, offered: &[T], value: &mut T) {
        let offered: Vec<_> = offered.iter().map(|choice| choice.key()).collect();
        self.0 += &format!("{key} = \"{}\"  # {}\n", value.key(), offered.join(", "));
    }

    fn shortcut(&mut self, at: usize, combo: &mut Option<Combo>) {
        self.0 += &format!("{} = \"{}\"\n", SHORTCUTS[at].key, keys::text(*combo));
    }
}

impl Settings {
    /// Shows the settings of one category to the visitor, in the panel's order.
    pub fn visit(&mut self, category: Category, visitor: &mut impl Visitor) {
        match category {
            Category::Playback => {
                visitor.setting("jump_seconds", "Jump", JUMP, &mut self.jump);
                visitor.setting("loop_videos", "Loop videos", SWITCH, &mut self.repeat);
            }
            Category::Mouse => {
                visitor.setting("click", "Click", CLICK, &mut self.click);
                visitor.setting("double_click", "Double-click", PRESS, &mut self.double_click);
                visitor.setting("middle_click", "Middle-click", PRESS, &mut self.middle_click);
                visitor.setting("scroll", "Scroll", WHEEL, &mut self.scroll);
                let name = if cfg!(target_os = "macos") { "Cmd + scroll" } else { "Ctrl + scroll" };
                visitor.setting("ctrl_scroll", name, WHEEL, &mut self.ctrl_scroll);
                visitor.setting("side_buttons", "Side buttons", SIDE, &mut self.side_buttons);
            }
            Category::Keys => {
                for (at, combo) in self.keys.0.iter_mut().enumerate() {
                    visitor.shortcut(at, combo);
                }
            }
            Category::General => {
                visitor.setting("startup_size", "Startup size", STARTUP, &mut self.startup);
                // (the Mac version does not update itself)
                if cfg!(windows) {
                    visitor.setting("auto_update", "Auto-update", SWITCH, &mut self.auto_update);
                }
            }
        }
    }

    /// Sets one category as it is at first.
    pub fn reset(&mut self, category: Category) {
        let mut first = Writer(String::new());
        Settings::default().visit(category, &mut first);
        self.visit(category, &mut Reader(entries(&first.0).collect()));
    }

    /// What is in the file now, for a process that has no window to wait for a [`Store`].
    pub fn read(path: Option<PathBuf>) -> Settings {
        path.map_or_else(Settings::default, |path| Kept::read(&path).settings)
    }

    /// From the file's text. What is missing or not understood has its default.
    fn parse(text: &str) -> Settings {
        let mut settings = Settings::default();
        let mut reader = Reader(entries(text).collect());
        for category in Category::ALL {
            settings.visit(category, &mut reader);
        }
        settings
    }

    fn text(mut self) -> String {
        let mut writer = Writer("# RustMedia's settings. The panel behind the gear writes this file.\n".into());
        for category in Category::ALL {
            if category == Category::Keys {
                writer.0 += "# Keys are written like R, F5, Space, Ctrl+Left or Shift+R. Without a key: none.\n";
            }
            self.visit(category, &mut writer);
        }
        writer.0
    }
}

/// What the file holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Kept {
    settings: Settings,
    last: Last,
}

impl Kept {
    fn read(path: &Path) -> Kept {
        // (no file is how everyone starts)
        let text = std::fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
        let value = |name| entries(&text).find(|(key, _)| *key == name).map(|(_, value)| value);
        let last = Last {
            window: value(LAST_WINDOW).and_then(LastWindow::parse),
            place: value(PLACE).and_then(Place::parse),
            sound: value(SOUND).and_then(Sound::parse),
        };
        Kept { settings: Settings::parse(&text), last }
    }

    fn write(self, path: &Path) -> std::io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // (beside it first: whatever happens, there is always one whole file)
        let new = path.with_extension(format!("{}.new", std::process::id()));
        let Last { window, place, sound } = self.last;
        let last = [(LAST_WINDOW, window.map(LastWindow::text)), (PLACE, place.map(Place::text)), (SOUND, sound.map(Sound::text))];
        let last: String = last.into_iter().filter_map(|(key, text)| Some(format!("{key} = \"{}\"\n", text?))).collect();
        std::fs::write(&new, self.settings.text() + &last)?;
        std::fs::rename(&new, path).inspect_err(|_| _ = std::fs::remove_file(&new))
    }
}

/// What the store's thread is asked to do. `u64`: how many changes there had been.
#[allow(clippy::large_enum_variant)] // (only a few exist at a time)
enum Task {
    Read(u64),
    Write(Settings),
    /// What is `None` stays as it is in the file.
    Remember(Last),
}

/// What it answers.
#[allow(clippy::large_enum_variant)] // (only a few exist at a time)
enum Answer {
    Read(u64, Kept),
    Written(Result<(), String>),
}

/// The settings that count now. The file is read and written on another thread, as a disk may take its time.
pub struct Store {
    settings: Settings,
    last: Last,
    changes: u64,
    error: Option<String>,
    /// `None` once it is finished.
    tasks: Option<Sender<Task>>,
    answers: Receiver<Answer>,
    thread: Option<JoinHandle<()>>,
}

impl Store {
    /// Starts reading the file, and has the defaults until then. `wake` is called, from another thread, when there is
    /// something for [`Store::update`]. Without a path nothing is kept.
    pub fn open(path: Option<PathBuf>, wake: Arc<dyn Fn() + Send + Sync>) -> Store {
        let (tasks, inbox) = channel();
        let (sender, answers) = channel();
        let thread = std::thread::spawn(move || {
            for task in inbox {
                let answer = match (task, &path) {
                    (Task::Read(changes), Some(path)) => Answer::Read(changes, Kept::read(path)),
                    // (each changes only its own part: the rest may come from another window)
                    (Task::Write(settings), Some(path)) => {
                        Answer::Written(Kept { settings, ..Kept::read(path) }.write(path).map_err(|e| e.to_string()))
                    }
                    (Task::Remember(last), Some(path)) => {
                        let Kept { settings, last: old } = Kept::read(path);
                        let last = Last { window: last.window.or(old.window), place: last.place.or(old.place), sound: last.sound.or(old.sound) };
                        Answer::Written(Kept { settings, last }.write(path).map_err(|e| e.to_string()))
                    }
                    (Task::Read(_), None) => continue,
                    (Task::Write(_) | Task::Remember(..), None) => Answer::Written(Err("there is no folder for settings".into())),
                };
                let _ = sender.send(answer);
                wake();
            }
        });
        let store = Store { settings: Settings::default(), last: Last::default(), changes: 0, error: None, tasks: Some(tasks), answers, thread: Some(thread) };
        store.reload();
        store
    }

    fn ask(&self, task: Task) {
        if let Some(tasks) = &self.tasks {
            let _ = tasks.send(task);
        }
    }

    /// Reads the file again: another window may have changed it.
    pub fn reload(&self) {
        self.ask(Task::Read(self.changes));
    }

    /// Takes in what was read. True when something changed.
    pub fn update(&mut self) -> bool {
        let before = (self.settings, self.error.clone());
        while let Ok(answer) = self.answers.try_recv() {
            self.take(answer);
        }
        before != (self.settings, self.error.clone())
    }

    /// Waits for the first answer, but no longer than this. The file is small, and was asked for a while ago.
    pub fn wait(&mut self, most: Duration) {
        if let Ok(answer) = self.answers.recv_timeout(most) {
            self.take(answer);
        }
    }

    fn take(&mut self, answer: Answer) {
        match answer {
            // (what was read before the last change is old)
            Answer::Read(changes, kept) if changes == self.changes => {
                (self.settings, self.last) = (kept.settings, kept.last);
            }
            Answer::Read(..) => {}
            Answer::Written(result) => self.error = result.err(),
        }
    }

    /// What the last window left.
    pub fn last(&self) -> Last {
        self.last
    }

    /// Keeps what this window leaves for the next one. What is `None` stays as it was.
    pub fn remember(&self, last: Last) {
        if last != Last::default() {
            self.ask(Task::Remember(last));
        }
    }

    pub fn get(&self) -> Settings {
        self.settings
    }

    /// Why the last change could not be saved.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Changes the settings, and has them saved.
    pub fn set(&mut self, settings: Settings) {
        self.settings = settings;
        self.changes += 1;
        self.ask(Task::Write(settings));
    }
}

impl Store {
    /// Waits until every change is saved. None can be made after this.
    pub fn finish(&mut self) {
        self.tasks = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // A change made just before closing is still saved.
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OTHER: Settings = Settings {
        click: Press::Nothing,
        double_click: Press::Close,
        middle_click: Press::Mute,
        scroll: Turn::Volume,
        ctrl_scroll: Turn::Jump,
        side_buttons: Turn::Jump,
        keys: Keys([None; keys::COUNT]),
        jump: JUMP[4],
        repeat: Switch::On,
        startup: Startup::Last,
        // (only what the file keeps can come back from it)
        auto_update: if cfg!(windows) { Switch::Off } else { Switch::On },
    };
    const LAST: LastWindow = LastWindow { size: (960, 600), maximized: true };

    #[test]
    fn the_file_keeps_every_setting() {
        assert_eq!(Settings::parse(&OTHER.text()), OTHER);
        assert_eq!(Settings::parse(&Settings::default().text()), Settings::default());
    }

    #[test]
    fn a_category_is_reset_without_the_others() {
        for category in Category::ALL {
            let mut settings = OTHER;
            settings.reset(category);
            assert_ne!(settings, OTHER, "{category:?}");
            // The rest is as it was, and reset too it is all at first.
            for other in Category::ALL.into_iter().filter(|other| *other != category) {
                let lines = |mut settings: Settings| {
                    let mut writer = Writer(String::new());
                    settings.visit(other, &mut writer);
                    writer.0
                };
                assert_eq!(lines(settings), lines(OTHER), "{category:?} changed {other:?}");
            }
            Category::ALL.into_iter().for_each(|other| settings.reset(other));
            assert_eq!(settings, Settings::default());
        }
    }

    #[test]
    fn an_older_or_edited_file_keeps_what_it_says_about_keys() {
        let settings = Settings::parse(&format!("click = \"nothing\"\nkey_mute = \"{}+Shift+M\" # mine\nkey_play = 'none'\nkey_fit = \"Hash\"\nkey_slower = \"banana\"\n", keys::MAIN));
        let mut wanted = Settings { click: Press::Nothing, ..Settings::default() };
        for (at, shortcut) in SHORTCUTS.iter().enumerate() {
            match shortcut.key {
                "key_mute" => wanted.keys.0[at] = keys::parse(&format!("{}+Shift+M", keys::MAIN)).unwrap(),
                "key_play" => wanted.keys.0[at] = None,
                "key_fit" => wanted.keys.0[at] = keys::parse("Hash").unwrap(),
                _ => {}
            }
        }
        assert_eq!(settings, wanted);
        assert_eq!(Settings::parse(&settings.text()), settings);
    }

    #[test]
    fn what_is_not_understood_has_its_default() {
        for text in ["", "\0\u{1}garbage = = \"", "scroll = \"explode\"", "click = \"close\"", "side_buttons = \"zoom\"", "jump_seconds = \"7\"", "scroll"] {
            assert_eq!(Settings::parse(text), Settings::default(), "{text:?}");
        }
        let mine = "\u{FEFF}# mine\r\n  scroll='zoom' # I like it\r\nnew_thing = 3\r\ndouble_click = \"nonsense\"\r\n";
        assert_eq!(Settings::parse(mine), Settings { scroll: Turn::Zoom, ..Settings::default() });
    }

    #[test]
    fn a_change_is_there_after_closing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new folder").join("settings.toml");
        let open = || {
            let (sender, woken) = channel();
            let mut store = Store::open(Some(path.clone()), Arc::new(move || _ = sender.send(())));
            woken.recv().unwrap();
            store.update();
            (store, woken)
        };
        let (mut first, _) = open();
        assert_eq!(first.get(), Settings::default());
        first.set(Settings::default());
        first.set(OTHER);
        drop(first);
        let (mut second, woken) = open();
        assert_eq!(second.get(), OTHER);
        // Another window changes the file, and this one looks again.
        Kept::default().write(&path).unwrap();
        second.reload();
        woken.recv().unwrap();
        assert!(second.update());
        assert_eq!(second.get(), Settings::default());
        // What was asked for before a change does not undo it.
        second.reload();
        second.set(OTHER);
        for _ in 0..2 {
            woken.recv().unwrap();
        }
        second.update();
        assert_eq!((second.get(), second.error()), (OTHER, None));
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1, "nothing is left beside the file");
    }

    #[test]
    fn the_last_window_is_kept_beside_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        let open = || {
            let mut store = Store::open(Some(path.clone()), Arc::new(|| {}));
            store.wait(Duration::from_secs(10));
            store
        };
        let mut first = open();
        assert_eq!(first.last(), Last::default());
        first.set(OTHER);
        let second = open(); // (opened before the first one closes, so it may not know the change)
        let place = Some(Place(-1720, 1098));
        first.remember(Last { window: Some(LAST), place, sound: None });
        drop(first);
        assert_eq!(Kept::read(&path), Kept { settings: OTHER, last: Last { window: Some(LAST), place, sound: None } });
        let small = LastWindow { size: (480, 320), maximized: false };
        second.remember(Last { window: Some(small), ..Last::default() });
        drop(second);
        // (the second window was not moved, so the first one's place stays)
        let last = Last { window: Some(small), place, sound: None };
        assert_eq!(Kept::read(&path), Kept { settings: OTHER, last }, "closing a window changes no setting");
        let mut third = open();
        assert_eq!(third.last(), last);
        third.set(Settings::default());
        drop(third);
        assert_eq!(Kept::read(&path), Kept { settings: Settings::default(), last });
    }

    #[test]
    fn the_volume_is_kept_and_only_changed_by_who_changed_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        let open = || {
            let mut store = Store::open(Some(path.clone()), Arc::new(|| {}));
            store.wait(Duration::from_secs(10));
            store
        };
        let first = open();
        assert_eq!(first.last(), Last::default());
        first.remember(Last::default());
        drop(first);
        assert!(!path.exists(), "nothing was changed, so nothing is written");
        let (first, mut second) = (open(), open());
        let quiet = Sound { volume: 35, muted: true };
        first.remember(Last { sound: Some(quiet), ..Last::default() });
        drop(first);
        // The other window knows nothing of it, and does not undo it with what it saves.
        second.set(OTHER);
        second.remember(Last { window: Some(LAST), ..Last::default() });
        drop(second);
        assert_eq!(open().last().sound, Some(quiet));
        assert_eq!(Kept::read(&path), Kept { settings: OTHER, last: Last { window: Some(LAST), place: None, sound: Some(quiet) } });
    }

    #[test]
    fn a_volume_that_makes_no_sense_is_none() {
        assert_eq!(Sound::parse("0"), Some(Sound { volume: 0, muted: false }));
        assert_eq!(Sound::parse("100 muted"), Some(Sound { volume: 100, muted: true }));
        for text in ["", "muted", "101", "-5", "300", "NaN", "5.5"] {
            assert_eq!(Sound::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_last_window_that_makes_no_sense_is_none() {
        assert_eq!(LastWindow::parse("960x600 maximized"), Some(LAST));
        for text in ["", "x", "960", "0x600", "-5x600", "960x600000000", "960xNaN", "99999999999999x5"] {
            assert_eq!(LastWindow::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_last_place_that_makes_no_sense_is_none() {
        assert_eq!(Place::parse("-1720,1098"), Some(Place(-1720, 1098)));
        assert_eq!(Place::parse(&Place(0, -5).text()), Some(Place(0, -5)));
        for text in ["", ",", "5", "5,", "5,x", "1.5,2", "NaN,0", "99999999999999,5", "2147483647,0", "1,2,3"] {
            assert_eq!(Place::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_change_that_cannot_be_saved_says_so_and_still_counts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("file"), "").unwrap();
        for path in [None, Some(dir.path().join("file").join("settings.toml"))] {
            let (sender, woken) = channel();
            let mut store = Store::open(path.clone(), Arc::new(move || _ = sender.send(())));
            store.set(OTHER);
            for _ in 0..if path.is_some() { 2 } else { 1 } {
                woken.recv().unwrap();
            }
            assert!(store.update());
            assert_eq!(store.get(), OTHER);
            assert!(store.error().is_some());
        }
    }

    #[test]
    fn the_wheel_changes_files_by_whole_notches() {
        let mut notches = Notches::default();
        let mut turn = |steps| Turn::Files.wheel(steps, None, &mut notches);
        assert_eq!([turn(-1.0), turn(1.0), turn(-3.0)], [Some(Action::Next), Some(Action::Previous), Some(Action::Next)]);
        // A touchpad: parts of a notch add up, and turning back starts anew.
        assert_eq!([turn(-0.4), turn(-0.4), turn(-0.4), turn(-0.4)], [None, None, Some(Action::Next), None]);
        assert_eq!([turn(0.7), turn(0.4)], [None, Some(Action::Previous)]);
    }

    #[test]
    fn every_notch_of_a_macs_wheel_counts() {
        assert_eq!([0.1, -0.1, 1.0, -3.5, 0.0, -0.0].map(whole_notches), [1.0, -1.0, 1.0, -3.5, 0.0, 0.0]);
        let mut notches = Notches::default();
        let mut turn = |lines| Turn::Files.wheel(whole_notches(lines), None, &mut notches);
        assert_eq!([turn(-0.1), turn(-0.1), turn(0.1)], [Some(Action::Next), Some(Action::Next), Some(Action::Previous)]);
    }

    #[test]
    fn what_is_remembered_is_saved_once_the_store_is_finished() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        let last = Last { window: Some(LAST), place: Some(Place(5, 6)), sound: Some(Sound { volume: 35, muted: false }) };
        let mut store = Store::open(Some(path.clone()), Arc::new(|| {}));
        store.remember(last);
        store.finish();
        // (the store still lives: a Mac ends the program without dropping it)
        assert_eq!(Kept::read(&path).last, last);
        store.finish();
    }

    #[test]
    fn each_choice_does_what_it_says() {
        let at = (3.0, 4.0);
        let wheel = |turn: Turn, steps| turn.wheel(steps, Some(at), &mut Notches::default());
        assert_eq!(wheel(Turn::Zoom, 0.5), Some(Action::Zoom { steps: 0.5, at: Some(at) }));
        assert_eq!(wheel(Turn::Volume, -2.0), Some(Action::VolumeBy(-10.0)));
        assert_eq!(wheel(Turn::Jump, 1.0), Some(Action::Jump(1)));
        assert_eq!(wheel(Turn::Nothing, 1.0), None);
        assert_eq!([Turn::Files.button(-1), Turn::Files.button(1)], [Some(Action::Previous), Some(Action::Next)]);
        assert_eq!([Turn::Jump.button(-1), Turn::Nothing.button(1)], [Some(Action::Jump(-1)), None]);
        assert_eq!(Press::Fit.action(at), Some(Action::ToggleFit { at }));
        assert_eq!([Press::Close.action(at), Press::Nothing.action(at)], [Some(Action::Close), None]);
    }
}
