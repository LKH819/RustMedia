//! The files around the open one: what Left and Right move through.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use notify::event::{EventKind, ModifyKind};
use notify::{RecursiveMode, Watcher};

use crate::media::kind_of;

/// Changes are gathered this long before the folder is listed again: copying in a hundred photos is one change, not a hundred.
const GATHER: Duration = Duration::from_millis(200);

/// Compares names the way people read them: `img2` before `img10`, and capitals make no difference. Different names are never
/// equal, so a name has one place in a list.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let order = match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                // Numbers are compared as text without their leading zeros, longer first being larger, so any length works.
                let number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let digits: String = std::iter::from_fn(|| chars.next_if(char::is_ascii_digit)).collect();
                    digits.trim_start_matches('0').to_owned()
                };
                let (m, n) = (number(&mut x), number(&mut y));
                m.len().cmp(&n.len()).then_with(|| m.cmp(&n))
            }
            (Some(c), Some(d)) => {
                x.next();
                y.next();
                c.to_lowercase().cmp(d.to_lowercase())
            }
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

/// [`natural_cmp`] of two files' names.
fn by_name(a: &Path, b: &Path) -> Ordering {
    let name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    natural_cmp(&name(a), &name(b))
}

/// The files of `folder` this program opens, in order. `None` when it cannot be read.
fn list(folder: &Path) -> Option<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        // (`._photo.jpg` is a note macOS leaves beside photo.jpg on other systems' drives, not a photo)
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with("._"))
        .map(|entry| entry.path())
        .filter(|path| kind_of(path).is_some() && path.is_file())
        .collect();
    files.sort_by(|a, b| by_name(a, b));
    Some(files)
}

/// What the listing thread waits for.
enum Message {
    Changed,
    Stop,
}

/// Lists the folder now and after every change, until told to stop.
fn watch(folder: &Path, messages: (Sender<Message>, &Receiver<Message>), found: &Sender<Vec<PathBuf>>, wake: &(dyn Fn() + Send + Sync)) {
    let (sender, inbox) = messages;
    // (before the first listing, so nothing that changes meanwhile is missed)
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let matters = event.map_or(true, |event| match event.kind {
            EventKind::Create(_) | EventKind::Remove(_) | EventKind::Any | EventKind::Other => true,
            // (a file being written is not a change to the list)
            EventKind::Modify(kind) => matches!(kind, ModifyKind::Name(_) | ModifyKind::Any),
            _ => false,
        });
        if matters {
            let _ = sender.send(Message::Changed);
        }
    });
    // Some network drives cannot be watched. The first list is still good then.
    let _watcher = watcher.and_then(|mut watcher| watcher.watch(folder, RecursiveMode::NonRecursive).map(|()| watcher));
    let mut last = None;
    loop {
        // (a folder that cannot be read any more, like a drive that was pulled out, keeps its last list)
        if let Some(files) = list(folder)
            && last.as_ref() != Some(&files)
        {
            last = Some(files.clone());
            if found.send(files).is_err() {
                return;
            }
            wake();
        }
        let Ok(Message::Changed) = inbox.recv() else { return };
        let until = Instant::now() + GATHER;
        while let Ok(message) = inbox.recv_timeout(until.saturating_duration_since(Instant::now())) {
            if matches!(message, Message::Stop) {
                return;
            }
        }
    }
}

/// The open file and the ones beside it.
pub struct Folder {
    current: PathBuf,
    /// `None` until the folder has been listed.
    files: Option<Vec<PathBuf>>,
    found: Receiver<Vec<PathBuf>>,
    messages: Sender<Message>,
}

impl Folder {
    /// Starts listing the folder `file` is in, and returns at once. `wake` is called, from another thread, when
    /// [`Folder::poll`] has something new.
    pub fn open(file: &Path, wake: Arc<dyn Fn() + Send + Sync>) -> Folder {
        let current = std::path::absolute(file).unwrap_or_else(|_| file.to_owned());
        let (messages, inbox) = channel();
        let (sender, found) = channel();
        if let Some(folder) = current.parent().map(Path::to_owned) {
            let messages = messages.clone();
            std::thread::spawn(move || watch(&folder, (messages, &inbox), &sender, &*wake));
        }
        Folder { current, files: None, found, messages }
    }

    /// Takes in what was found since the last call. True when the list changed.
    pub fn poll(&mut self) -> bool {
        let Some(files) = self.found.try_iter().last() else { return false };
        if !files.contains(&self.current) {
            // (Windows opens `PHOTO.JPG` for `photo.jpg`: the name on the disk is the one in the list)
            let same = |file: &&PathBuf| file.to_string_lossy().to_lowercase() == self.current.to_string_lossy().to_lowercase();
            if let Some(file) = files.iter().find(same) {
                self.current = file.clone();
            }
        }
        self.files = Some(files);
        true
    }

    /// The open file. It stays the open file when it is deleted.
    pub fn current(&self) -> &Path {
        &self.current
    }

    /// Whether `file` is in this folder, so the list can be kept.
    pub fn holds(&self, file: &Path) -> bool {
        file.parent() == self.current.parent()
    }

