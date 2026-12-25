//! Decodes images on other threads: the one to show first, then the ones beside it, and keeps the latest.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use super::{Detail, Picture};
use crate::platform;
use crate::view::{close_to, fit_size};

/// Threads that decode.
const WORKERS: usize = 4;
/// How many of them may be busy with neighbours, so that a file asked for now always finds a free one.
const FOR_NEIGHBOURS: usize = 2;

/// Reads a file, made to fit a box or at full size. [`super::decode()`], except in tests.
pub type DecodeFn = Arc<dyn Fn(&Path, Option<(u32, u32)>) -> Result<Picture, String> + Send + Sync>;

/// A result for the file that is shown.
pub struct Loaded {
    pub path: PathBuf,
    pub detail: Detail,
    pub result: Result<Arc<Picture>, String>,
    /// Whether there is a file with something in it. When there is, another program may still make sense of it.
    pub readable: bool,
}

/// Whether a picture is what a window with this room for it needs.
fn suits(picture: &Picture, room: (u32, u32)) -> bool {
    picture.frames.first().is_some_and(|frame| close_to((frame.width, frame.height), fit_size(picture.size, room)))
}

/// What a file looked like from outside when it was read. When this changes, the file has to be read again.
#[derive(Clone, Copy, PartialEq)]
struct Stamp(u64, Option<SystemTime>);

impl Stamp {
    /// `None` when the file is not there.
    fn of(path: &Path) -> Option<Stamp> {
        let about = std::fs::metadata(path).ok()?;
        Some(Stamp(about.len(), about.modified().ok()))
    }
}

/// A picture that is kept.
struct Kept {
    path: PathBuf,
    stamp: Stamp,
    picture: Arc<Picture>,
}

/// Something to decode.
#[derive(Clone, PartialEq)]
struct Job {
    path: PathBuf,
    /// The window it is for.
    room: (u32, u32),
    /// `Full` for everything in the file, `Preview` to fit the window.
    detail: Detail,
    neighbour: bool,
}

#[derive(Default)]
struct State {
    /// Most urgent first.
    queue: VecDeque<Job>,
    /// What the workers have in hand.
    running: Vec<Job>,
    /// The file that is shown.
    shown: PathBuf,
    /// Everything in the shown file was handed out already, read when it looked like this.
    whole: Option<Stamp>,
    /// Pictures made for a window, the latest used last.
    kept: Vec<Kept>,
    /// Only the preview of the file that is shown is read for now.
    only_first: bool,
    stopping: bool,
}

struct Shared {
    state: Mutex<State>,
    work: Condvar,
    decode: DecodeFn,
    cache_bytes: usize,
    done: Sender<Loaded>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

/// See the module.
pub struct Loader {
    shared: Arc<Shared>,
    results: Receiver<Loaded>,
}

impl Loader {
    /// Keeps up to `cache_bytes` of pictures. `wake` is called, from another thread, when [`Loader::poll`] has something.
    pub fn new(decode: DecodeFn, cache_bytes: usize, wake: Arc<dyn Fn() + Send + Sync>) -> Loader {
        let (done, results) = channel();
        let state = Mutex::default();
        let shared = Arc::new(Shared { state, work: Condvar::new(), decode, cache_bytes, done, wake });
        for _ in 0..WORKERS {
            let shared = shared.clone();
            std::thread::spawn(move || work(&shared));
        }
        Loader { shared, results }
    }

    /// Makes `shown` the file that is shown, with the room there is for it: its preview is read first, then the full picture,
    /// then previews of the neighbours, for a window of size `window`. What was still waiting for other files is dropped.
    /// `None` when the file that is shown is not an image.
    ///
    /// The window thread calls this, so it touches no file. For the same file in a window of another size only the preview is
    /// read again, once the full picture was there.
    pub fn show(&mut self, shown: Option<(&Path, (u32, u32))>, neighbours: [Option<PathBuf>; 2], window: (u32, u32)) {
        let mut state = self.shared.state();
        let path = shown.map_or(Path::new(""), |(path, _)| path);
        if state.shown != path {
            state.shown = path.to_owned();
            state.whole = None;
        }
        state.queue.clear();
        let job = |path: &Path, room, neighbour| Job { path: path.to_owned(), room, detail: Detail::Preview, neighbour };
        let mut jobs: Vec<Job> = shown.map(|(path, room)| job(path, room, false)).into_iter().collect();
        jobs.extend(neighbours.iter().flatten().map(|path| job(path, window, true)));
        // (what a worker has in hand already is not started again)
        jobs.retain(|job| !state.running.iter().any(|running| Job { neighbour: job.neighbour, ..running.clone() } == *job));
        state.queue.extend(jobs);
        drop(state);
        self.shared.work.notify_all();
    }

