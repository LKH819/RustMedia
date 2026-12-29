//! What is open, without the window: the folder, the pictures and the player, and what each action does to them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::actions::Action;
use crate::folder::Folder;
use crate::gpu::Filter;
use crate::image::{DecodeFn, Detail, Loaded, Loader, Picture};
use crate::media::{MediaKind, kind_by_name};
use crate::settings::Sound;
use crate::timings::mark;
use crate::video::{Command, Player, PlayerState};
use crate::view::View;

/// How much memory the pictures kept ready may take.
const CACHE_BYTES: usize = 512 << 20;
/// A file that takes longer than this to open gets its window without a picture.
pub const SHOW_ANYWAY: Duration = Duration::from_millis(500);
/// A new preview is made this long after the window's size last changed.
const REFIT_AFTER: Duration = Duration::from_millis(150);
/// The least time between seeks while the timeline is dragged.
const SEEK_EVERY: Duration = Duration::from_millis(80);
/// The speeds that Slower and Faster go through.
const SPEEDS: [f64; 9] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0];

/// Called from any thread when there is something for [`Session::update`].
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// How a session gets its player. Tests give one without sound.
pub type MakePlayer = Box<dyn Fn(Wake) -> Player>;

/// What the window shows.
pub enum Shown {
    Nothing,
    Image(Image),
    /// mpv's picture. `still`: an image that only mpv could read, so there is nothing to play.
    Video { still: bool },
    /// Why the file could not be opened.
    Error(String),
}

/// An image that is shown.
pub struct Image {
    path: PathBuf,
    pub view: View,
    size: (u32, u32),
    /// Made for the window.
    preview: Option<Arc<Picture>>,
    /// Everything in the file.
    full: Option<Arc<Picture>>,
    /// Which frame of an animation shows, and until when.
    frame: usize,
    next_frame: Option<Instant>,
}

/// What to draw of an image.
pub struct Layer {
    pub picture: Arc<Picture>,
    pub frame: usize,
    /// Where the picture's own corners are in the window, from its top left clockwise.
    pub corners: [[f32; 2]; 4],
    pub filter: Filter,
}

impl Image {
    fn new(path: PathBuf, picture: Arc<Picture>, window: (u32, u32), now: Instant) -> Image {
        let view = View::new(picture.size, window);
        let mut image = Image { path, view, size: picture.size, preview: None, full: None, frame: 0, next_frame: None };
        image.take(picture, window, now);
        image
    }

    /// Takes a picture of the same file.
    fn take(&mut self, picture: Arc<Picture>, window: (u32, u32), now: Instant) {
        if picture.size != self.size {
            // (the file was changed)
            *self = Image::new(self.path.clone(), picture, window, now);
            return;
        }
        if picture.detail == Detail::Preview {
            self.preview = Some(picture);
            return;
        }
        (self.frame, self.next_frame) = (0, picture.frames.get(1).map(|_| now + picture.frames[0].delay));
        self.full = Some(picture);
    }

    /// The image's own size.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// The best picture there is for the way it is seen now.
    pub fn layer(&self) -> Option<Layer> {
        let pixels = |picture: &Picture| (picture.frames[0].width, picture.frames[0].height);
        let animated = self.next_frame.is_some();
        let picture = match (&self.preview, &self.full) {
            // One pixel of it is one pixel of the screen: nothing is sharper.
            (Some(preview), _) if !animated && self.view.suits(pixels(preview)) => preview,
            (_, Some(full)) => full,
            (preview, None) => preview.as_ref()?,
        };
        // Above twice its size, a person looks at pixels, not at the picture.
        let filter = if self.view.scale() > 2.0 { Filter::Nearest } else { Filter::Linear };
        let frame = if picture.frames.len() > 1 { self.frame } else { 0 };
        Some(Layer { corners: self.view.corners(pixels(picture)), picture: picture.clone(), frame, filter })
    }

    /// Goes to the animation's next frame when it is time.
    fn tick(&mut self, now: Instant) -> bool {
        let (Some(at), Some(full)) = (self.next_frame, &self.full) else { return false };
        if now < at {
            return false;
        }
        self.frame = (self.frame + 1) % full.frames.len();
        // (after a pause, such as a minimised window, it goes on from here rather than catching up)
        self.next_frame = Some((at + full.frames[self.frame].delay).max(now));
        true
    }
}

/// A file that was asked for and is not shown yet.
struct Opening {
    path: PathBuf,
    since: Instant,
    /// mpv opens it. Otherwise the image decoders do.
    by_player: bool,
    /// What the image decoders said, when mpv is only the last try.
    first_error: Option<String>,
}