    /// Goes to a file of this folder.
    pub fn go_to(&mut self, file: &Path) {
        self.current = file.to_owned();
    }

    /// The open file's number, from 1, and how many there are. `None` until the folder is listed, or when the file is gone.
    pub fn position(&self) -> Option<(usize, usize)> {
        let files = self.files.as_ref()?;
        Some((files.iter().position(|file| *file == self.current)? + 1, files.len()))
    }

    /// The files after and before the open one. They are found by name, so this works for a file that is gone too.
    pub fn neighbours(&self) -> [Option<PathBuf>; 2] {
        let files = self.files.as_deref().unwrap_or_default();
        let before = files.partition_point(|file| by_name(file, &self.current) == Ordering::Less);
        let after = files.partition_point(|file| by_name(file, &self.current) != Ordering::Greater);
        [files.get(after).cloned(), before.checked_sub(1).map(|i| files[i].clone())]
    }

    /// Moves to the next file. `None`, and no move, at the end.
    pub fn go_next(&mut self) -> Option<PathBuf> {
        let [next, _] = self.neighbours();
        self.current.clone_from(next.as_ref()?);
        next
    }

    /// Moves to the previous file. `None`, and no move, at the start.
    pub fn go_previous(&mut self) -> Option<PathBuf> {
        let [_, previous] = self.neighbours();
        self.current.clone_from(previous.as_ref()?);
        previous
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = self.messages.send(Message::Stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Waits, at most 2 s, until the list changed and is as wanted.
    fn wait_for(folder: &mut Folder, done: impl Fn(&Folder) -> bool) {
        let start = Instant::now();
        loop {
            let changed = folder.poll();
            if changed && done(folder) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(2), "{:?}", folder.files);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn folder_of(names: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for name in names {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        dir
    }

    fn name(path: Option<PathBuf>) -> Option<String> {
        path.map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
    }

    #[test]
    fn names_sort_as_people_read_them() {
        let mut names = ["img10", "IMG2", "img1", "img02b"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["img1", "IMG2", "img02b", "img10"]);
        let long = "1234567890".repeat(4);
        assert_eq!(natural_cmp(&format!("a{long}"), &format!("a{long}1")), Ordering::Less);
        assert_eq!(natural_cmp("a", "A"), "a".cmp("A"));
        assert_ne!(natural_cmp("img1", "img01"), Ordering::Equal);
    }

    #[test]
    fn moving_stops_at_the_ends_and_skips_other_files() {
        let dir = folder_of(&["1.jpg", "2.mp4", "3.txt", "10.png", "._1.jpg"]);
        let mut folder = Folder::open(&dir.path().join("2.mp4"), Arc::new(|| {}));
        assert_eq!(folder.position(), None);
        wait_for(&mut folder, |_| true);
        assert_eq!(folder.position(), Some((2, 3)));
        assert_eq!(folder.neighbours().map(name), [Some("10.png".into()), Some("1.jpg".into())]);
        assert_eq!(name(folder.go_next()), Some("10.png".into()));
        assert_eq!(folder.go_next(), None);
        assert_eq!(folder.position(), Some((3, 3)));
        assert_eq!(name(folder.go_previous()), Some("2.mp4".into()));
        assert_eq!(name(folder.go_previous()), Some("1.jpg".into()));
        assert_eq!(folder.go_previous(), None);
    }

    #[test]
    fn a_deleted_file_leaves_the_list_and_a_new_one_joins() {
        let dir = folder_of(&["1.jpg", "2.mp4", "10.png"]);
        let mut folder = Folder::open(&dir.path().join("2.mp4"), Arc::new(|| {}));
        wait_for(&mut folder, |_| true);
        std::fs::remove_file(dir.path().join("10.png")).unwrap();
        wait_for(&mut folder, |f| f.position() == Some((2, 2)));
        std::fs::write(dir.path().join("0.jpg"), "x").unwrap();
        wait_for(&mut folder, |f| f.position() == Some((3, 3)));
    }

    #[test]
    fn the_open_file_can_be_deleted() {
        let dir = folder_of(&["1.jpg", "2.jpg", "3.jpg"]);
        let open = dir.path().join("2.jpg");
        let mut folder = Folder::open(&open, Arc::new(|| {}));
        wait_for(&mut folder, |_| true);
        std::fs::remove_file(&open).unwrap();
        wait_for(&mut folder, |f| f.position().is_none());
        assert_eq!(folder.current(), open);
        assert_eq!(folder.neighbours().map(name), [Some("3.jpg".into()), Some("1.jpg".into())]);
        assert_eq!(name(folder.go_next()), Some("3.jpg".into()));
    }

    #[cfg(windows)]
    #[test]
    fn capitals_in_the_opened_name_do_not_matter() {
        let dir = folder_of(&["1.jpg", "2.jpg"]);
        let mut folder = Folder::open(&dir.path().join("1.JPG"), Arc::new(|| {}));
        wait_for(&mut folder, |_| true);
        assert_eq!(folder.position(), Some((1, 2)));
    }
}
