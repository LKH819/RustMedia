//! What the person chose the mouse to do, for images and videos alike, and the file that keeps it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

use crate::actions::{Action, SEEK_STEP, VOLUME_STEP};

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
            Turn::Jump => "Jump 5 seconds",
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
            Turn::Jump => Some(Action::SeekBy(f64::from(way) * SEEK_STEP)),
            Turn::Zoom | Turn::Volume | Turn::Nothing => None,
        }
    }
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
        }
    }
}

/// Something that goes through all settings: the file's reader and writer, and the panel.
pub trait Visitor {
    /// `key`: its name in the file. `name`: its name in the panel. `offered`: what it can be set to.
    fn setting<T: Choice>(&mut self, key: &str, name: &str, offered: &[T], value: &mut T);
}

/// A click acts at once, before it can be known whether a second one follows. So it only does what a second one undoes.
const CLICK: &[Press] = &[Press::Play, Press::Nothing];
const PRESS: &[Press] = &[Press::Fullscreen, Press::Fit, Press::Play, Press::NextFile, Press::Mute, Press::Close, Press::Nothing];
const WHEEL: &[Turn] = &[Turn::Files, Turn::Zoom, Turn::Volume, Turn::Jump, Turn::Nothing];
const SIDE: &[Turn] = &[Turn::Files, Turn::Jump, Turn::Nothing];

impl Settings {
    /// Shows every setting to the visitor, in the panel's order.
    pub fn visit(&mut self, visitor: &mut impl Visitor) {
        visitor.setting("click", "Click", CLICK, &mut self.click);
        visitor.setting("double_click", "Double-click", PRESS, &mut self.double_click);
        visitor.setting("middle_click", "Middle-click", PRESS, &mut self.middle_click);
        visitor.setting("scroll", "Scroll", WHEEL, &mut self.scroll);
        visitor.setting("ctrl_scroll", "Ctrl + scroll", WHEEL, &mut self.ctrl_scroll);
        visitor.setting("side_buttons", "Side buttons", SIDE, &mut self.side_buttons);
    }

    /// From the file's text. What is missing or not understood has its default.
    fn parse(text: &str) -> Settings {
        struct Reader<'a>(Vec<(&'a str, &'a str)>);
        impl Visitor for Reader<'_> {
            fn setting<T: Choice>(&mut self, key: &str, _: &str, offered: &[T], value: &mut T) {
                let Some((_, written)) = self.0.iter().find(|(other, _)| *other == key) else { return };
                *value = offered.iter().copied().find(|choice| choice.key() == *written).unwrap_or(*value);
            }
        }
        let lines = text.trim_start_matches('\u{FEFF}').lines().filter_map(|line| {
            let (key, value) = line.split('#').next()?.split_once('=')?;
            Some((key.trim(), value.trim().trim_matches(['"', '\''])))
        });
        let mut settings = Settings::default();
        settings.visit(&mut Reader(lines.collect()));
        settings
    }

    fn text(mut self) -> String {
        struct Writer(String);
        impl Visitor for Writer {
            fn setting<T: Choice>(&mut self, key: &str, _: &str, offered: &[T], value: &mut T) {
                let offered: Vec<_> = offered.iter().map(|choice| choice.key()).collect();
                self.0 += &format!("{key} = \"{}\"  # {}\n", value.key(), offered.join(", "));
            }
        }
        let mut writer = Writer("# What the mouse does in RustMedia. The panel behind the gear writes this file.\n".into());
        self.visit(&mut writer);
        writer.0
    }

    fn read(path: &Path) -> Settings {
        // (no file is how everyone starts)
        std::fs::read(path).map(|bytes| Settings::parse(&String::from_utf8_lossy(&bytes))).unwrap_or_default()
    }

    fn write(self, path: &Path) -> std::io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // (beside it first: whatever happens, there is always one whole file)
        let new = path.with_extension(format!("{}.new", std::process::id()));
        std::fs::write(&new, self.text())?;
        std::fs::rename(&new, path).inspect_err(|_| _ = std::fs::remove_file(&new))
    }
}

/// What the store's thread is asked to do. `u64`: how many changes there had been.
enum Task {
    Read(u64),
    Write(Settings),
}

/// What it answers.
enum Answer {
    Read(u64, Settings),
    Written(Result<(), String>),
}

/// The settings that count now. The file is read and written on another thread, as a disk may take its time.
pub struct Store {
    settings: Settings,
    changes: u64,
    error: Option<String>,
    /// `None` only while it is dropped.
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
                    (Task::Read(changes), Some(path)) => Answer::Read(changes, Settings::read(path)),
                    (Task::Write(settings), Some(path)) => Answer::Written(settings.write(path).map_err(|e| e.to_string())),
                    (Task::Read(_), None) => continue,
                    (Task::Write(_), None) => Answer::Written(Err("there is no folder for settings".into())),
                };
                let _ = sender.send(answer);
                wake();
            }
        });
        let store = Store { settings: Settings::default(), changes: 0, error: None, tasks: Some(tasks), answers, thread: Some(thread) };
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
        for answer in self.answers.try_iter() {
            match answer {
                // (what was read before the last change is old)
                Answer::Read(changes, settings) if changes == self.changes => self.settings = settings,
                Answer::Read(..) => {}
                Answer::Written(result) => self.error = result.err(),
            }
        }
        before != (self.settings, self.error.clone())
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

impl Drop for Store {
    fn drop(&mut self) {
        // A change made just before closing is still saved.
        self.tasks = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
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
    };

    #[test]
    fn the_file_keeps_every_setting() {
        assert_eq!(Settings::parse(&OTHER.text()), OTHER);
        assert_eq!(Settings::parse(&Settings::default().text()), Settings::default());
    }

    #[test]
    fn what_is_not_understood_has_its_default() {
        for text in ["", "\0\u{1}garbage = = \"", "scroll = \"explode\"", "click = \"close\"", "side_buttons = \"zoom\"", "scroll"] {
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
        Settings::default().write(&path).unwrap();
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
    fn each_choice_does_what_it_says() {
        let at = (3.0, 4.0);
        let wheel = |turn: Turn, steps| turn.wheel(steps, Some(at), &mut Notches::default());
        assert_eq!(wheel(Turn::Zoom, 0.5), Some(Action::Zoom { steps: 0.5, at: Some(at) }));
        assert_eq!(wheel(Turn::Volume, -2.0), Some(Action::VolumeBy(-10.0)));
        assert_eq!(wheel(Turn::Jump, 1.0), Some(Action::SeekBy(5.0)));
        assert_eq!(wheel(Turn::Nothing, 1.0), None);
        assert_eq!([Turn::Files.button(-1), Turn::Files.button(1)], [Some(Action::Previous), Some(Action::Next)]);
        assert_eq!([Turn::Jump.button(-1), Turn::Nothing.button(1)], [Some(Action::SeekBy(-5.0)), None]);
        assert_eq!(Press::Fit.action(at), Some(Action::ToggleFit { at }));
        assert_eq!([Press::Close.action(at), Press::Nothing.action(at)], [Some(Action::Close), None]);
    }
}