/// See the module.
pub struct Session {
    wake: Wake,
    make_player: MakePlayer,
    /// Made when the first video is opened, never for an image.
    player: Option<Player>,
    loader: Loader,
    folder: Option<Folder>,
    opening: Option<Opening>,
    shown: Shown,
    /// The window's size, or before there is one, the most it can have.
    window: (u32, u32),
    /// When to ask for a preview of the window's new size.
    refit_at: Option<Instant>,
    /// mpv got the file because nothing else could read it. It may be an image or a video.
    last_try: bool,
    /// Where the video is in the window. Made when it is first zoomed or turned.
    video_view: Option<View>,
    last_seek: Option<Instant>,
    // These belong to the person, not to a file or to mpv, so they are kept here.
    volume: f64,
    muted: bool,
    /// The person changed one of these two.
    sound_changed: bool,
    speed: f64,
    repeat: bool,
}

impl Session {
    pub fn new(window: (u32, u32), decode: DecodeFn, make_player: MakePlayer, wake: Wake) -> Session {
        Session {
            loader: Loader::new(decode, CACHE_BYTES, wake.clone()),
            wake,
            make_player,
            player: None,
            folder: None,
            opening: None,
            shown: Shown::Nothing,
            window,
            refit_at: None,
            last_try: false,
            video_view: None,
            last_seek: None,
            volume: 100.0,
            muted: false,
            sound_changed: false,
            speed: 1.0,
            repeat: false,
        }
    }