    /// While `on`, only the preview of the file that is shown is read, and the rest waits. For the program's start, where full
    /// pictures and neighbours would take the processor from what the first picture still needs.
    pub fn only_first(&mut self, on: bool) {
        self.shared.state().only_first = on;
        self.shared.work.notify_all();
    }

    /// A picture that is ready for this room, to be shown at once.
    ///
    /// The window thread calls this, so it touches no file. [`Loader::show`] looks whether the file has changed since.
    pub fn cached(&mut self, path: &Path, room: (u32, u32)) -> Option<Arc<Picture>> {
        let mut state = self.shared.state();
        let at = state.kept.iter().position(|kept| kept.path == path && suits(&kept.picture, room))?;
        let kept = state.kept.remove(at);
        let picture = kept.picture.clone();
        state.kept.push(kept);
        Some(picture)
    }

    /// What was read since the last call, for the file that is shown now.
    pub fn poll(&mut self) -> Vec<Loaded> {
        let results: Vec<Loaded> = self.results.try_iter().collect();
        let state = self.shared.state();
        results.into_iter().filter(|loaded| loaded.path == state.shown).collect()
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// Takes the next thing to do, if there is one that may be done now.
    fn next(&mut self) -> Option<Job> {
        let busy = |kind: fn(&Job) -> bool| self.running.iter().filter(|job| kind(job)).count();
        // One full picture at a time, also when it is for a file that was left meanwhile: with the neighbours' limit this
        // leaves a thread for the preview of the file that is asked for next.
        let full_allowed = busy(|job| job.detail == Detail::Full) == 0;
        let current = |job: &Job| !job.neighbour && job.path == self.shown;
        let neighbour_allowed = busy(|job| job.neighbour) < FOR_NEIGHBOURS
            && !self.running.iter().any(current)
            && !self.queue.iter().any(|job| !job.neighbour);
        let at = self.queue.iter().position(|job| match (job.neighbour, job.detail) {
            _ if self.only_first && (job.neighbour || job.detail == Detail::Full) => false,
            (true, _) => neighbour_allowed,
            (false, Detail::Full) => full_allowed,
            (false, Detail::Preview) => true,
        })?;
        self.queue.remove(at)
    }

    /// Keeps a picture, and lets go of the ones that were not used for longest.
    fn keep(&mut self, kept: Kept, most: usize) {
        self.kept.retain(|old| old.path != kept.path);
        self.kept.push(kept);
        let mut bytes: usize = self.kept.iter().map(|kept| kept.picture.bytes()).sum();
        while bytes > most {
            let Some(oldest) = self.kept.iter().position(|kept| kept.path != self.shown) else { return };
            bytes -= self.kept.remove(oldest).picture.bytes();
        }
    }
}

/// A worker thread's life.
fn work(shared: &Shared) {
    let mut state = shared.state();
    while !state.stopping {
        let Some(job) = state.next() else {
            state = shared.work.wait(state).unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        state.running.push(job.clone());
        drop(state);
        run(shared, &job);
        state = shared.state();
        if let Some(at) = state.running.iter().position(|running| *running == job) {
            state.running.swap_remove(at);
        }
        // (others may have waited for this one to end)
        shared.work.notify_all();
    }
}

fn run(shared: &Shared, job: &Job) {
    // Reading a cloud file downloads it. That is for a file that is asked for, not for one that may never be looked at.
    if job.neighbour && !platform::is_local(&job.path) {
        return;
    }
    // (taken before reading, so a change while reading is noticed next time)
    let stamp = Stamp::of(&job.path);
    if job.detail == Detail::Full {
        let result = (shared.decode)(&job.path, None).map(Arc::new);
        let mut state = shared.state();
        if state.shown == job.path {
            state.whole = stamp;
            shared.hand_out(Loaded { path: job.path.clone(), detail: Detail::Full, result, readable: stamp.is_some() });
        }
        return;
    }

    let known = |kept: &&Kept| kept.path == job.path && suits(&kept.picture, job.room) && Some(kept.stamp) == stamp;
    let ready = shared.state().kept.iter().find(known).map(|kept| kept.picture.clone());
    let result = ready.map_or_else(|| (shared.decode)(&job.path, Some(job.room)).map(Arc::new), Ok);
    let mut state = shared.state();
    if let (Ok(picture), Some(stamp)) = (&result, stamp) {
        let kept = Kept { path: job.path.clone(), stamp, picture: picture.clone() };
        state.keep(kept, shared.cache_bytes);
    }
    if state.shown != job.path {
        return;
    }
    let detail = result.as_ref().map_or(Detail::Preview, |picture| picture.detail);
    if result.is_ok() && detail == Detail::Preview && (stamp.is_none() || state.whole != stamp) {
        let full = Job { detail: Detail::Full, neighbour: false, ..job.clone() };
        let same = |other: &Job| other.path == full.path && other.detail == Detail::Full;
        if !state.queue.iter().any(same) && !state.running.iter().any(same) {
            state.queue.push_front(full);
        }
    }
    // (asked again after a failure: it may have been deleted while it was read)
    let readable = result.is_ok() || Stamp::of(&job.path).is_some_and(|Stamp(length, _)| length > 0);
    shared.hand_out(Loaded { path: job.path.clone(), detail, result, readable });
}

impl Shared {
    fn hand_out(&self, loaded: Loaded) {
        // (it fails when the window is closing)
        if self.done.send(loaded).is_ok() {
            (self.wake)();
        }
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        // The threads are not waited for: a large picture may take a second, and closing the window must not.
        self.shared.state().stopping = true;
        self.shared.work.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::image::Frame;

    const FIT: (u32, u32) = (10, 10);

    /// A decoder that notes what it was asked for, and waits while it is held.
    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<(String, Detail)>>,
        held: Mutex<bool>,
        released: Condvar,
    }

    impl Fake {
        fn hold(&self, held: bool) {
            *self.held.lock().unwrap() = held;
            self.released.notify_all();
        }

        fn calls(&self) -> Vec<(String, Detail)> {
            self.calls.lock().unwrap().clone()
        }

        /// A loader using this, which keeps up to 3 previews, and a folder of files a to e.
        fn loader(self: &Arc<Fake>) -> (Loader, tempfile::TempDir) {
            let fake = self.clone();
            let decode: DecodeFn = Arc::new(move |path, fit| {
                let detail = if fit.is_some() { Detail::Preview } else { Detail::Full };
                fake.calls.lock().unwrap().push((name(path), detail));
                let held = fake.held.lock().unwrap();
                drop(fake.released.wait_while(held, |held| *held).unwrap());
                let rgba = vec![0; if fit.is_some() { 400 } else { 4000 }];
                let (width, height) = fit.unwrap_or((100, 100));
                Ok(Picture { size: (100, 100), detail, frames: vec![Frame { width, height, rgba, delay: Duration::ZERO }] })
            });
            let dir = tempfile::tempdir().unwrap();
            for name in ["a", "b", "c", "d", "e"] {
                std::fs::write(dir.path().join(name), name).unwrap();
            }
            (Loader::new(decode, 1200, Arc::new(|| {})), dir)
        }
    }

    fn name(path: &Path) -> String {
        path.file_name().unwrap().to_string_lossy().into_owned()
    }

    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(5), "no {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn at_the_start_only_the_first_preview_is_read() {
        let fake = Arc::new(Fake::default());
        let (mut loader, dir) = fake.loader();
        loader.only_first(true);
        loader.show(Some((&dir.path().join("b"), FIT)), [Some(dir.path().join("a")), Some(dir.path().join("c"))], FIT);
        wait_until("preview", || !loader.poll().is_empty());
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(fake.calls(), [("b".to_owned(), Detail::Preview)]);
        loader.only_first(false);
        wait_until("everything", || fake.calls().len() == 4);
    }

    /// Collects results until the full picture is there.
    fn until_full(loader: &mut Loader) -> Vec<(String, Detail)> {
        let mut all = Vec::new();
        wait_until("full picture", || {
            all.extend(loader.poll().into_iter().map(|loaded| (name(&loaded.path), loaded.detail)));
            all.last().is_some_and(|(_, detail)| *detail == Detail::Full)
        });
        all
    }

    fn quiet(loader: &Loader) {
        wait_until("end of the work", || {
            let state = loader.shared.state();
            state.queue.is_empty() && state.running.is_empty()
        });
    }

    #[test]
    fn the_preview_comes_first_and_neighbours_last() {
        let fake = Arc::new(Fake::default());
        let (mut loader, dir) = fake.loader();
        let file = |name: &str| dir.path().join(name);
        loader.show(Some((&file("b"), FIT)), [Some(file("c")), Some(file("a"))], FIT);
        assert_eq!(until_full(&mut loader), [("b".into(), Detail::Preview), ("b".into(), Detail::Full)]);
        quiet(&loader);
        let mut calls = fake.calls();
        calls[2..].sort_by(|x, y| x.0.cmp(&y.0));
        let wanted = [("b", Detail::Preview), ("b", Detail::Full), ("a", Detail::Preview), ("c", Detail::Preview)];
        assert_eq!(calls, wanted.map(|(name, detail)| (name.to_owned(), detail)));
        assert!(loader.poll().is_empty());
        assert!(loader.cached(&file("c"), FIT).is_some());
        assert!(loader.cached(&file("c"), (20, 20)).is_none());
    }

    #[test]
    fn files_that_were_passed_by_cost_nothing() {
        let fake = Arc::new(Fake::default());
        let (mut loader, dir) = fake.loader();
        let file = |name: &str| dir.path().join(name);
        fake.hold(true);
        loader.show(Some((&file("a"), FIT)), [Some(file("d")), None], FIT);
        wait_until("start", || !fake.calls().is_empty());
        for name in ["b", "c"] {
            loader.show(Some((&file(name), FIT)), [Some(file("e")), None], FIT);
        }
        fake.hold(false);
        let results = until_full(&mut loader);
        quiet(&loader);
        assert!(results.iter().all(|(name, _)| name == "c"), "{results:?}");
        let calls = fake.calls();
        assert!(!calls.contains(&("a".into(), Detail::Full)) && !calls.iter().any(|(name, _)| name == "d"), "{calls:?}");
    }

    #[test]
    fn a_new_file_never_waits_for_the_ones_before() {
        let fake = Arc::new(Fake::default());
        let (mut loader, dir) = fake.loader();
        let file = |name: &str| dir.path().join(name);
        loader.show(Some((&file("a"), FIT)), [None, None], FIT);
        until_full(&mut loader);
        fake.hold(true);
        // two neighbours are in hand and stuck
        loader.show(Some((&file("a"), FIT)), [Some(file("b")), Some(file("c"))], FIT);
        wait_until("neighbours", || fake.calls().len() == 4);
        loader.show(Some((&file("d"), FIT)), [None, None], FIT);
        wait_until("the new file", || fake.calls().contains(&("d".into(), Detail::Preview)));
        fake.hold(false);
    }

    #[test]
    fn the_cache_has_a_limit_and_keeps_the_shown_file() {
        let fake = Arc::new(Fake::default());
        let (mut loader, dir) = fake.loader();
        for name in ["a", "b", "c", "d", "e"] {
            let path = dir.path().join(name);
            loader.show(Some((&path, FIT)), [None, None], FIT);
            until_full(&mut loader);
            assert!(loader.cached(&path, FIT).is_some());
            let bytes: usize = loader.shared.state().kept.iter().map(|kept| kept.picture.bytes()).sum();
            assert!(bytes <= 1200, "{bytes}");
        }
        assert!(loader.cached(&dir.path().join("a"), FIT).is_none());
    }

    #[test]
    fn a_changed_file_is_read_again_and_an_unchanged_one_is_not() {
        let fake = Arc::new(Fake::default());
        let (mut loader, dir) = fake.loader();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        let previews = || fake.calls().iter().filter(|call| **call == ("a".into(), Detail::Preview)).count();
        for (written, wanted) in [(false, 1), (false, 1), (true, 2)] {
            if written {
                std::fs::write(&a, "longer than before").unwrap();
            }
            loader.show(Some((&a, FIT)), [None, None], FIT);
            until_full(&mut loader);
            assert_eq!(previews(), wanted);
            loader.show(Some((&b, FIT)), [None, None], FIT);
            until_full(&mut loader);
        }
    }

    #[test]
    fn another_window_size_reads_only_the_preview_again() {
        let fake = Arc::new(Fake::default());
        let (mut loader, dir) = fake.loader();
        let path = dir.path().join("a");
        loader.show(Some((&path, FIT)), [None, None], FIT);
        until_full(&mut loader);
        loader.show(Some((&path, (20, 20))), [None, None], (20, 20));
        let mut results = Vec::new();
        wait_until("preview", || {
            results.extend(loader.poll());
            !results.is_empty()
        });
        quiet(&loader);
        assert_eq!(fake.calls().iter().filter(|(_, detail)| *detail == Detail::Full).count(), 1);
    }
}