    /// Opens a file, and lists the folder it is in.
    pub fn open(&mut self, path: &Path, now: Instant) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        match &mut self.folder {
            Some(folder) if folder.holds(&path) => folder.go_to(&path),
            _ => self.folder = Some(Folder::open(&path, self.wake.clone())),
        }
        self.start(path, now);
    }

    /// Opens the folder's current file.
    fn start(&mut self, path: PathBuf, now: Instant) {
        mark("requested");
        let by_player = kind_by_name(&path) == Some(MediaKind::Video);
        self.refit_at = None;
        self.video_view = None;
        self.opening = Some(Opening { path: path.clone(), since: now, by_player, first_error: None });
        if by_player {
            self.play(path);
        } else {
            if let Some(player) = &self.player {
                player.send(Command::Stop);
            }
            if let Some(picture) = self.loader.cached(&path, self.window) {
                self.show_picture(path, picture, now);
            }
        }
        self.request();
    }

    fn play(&mut self, path: PathBuf) {
        let player = self.player.get_or_insert_with(|| {
            let player = (self.make_player)(self.wake.clone());
            player.send(Command::SetVolume(self.volume));
            player.send(Command::SetMute(self.muted));
            player.send(Command::SetSpeed(self.speed));
            player.send(Command::SetRepeat(self.repeat));
            player
        });
        player.send(Command::Open(path));
    }

    /// Asks for what is needed now: the open image for the room it has, then the images beside it.
    fn request(&mut self) {
        let Some(folder) = &self.folder else { return };
        let neighbours = folder.neighbours().map(|path| path.filter(|path| kind_by_name(path) == Some(MediaKind::Image)));
        let path = folder.current();
        let room = match &self.shown {
            Shown::Image(image) if image.path == path => image.view.room(),
            _ => self.window,
        };
        self.loader.show((!self.needs_player()).then_some((path, room)), neighbours, self.window);
    }

    /// Takes in what other threads have done. True when the window has to be drawn again.
    pub fn update(&mut self, now: Instant) -> bool {
        let mut changed = false;
        if self.folder.as_mut().is_some_and(Folder::poll) {
            self.request();
            changed = true;
        }
        for loaded in self.loader.poll() {
            changed |= self.take(loaded, now);
        }
        changed | self.follow_player(now)
    }

    fn take(&mut self, loaded: Loaded, now: Instant) -> bool {
        let shown = matches!(&self.shown, Shown::Image(image) if image.path == loaded.path);
        match loaded.result {
            Ok(picture) => {
                self.show_picture(loaded.path, picture, now);
                true
            }
            // (it is on the screen already. It may have been deleted since, and is still worth looking at)
            Err(_) if shown => false,
            Err(reason) => {
                let Some(opening) = self.opening.as_mut().filter(|opening| opening.path == loaded.path && !opening.by_player) else {
                    return false;
                };
                if loaded.readable {
                    // No image decoder knows it. mpv has many of its own.
                    (opening.by_player, opening.first_error) = (true, Some(reason));
                    self.play(loaded.path);
                    return false;
                }
                self.fail(reason);
                true
            }
        }
    }

    fn show_picture(&mut self, path: PathBuf, picture: Arc<Picture>, now: Instant) {
        match &mut self.shown {
            Shown::Image(image) if image.path == path => image.take(picture, self.window, now),
            shown => *shown = Shown::Image(Image::new(path, picture, self.window, now)),
        }
        self.opening = None;
    }

    /// What is shown, or about to be, cannot be drawn: says so instead of it.
    pub fn fail(&mut self, reason: String) {
        if let Some(player) = &self.player {
            player.send(Command::Stop);
        }
        self.opening = None;
        self.shown = Shown::Error(reason);
    }

    /// Looks at how far mpv is with the file it was given.
    fn follow_player(&mut self, now: Instant) -> bool {
        let Some(player) = &self.player else { return false };
        let state = player.state();
        let Some(opening) = self.opening.as_ref().filter(|opening| opening.by_player) else {
            let Shown::Video { still } = &mut self.shown else { return false };
            // (mpv says what kind of file it is a moment after its first frame)
            let changed = std::mem::replace(still, self.last_try && state.still) != *still;
            if let Some(reason) = state.error {
                self.fail(reason);
                return true;
            }
            return changed;
        };
        // (mpv may still be at the file before this one. Without any file, the error is about mpv itself)
        let same = state.path.as_ref() == Some(&opening.path) && player.is_current(&state);
        if let Some(reason) = state.error.filter(|_| same || state.path.is_none()) {
            let reason = opening.first_error.clone().unwrap_or(reason);
            self.fail(reason);
            return true;
        }
        // (mpv takes nearly anything for a picture, and then ends without one)
        if let Some(reason) = opening.first_error.clone().filter(|_| same && state.ended && state.size.is_none()) {
            self.fail(reason);
            return true;
        }
        // (a file with sound only never has a size)
        if same && (state.size.is_some() || (state.playing && now >= opening.since + SHOW_ANYWAY)) {
            self.last_try = opening.first_error.is_some();
            self.shown = Shown::Video { still: self.last_try && state.still };
            self.opening = None;
            return true;
        }
        false
    }

    /// mpv has a frame of the file that is opening. From now on the window shows mpv's picture: mpv says no more about the
    /// file until the frame was taken.
    pub fn frame_arrived(&mut self) {
        if let Some(opening) = self.opening.as_ref().filter(|opening| opening.by_player)
            && let Some(player) = &self.player
            && let state = player.state()
            && state.path.as_ref() == Some(&opening.path)
            && player.is_current(&state)
        {
            self.last_try = opening.first_error.is_some();
            self.shown = Shown::Video { still: self.last_try && state.still };
        }
    }

    /// Does an action. Returns false for the ones that are the window's to do.
    pub fn act(&mut self, action: Action, now: Instant) -> bool {
        match action {
            Action::Next | Action::Previous => {
                let folder = self.folder.as_mut();
                let path = folder.and_then(|folder| if action == Action::Next { folder.go_next() } else { folder.go_previous() });
                if let Some(path) = path {
                    self.start(path, now);
                }
            }
            Action::Zoom { .. } | Action::Fit | Action::ActualSize | Action::ToggleFit { .. } | Action::Rotate(_) => self.change_view(action, now),
            Action::ToggleFullscreen | Action::Back | Action::Minimize | Action::ToggleMaximize | Action::Close => return false,
            Action::ToggleSettings | Action::ShowCategory(_) | Action::CatchKey(_) | Action::ChangeSettings(_) => return false,
            Action::ChooseDefaultApps | Action::CheckForUpdates | Action::Jump(_) => return false,
            // (each is named, so that a new one cannot end up here unnoticed)
            Action::TogglePlay | Action::SeekBy(_) | Action::SeekTo { .. } | Action::VolumeBy(_) => self.control_player(action, now),
            Action::ToggleMute | Action::Slower | Action::Faster | Action::NextAudio | Action::NextSubtitle => self.control_player(action, now),
            Action::SelectAudio(_) | Action::SelectSubtitle(_) => self.control_player(action, now),
        }
        true
    }

    fn change_view(&mut self, action: Action, now: Instant) {
        let middle = (self.window.0 as f32 / 2.0, self.window.1 as f32 / 2.0);
        let Some(view) = self.view() else { return };
        match action {
            Action::Zoom { steps, at } => view.zoom(steps, at.unwrap_or(middle)),
            Action::Fit => view.fit(),
            Action::ActualSize => view.actual_size(),
            Action::ToggleFit { at } => view.toggle_fit(at),
            Action::Rotate(turns) => {
                view.rotate(turns);
                let turns = view.turns();
                if let Shown::Image(_) = self.shown {
                    // (turned, it has another room)
                    self.refit_at = Some(now);
                } else if let Some(player) = &self.player {
                    player.send(Command::SetTurns(turns));
                }
            }
            _ => {}
        }
        self.place_video();
    }

    /// Where the open picture or video is in the window. `None` while there is none, or its size is not known.
    fn view(&mut self) -> Option<&mut View> {
        match &mut self.shown {
            Shown::Image(image) => Some(&mut image.view),
            // (while the next file opens, mpv is no longer at this one)
            Shown::Video { .. } if self.opening.is_none() => {
                if self.video_view.is_none() {
                    let size = self.player.as_ref()?.state().size?;
                    self.video_view = Some(View::filling(size, self.window));
                }
                self.video_view.as_mut()
            }
            _ => None,
        }
    }

    /// Tells mpv where the video is, if it was ever moved.
    fn place_video(&self) {
        if let (Some(view), Some(player), Shown::Video { .. }) = (&self.video_view, &self.player, &self.shown) {
            let (zoom, x, y) = view.for_mpv();
            player.send(Command::SetZoom(zoom, x, y));
        }
    }

    /// Whether the open picture or video is larger than the window shows, so it can be moved.
    pub fn zoomed(&self) -> bool {
        match &self.shown {
            Shown::Image(image) => !image.view.is_fit(),
            Shown::Video { .. } => self.video_view.as_ref().is_some_and(|view| !view.is_fit()),
            _ => false,
        }
    }

    /// mpv opened the video again, which shows the whole of it.
    pub fn video_reopened(&mut self) {
        self.video_view = None;
    }

    fn control_player(&mut self, action: Action, now: Instant) {
        let Some(player) = self.player.as_ref().filter(|_| matches!(self.shown, Shown::Video { still: false })) else { return };
        let command = match action {
            Action::TogglePlay => Command::TogglePlay,
            Action::SeekBy(seconds) => Command::SeekBy(seconds),
            Action::SeekTo { seconds, exact } => {
                if !exact && self.last_seek.is_some_and(|last| now < last + SEEK_EVERY) {
                    return;
                }
                self.last_seek = Some(now);
                Command::SeekTo { seconds, exact }
            }
            Action::VolumeBy(by) => {
                self.volume = (self.volume + by).clamp(0.0, 100.0);
                self.sound_changed = true;
                Command::SetVolume(self.volume)
            }
            Action::ToggleMute => {
                self.muted = !self.muted;
                self.sound_changed = true;
                Command::SetMute(self.muted)
            }
            Action::Faster | Action::Slower => {
                let speed = if action == Action::Faster {
                    SPEEDS.into_iter().find(|speed| *speed > self.speed)
                } else {
                    SPEEDS.into_iter().rev().find(|speed| *speed < self.speed)
                };
                self.speed = speed.unwrap_or(self.speed);
                Command::SetSpeed(self.speed)
            }
            Action::NextAudio => {
                let tracks = player.state().audio;
                let now = tracks.iter().position(|track| track.selected).map_or(0, |at| at + 1);
                let Some(next) = tracks.get(now).or(tracks.first()) else { return };
                Command::SelectAudio(next.id)
            }
            Action::NextSubtitle => {
                // (after the last one comes none, and after none the first)
                let tracks = player.state().subtitles;
                let now = tracks.iter().position(|track| track.selected).map_or(0, |at| at + 1);
                Command::SelectSubtitle(tracks.get(now).map(|track| track.id))
            }
            Action::SelectAudio(id) => Command::SelectAudio(id),
            Action::SelectSubtitle(id) => Command::SelectSubtitle(id),
            _ => return,
        };
        player.send(command);
    }

    /// Starts without sound.
    pub fn mute(&mut self) {
        self.muted = true;
    }

    /// Starts as loud as this. For before the first file.
    pub fn set_sound(&mut self, sound: Sound) {
        (self.volume, self.muted) = (f64::from(sound.volume), sound.muted);
    }

    /// Whether videos start again when they end, the open one too.
    pub fn set_repeat(&mut self, repeat: bool) {
        if repeat != self.repeat {
            self.repeat = repeat;
            if let Some(player) = &self.player {
                player.send(Command::SetRepeat(repeat));
            }
        }
    }

    /// How loud videos are, if the person changed that.
    pub fn changed_sound(&self) -> Option<Sound> {
        // (from 0 to 100, see above)
        self.sound_changed.then(|| Sound { volume: self.volume.round() as u8, muted: self.muted })
    }

    /// Follows the window's size. A minimised window has none, and changes nothing.
    pub fn resize(&mut self, window: (u32, u32), now: Instant) {
        if window.0 == 0 || window.1 == 0 || window == self.window {
            return;
        }
        self.window = window;
        if let Shown::Image(image) = &mut self.shown {
            image.view.set_window(window);
        }
        if let Some(view) = &mut self.video_view {
            view.set_window(window);
            self.place_video();
        }
        self.refit_at = Some(now + REFIT_AFTER);
    }

    /// Does what is due. True when the window has to be drawn again.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self.refit_at.is_some_and(|at| now >= at) {
            self.refit_at = None;
            self.request();
        }
        if let Shown::Image(image) = &mut self.shown { image.tick(now) } else { false }
    }

    /// When [`Session::tick`] has something to do.
    pub fn next_tick(&self) -> Option<Instant> {
        let next_frame = if let Shown::Image(image) = &self.shown { image.next_frame } else { None };
        [self.refit_at, next_frame].into_iter().flatten().min()
    }

    /// What the window shows.
    pub fn shown(&self) -> &Shown {
        &self.shown
    }

    /// Moves the picture or video that is shown by a distance on the screen.
    pub fn pan(&mut self, dx: f32, dy: f32) {
        if let Some(view) = self.view() {
            view.pan(dx, dy);
            self.place_video();
        }
    }

    /// Since when a file is being opened, if one is.
    pub fn opening_since(&self) -> Option<Instant> {
        self.opening.as_ref().map(|opening| opening.since)
    }

    /// The name of the file that was asked for last.
    pub fn name(&self) -> String {
        let name = self.folder.as_ref().and_then(|folder| folder.current().file_name());
        name.map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    }

    /// Its number in the folder, from 1, and how many there are.
    pub fn position(&self) -> Option<(usize, usize)> {
        self.folder.as_ref()?.position()
    }

    /// Which keys count now.
    pub fn kind(&self) -> MediaKind {
        if matches!(self.shown, Shown::Video { still: false }) { MediaKind::Video } else { MediaKind::Image }
    }

    /// The pictures beside the one that is shown, as far as they are ready.
    pub fn neighbours(&mut self) -> Vec<Arc<Picture>> {
        let paths = self.folder.as_ref().map_or([None, None], Folder::neighbours);
        paths.into_iter().flatten().filter_map(|path| self.loader.cached(&path, self.window)).collect()
    }

    /// What plays, with the person's own settings. `None` when no video is shown.
    pub fn player_state(&self) -> Option<PlayerState> {
        let player = self.player.as_ref().filter(|_| self.kind() == MediaKind::Video)?;
        // (mpv says the same a moment later. This way a control never jumps back while it is dragged)
        Some(PlayerState { volume: self.volume, muted: self.muted, speed: self.speed, ..player.state() })
    }

    /// Whether only what is shown first is read, and everything that is read ahead waits.
    pub fn only_first(&mut self, on: bool) {
        self.loader.only_first(on);
    }

    /// Whether mpv is needed for what is shown or opening.
    pub fn needs_player(&self) -> bool {
        self.opening.as_ref().map_or(matches!(self.shown, Shown::Video { .. }), |opening| opening.by_player)
    }

    /// Whether the screen has to stay on, because someone is watching without touching anything.
    pub fn keeps_awake(&self) -> bool {
        matches!(self.shown, Shown::Video { still: false }) && self.player_state().is_some_and(|state| state.playing)
    }

    /// The player, to draw its frames.
    pub fn player(&mut self) -> Option<&mut Player> {
        self.player.as_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session on a folder with copies of test files, as (file, its new name).
    fn session(files: &[(&str, &str)]) -> (Session, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        for (file, name) in files {
            let media = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media");
            std::fs::copy(media.join(file), dir.path().join(name)).unwrap();
        }
        let player: MakePlayer = Box::new(|wake| Player::load_for_tests(true, wake));
        (Session::new((800, 600), Arc::new(crate::image::decode), player, Arc::new(|| {})), dir)
    }

    #[track_caller]
    fn wait_for(session: &mut Session, what: &str, done: impl Fn(&Session) -> bool) {
        let start = Instant::now();
        loop {
            session.update(Instant::now());
            session.tick(Instant::now());
            if done(session) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "no {what}: {:?}", session.player.as_ref().map(Player::state));
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn act(session: &mut Session, action: Action) {
        assert!(session.act(action, Instant::now()));
    }

    fn image_named(name: &str) -> impl Fn(&Session) -> bool + '_ {
        move |session| matches!(&session.shown, Shown::Image(image) if image.path.ends_with(name)) && session.position().is_some()
    }

    fn state(session: &Session) -> PlayerState {
        session.player.as_ref().unwrap().state()
    }

    fn playing(session: &Session) -> bool {
        matches!(session.shown, Shown::Video { still: false }) && session.opening.is_none() && state(session).playing
    }

    #[test]
    fn missing_file_keeps_browsing() {
        let (mut session, dir) = session(&[("photo.jpg", "1.jpg"), ("photo.jpg", "2.jpg"), ("photo.jpg", "3.jpg")]);
        session.open(&dir.path().join("1.jpg"), Instant::now());
        wait_for(&mut session, "first image", image_named("1.jpg"));
        // (Windows deletes no file that is being read, and the neighbour may be read just now)
        wait_for(&mut session, "deletion", |_| std::fs::remove_file(dir.path().join("2.jpg")).is_ok());
        act(&mut session, Action::Next);
        // (it may have been decoded before it was deleted. Then it is shown, which is no worse)
        wait_for(&mut session, "second file", |s| s.opening.is_none());
        assert_eq!(session.name(), "2.jpg");
        wait_for(&mut session, "new list", |s| s.folder.as_ref().unwrap().position().is_none());
        act(&mut session, Action::Next);
        wait_for(&mut session, "third image", image_named("3.jpg"));
        act(&mut session, Action::Previous);
        wait_for(&mut session, "first image again", image_named("1.jpg"));
        assert!(session.player.is_none(), "an image loaded mpv");
    }

    #[test]
    fn a_file_that_is_gone_shows_why() {
        let (mut session, dir) = session(&[("photo.jpg", "1.jpg")]);
        session.open(&dir.path().join("0.jpg"), Instant::now());
        wait_for(&mut session, "error", |s| matches!(s.shown, Shown::Error(_)));
        assert_eq!(session.name(), "0.jpg");
        assert!(session.player.is_none(), "mpv was asked for a file that is not there");
        wait_for(&mut session, "list", |s| s.folder.as_ref().unwrap().neighbours()[0].is_some());
        act(&mut session, Action::Next);
        wait_for(&mut session, "next image", image_named("1.jpg"));
    }

    #[test]
    fn a_file_nothing_can_read_shows_the_image_decoders_reason() {
        let (mut session, dir) = session(&[("photo.jpg", "2.jpg")]);
        std::fs::write(dir.path().join("1.jpg"), "this is text").unwrap();
        session.open(&dir.path().join("1.jpg"), Instant::now());
        wait_for(&mut session, "error", |s| matches!(s.shown, Shown::Error(_)));
        let Shown::Error(reason) = &session.shown else { unreachable!() };
        assert!(reason.contains("not an image"), "{reason}");
        act(&mut session, Action::Next);
        wait_for(&mut session, "next image", image_named("2.jpg"));
    }

    #[test]
    fn an_image_only_mpv_can_read_is_shown_without_controls() {
        let (mut session, dir) = session(&[]);
        // (a Mac reads the first kind by itself, so there it is a Sun raster file)
        let (name, head) = if cfg!(target_os = "macos") {
            ("strange.ras", [0x59A6_6A95u32, 64, 48, 24, 64 * 48 * 3, 1, 0, 0].map(u32::to_be_bytes).concat())
        } else {
            ("strange.ppm", b"P6 64 48 255\n".to_vec())
        };
        std::fs::write(dir.path().join(name), [head, vec![200; 64 * 48 * 3]].concat()).unwrap();
        session.open(&dir.path().join(name), Instant::now());
        wait_for(&mut session, "mpv's picture", |s| matches!(s.shown, Shown::Video { still: true }) && s.opening.is_none());
        assert_eq!(session.kind(), MediaKind::Image);
        assert!(session.player_state().is_none());
    }

    #[test]
    fn neighbours_are_ready_and_an_animation_moves() {
        let (mut session, dir) = session(&[("photo.png", "1.png"), ("anim.gif", "2.gif")]);
        session.open(&dir.path().join("1.png"), Instant::now());
        wait_for(&mut session, "first image", image_named("1.png"));
        let neighbour = dir.path().join("2.gif");
        let start = Instant::now();
        while session.loader.cached(&neighbour, (800, 600)).is_none() {
            assert!(start.elapsed() < Duration::from_secs(5));
            session.update(Instant::now());
        }
        act(&mut session, Action::Next);
        assert!(image_named("2.gif")(&session), "the neighbour was not shown at once");
        wait_for(&mut session, "second frame", |s| matches!(&s.shown, Shown::Image(image) if image.frame == 1));
        wait_for(&mut session, "first frame again", |s| matches!(&s.shown, Shown::Image(image) if image.frame == 0));
    }

    #[test]
    fn a_smaller_window_gets_its_own_preview() {
        let (mut session, dir) = session(&[("photo.png", "1.png")]);
        session.open(&dir.path().join("1.png"), Instant::now());
        wait_for(&mut session, "image", image_named("1.png"));
        let width = |session: &Session| {
            let Shown::Image(image) = &session.shown else { return 0 };
            image.layer().map_or(0, |layer| layer.picture.frames[0].width)
        };
        assert_eq!(width(&session), 64);
        session.resize((32, 32), Instant::now());
        wait_for(&mut session, "preview", |s| width(s) == 32);
        act(&mut session, Action::ActualSize);
        assert_eq!(width(&session), 64);
        act(&mut session, Action::Zoom { steps: 5.0, at: None });
        let Shown::Image(image) = &session.shown else { unreachable!() };
        assert_eq!(image.layer().unwrap().filter, Filter::Nearest);
    }

    #[test]
    fn speed_and_volume_have_steps_and_ends() {
        let (mut session, dir) = session(&[("clip.mp4", "1.mp4")]);
        session.set_sound(Sound { volume: 40, muted: false });
        session.open(&dir.path().join("1.mp4"), Instant::now());
        wait_for(&mut session, "video", playing);
        wait_for(&mut session, "the last volume", |s| state(s).volume == 40.0);
        // (only what the person changes is kept for the next start)
        assert_eq!(session.changed_sound(), None);
        let mut speeds = |action: Action, times: usize| -> Vec<f64> {
            (0..times)
                .map(|_| {
                    act(&mut session, action);
                    session.player_state().unwrap().speed
                })
                .collect()
        };
        assert_eq!(speeds(Action::Faster, 6), [1.25, 1.5, 2.0, 3.0, 4.0, 4.0]);
        assert_eq!(speeds(Action::Slower, 9), [3.0, 2.0, 1.5, 1.25, 1.0, 0.75, 0.5, 0.25, 0.25]);
        for (by, to) in [(58.0, 98.0), (5.0, 100.0), (-97.0, 3.0), (-5.0, 0.0), (55.0, 55.0)] {
            act(&mut session, Action::VolumeBy(by));
            assert_eq!(session.player_state().unwrap().volume, to);
        }
        act(&mut session, Action::ToggleMute);
        wait_for(&mut session, "mpv's settings", |s| {
            let state = state(s);
            (state.speed, state.volume, state.muted) == (0.25, 55.0, true)
        });
        assert_eq!(session.changed_sound(), Some(Sound { volume: 55, muted: true }));
        act(&mut session, Action::VolumeBy(-21.6));
        assert_eq!(session.changed_sound(), Some(Sound { volume: 33, muted: true }));
    }

    #[test]
    fn a_video_starts_again_only_while_that_is_set() {
        let (mut session, dir) = session(&[("clip.mp4", "1.mp4")]);
        let near_the_end = |session: &mut Session| {
            let seconds = state(session).duration - 0.3;
            act(session, Action::SeekTo { seconds, exact: true });
            wait_for(session, "near the end", |s| state(s).position > seconds - 0.1);
        };
        let starts_again = |session: &mut Session| wait_for(session, "the start again", |s| playing(s) && state(s).position < 0.8);
        session.set_repeat(true);
        session.open(&dir.path().join("1.mp4"), Instant::now());
        wait_for(&mut session, "video", playing);
        for _ in 0..2 {
            near_the_end(&mut session);
            starts_again(&mut session);
        }
        // It can be changed while the video plays.
        session.set_repeat(false);
        near_the_end(&mut session);
        wait_for(&mut session, "the end", |s| state(s).ended);
        act(&mut session, Action::TogglePlay);
        starts_again(&mut session);
        session.set_repeat(true);
        near_the_end(&mut session);
        starts_again(&mut session);
    }

    #[test]
    fn tracks_take_turns() {
        let (mut session, dir) = session(&[("tracks.mkv", "1.mkv")]);
        session.open(&dir.path().join("1.mkv"), Instant::now());
        let audio = |session: &Session| state(session).audio.into_iter().find(|track| track.selected).map(|track| track.title);
        let subtitle = |session: &Session| state(session).subtitles.iter().any(|track| track.selected);
        wait_for(&mut session, "tracks", |s| playing(s) && audio(s).is_some());
        act(&mut session, Action::TogglePlay);
        for title in ["Commentary", "English"] {
            act(&mut session, Action::NextAudio);
            wait_for(&mut session, title, |s| audio(s).as_deref() == Some(title));
        }
        let before = subtitle(&session);
        for wanted in [!before, before] {
            act(&mut session, Action::NextSubtitle);
            wait_for(&mut session, "subtitle change", |s| subtitle(s) == wanted);
        }
    }

    #[test]
    fn a_video_stops_when_an_image_follows() {
        let (mut session, dir) = session(&[("clip.mp4", "1.mp4"), ("photo.jpg", "2.jpg"), ("silent.webm", "3.webm")]);
        session.open(&dir.path().join("1.mp4"), Instant::now());
        wait_for(&mut session, "video", |s| playing(s) && s.position().is_some());
        assert!(session.keeps_awake());
        act(&mut session, Action::TogglePlay);
        wait_for(&mut session, "pause", |s| !s.keeps_awake());
        act(&mut session, Action::TogglePlay);
        wait_for(&mut session, "playing again", Session::keeps_awake);
        act(&mut session, Action::Next);
        wait_for(&mut session, "image", image_named("2.jpg"));
        assert!(!session.keeps_awake());
        wait_for(&mut session, "silence", |s| state(s).path.is_none() && !state(s).playing);
        act(&mut session, Action::Next);
        wait_for(&mut session, "other video", playing);
        act(&mut session, Action::Previous);
        wait_for(&mut session, "image again", image_named("2.jpg"));
    }

    #[test]
    fn dragging_the_timeline_does_not_flood_mpv() {
        let (mut session, dir) = session(&[("clip.mp4", "1.mp4")]);
        session.open(&dir.path().join("1.mp4"), Instant::now());
        wait_for(&mut session, "video", playing);
        let start = Instant::now();
        let seek = |session: &mut Session, after: u64, exact| {
            session.act(Action::SeekTo { seconds: 1.0, exact }, start + Duration::from_millis(after));
            session.last_seek.unwrap() - start
        };
        assert_eq!(seek(&mut session, 0, false), Duration::ZERO);
        assert_eq!(seek(&mut session, 79, false), Duration::ZERO);
        assert_eq!(seek(&mut session, 80, false), Duration::from_millis(80));
        assert_eq!(seek(&mut session, 90, true), Duration::from_millis(90), "the last one always counts");
    }

    #[test]
    fn a_video_with_an_unknown_name_can_be_played() {
        let (mut session, dir) = session(&[("clip.mp4", "film.xyz")]);
        session.open(&dir.path().join("film.xyz"), Instant::now());
        wait_for(&mut session, "video with controls", playing);
        act(&mut session, Action::TogglePlay);
        wait_for(&mut session, "pause", |s| !state(s).playing);
        assert_eq!(session.kind(), MediaKind::Video);
    }

    #[test]
    fn a_video_that_was_repaired_opens_without_the_old_error() {
        let (mut session, dir) = session(&[("clip.mp4", "1.mp4")]);
        let path = dir.path().join("2.mp4");
        for _ in 0..3 {
            std::fs::write(&path, "half a copy").unwrap();
            session.open(&path, Instant::now());
            wait_for(&mut session, "error", |s| matches!(s.shown, Shown::Error(_)));
            wait_for(&mut session, "copy", |_| std::fs::copy(dir.path().join("1.mp4"), &path).is_ok());
            session.open(&path, Instant::now());
            // (at once: mpv's thread may not have looked at the new file yet)
            session.update(Instant::now());
            wait_for(&mut session, "opening", |s| s.opening.is_none());
            assert!(!matches!(session.shown, Shown::Error(_)), "the old error is back");
            session.open(&dir.path().join("1.mp4"), Instant::now());
            wait_for(&mut session, "other video", playing);
        }
    }

    #[test]
    fn a_file_that_cannot_be_drawn_says_so_and_the_next_one_opens() {
        let (mut session, dir) = session(&[("photo.jpg", "1.jpg"), ("clip.mp4", "2.mp4"), ("photo.jpg", "3.jpg")]);
        session.open(&dir.path().join("1.jpg"), Instant::now());
        wait_for(&mut session, "image", image_named("1.jpg"));
        session.fail("too large for the graphics card".into());
        assert!(matches!(&session.shown, Shown::Error(reason) if reason.contains("too large")));
        act(&mut session, Action::Next);
        wait_for(&mut session, "video", playing);
        session.fail("mpv cannot draw".into());
        wait_for(&mut session, "silence", |s| !state(s).playing && state(s).path.is_none());
        assert!(matches!(session.shown, Shown::Error(_)) && !session.needs_player());
        act(&mut session, Action::Next);
        wait_for(&mut session, "other image", image_named("3.jpg"));
    }

    #[test]
    fn a_video_turns_like_an_image_and_the_next_file_starts_upright() {
        let (mut session, dir) = session(&[("clip.mp4", "1.mp4"), ("clip.mp4", "2.mp4")]);
        session.open(&dir.path().join("1.mp4"), Instant::now());
        wait_for(&mut session, "video", |s| playing(s) && state(s).size == Some((320, 180)));
        act(&mut session, Action::Rotate(1));
        wait_for(&mut session, "a turned video", |s| state(s).size == Some((180, 320)));
        // At its end, too.
        wait_for(&mut session, "the end", |s| state(s).ended);
        act(&mut session, Action::Rotate(-1));
        wait_for(&mut session, "an upright video", |s| state(s).size == Some((320, 180)));
        act(&mut session, Action::Rotate(-1));
        wait_for(&mut session, "a video turned the other way", |s| state(s).size == Some((180, 320)));
        act(&mut session, Action::Next);
        wait_for(&mut session, "other video", |s| playing(s) && state(s).size == Some((320, 180)));
        assert!(session.video_view.is_none());
        // Its first turn starts from upright again.
        act(&mut session, Action::Rotate(1));
        assert_eq!(session.video_view.as_ref().unwrap().turns(), 1);
    }

    #[test]
    fn a_video_zooms_like_an_image_and_the_next_file_starts_whole() {
        let (mut session, dir) = session(&[("clip.mp4", "1.mp4"), ("clip.mp4", "2.mp4"), ("photo.jpg", "3.jpg")]);
        session.open(&dir.path().join("1.mp4"), Instant::now());
        // (while the computer is busy, mpv may say that it plays before it says how large the picture is)
        wait_for(&mut session, "video", |s| playing(s) && state(s).size.is_some());
        assert!(!session.zoomed());
        act(&mut session, Action::Zoom { steps: 3.0, at: Some((0.0, 0.0)) });
        assert!(session.zoomed());
        let before = session.video_view.as_ref().unwrap().for_mpv();
        session.pan(-50.0, 0.0);
        assert!(session.video_view.as_ref().unwrap().for_mpv().1 < before.1);
        act(&mut session, Action::ToggleFit { at: (0.0, 0.0) });
        assert!(!session.zoomed());
        act(&mut session, Action::Zoom { steps: 3.0, at: None });
        act(&mut session, Action::Next);
        wait_for(&mut session, "other video", playing);
        assert!(!session.zoomed());
        act(&mut session, Action::Next);
        wait_for(&mut session, "image", image_named("3.jpg"));
        assert!(!session.zoomed());
        // What makes no sense for an image does nothing.
        act(&mut session, Action::VolumeBy(-5.0));
        assert_eq!((session.volume, session.changed_sound()), (100.0, None));
    }
}
