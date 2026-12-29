//! Keeps an installed or portable copy up to date, with the releases on GitHub.
//!
//! Nothing of it happens by itself while a window is open. A window that closes starts this program once more, without a window.
//! That process looks for a newer version at most once a day, downloads it, and has Velopack's `Update.exe` put it in place. That
//! ends every running copy, so it only starts when no window has been open for a while.
//!
//! The button in the settings looks and downloads at once. Putting it in place is that process's too, also when the person does not
//! want updates otherwise: they asked for this one.

use std::ffi::c_void;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant, SystemTime};

use velopack::sources::UpdateSource;
use velopack::{Error, UpdateCheck, UpdateManager, VelopackAsset, VelopackAssetFeed, bundle::Manifest};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::core::{HSTRING, w};

use super::install::{self, PACKAGE};
use crate::platform::UpdateNews;

/// Where the newest release's files are. A build that tests updating is made with another address in this variable.
const RELEASES: &str = match option_env!("RUSTMEDIA_UPDATES") {
    Some(address) => address,
    None => "https://github.com/LKH819/RustMedia/releases/latest/download",
};
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// What starts the process that updates.
const ASKED: &str = "--update";
/// The next look for a newer version is this long after the last one.
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// No window may have been open for this long: whoever closes one often opens the next.
const QUIET: Duration = Duration::from_secs(30);
/// A window that closed while it was downloading needs up to this long until it has ended.
const ENDING: Duration = Duration::from_secs(10);
/// How often to look whether something has changed that nobody reports.
const AGAIN: Duration = Duration::from_millis(500);
/// How long the server may take for each step, in milliseconds.
const PATIENCE: i32 = 30_000;
/// The list of versions is a few hundred bytes. More than this is something else.
const LARGEST_LIST: u64 = 1 << 20;

/// The folder with `Update.exe`, of the copy that is running. `None` when nobody can update this copy.
fn root() -> Option<PathBuf> {
    if !install::can_be_default() {
        return None;
    }
    Some(std::env::current_exe().ok()?.parent()?.parent()?.to_path_buf())
}

/// A name for something that all processes of this copy share, and no other copy does.
fn shared_name(what: &str) -> Option<HSTRING> {
    let mut hasher = DefaultHasher::new();
    std::env::current_exe().ok()?.to_string_lossy().to_lowercase().hash(&mut hasher);
    Some(HSTRING::from(format!(r"Local\RustMedia-{what}-{:016x}", hasher.finish())))
}

/// Says to the process that updates that a window is open, for as long as this process lives.
pub fn note_open_window() {
    if let Some(name) = shared_name("window") {
        // SAFETY: the name lives through the call. The handle stays open on purpose: Windows closes it with the process.
        let _ = unsafe { CreateMutexW(None, false, &name) };
    }
}

fn window_is_open() -> bool {
    shared_name("window").is_none_or(|name| {
        // SAFETY: the name lives through the call, and the handle is closed once.
        unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name).map(|handle| _ = CloseHandle(handle)).is_ok() }
    })
}

/// Downloading and putting in place is for one at a time, in all processes of this copy. Another one's turn comes when this is dropped.
struct Turn(HANDLE);

impl Turn {
    /// Waits for it this long. `None` when it is still another one's.
    fn take(patience: Duration) -> Result<Option<Turn>, Error> {
        let name = shared_name("update").ok_or_else(|| Error::NotInstalled("this copy has no path".into()))?;
        let since = Instant::now();
        loop {
            // SAFETY: the name lives through the call, and the error is read right after it.
            let (turn, taken) = unsafe { (CreateMutexW(None, false, &name).map(Turn), GetLastError() == ERROR_ALREADY_EXISTS) };
            let turn = turn.map_err(io::Error::from)?;
            if !taken {
                return Ok(Some(turn));
            }
            drop(turn); // (it would keep the name taken)
            if since.elapsed() >= patience {
                return Ok(None);
            }
            std::thread::sleep(AGAIN);
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        // SAFETY: it is open, and closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// What this copy remembers about updates: when it last looked (the file's time), the version that is downloaded (its first line),
/// and in which version the person asked for that (its second line, empty when nobody did).
struct Notes(PathBuf);

impl Notes {
    fn of(root: &Path) -> Notes {
        Notes(root.join("packages").join("last-check.txt"))
    }

    fn write(&self, downloaded: &str, asked: bool) -> io::Result<()> {
        std::fs::create_dir_all(self.0.parent().unwrap_or(Path::new("")))?;
        std::fs::write(&self.0, format!("{downloaded}\n{}", if asked { VERSION } else { "" }))
    }

    /// As if it had never looked.
    fn forget(&self) {
        let _ = std::fs::remove_file(&self.0);
    }

    /// One line of it, empty when there is none.
    fn line(&self, number: usize) -> String {
        std::fs::read_to_string(&self.0).ok().and_then(|text| Some(text.lines().nth(number)?.trim().to_owned())).unwrap_or_default()
    }

    /// Whether it is time to look again.
    fn is_due(&self, now: SystemTime) -> bool {
        let looked = std::fs::metadata(&self.0).and_then(|about| about.modified());
        // (a time in the future comes from a clock that was wrong)
        looked.map_or(true, |looked| now.duration_since(looked).map_or(true, |passed| passed >= EVERY))
    }

    /// Whether another version than this one is there already.
    fn is_waiting(&self, version: &str) -> bool {
        let downloaded = self.line(0);
        !downloaded.is_empty() && downloaded != version
    }

    /// Whether the person asked this version for the one that is waiting. (What they asked an older one for has been done, or they
    /// have put a newer one here themselves.)
    fn is_asked(&self, version: &str) -> bool {
        self.is_waiting(version) && self.line(1) == version
    }
}

/// Whether [`check_for_updates`] works for this copy.
pub fn can_check_for_updates() -> bool {
    install::can_be_default()
}

/// Looks for a newer version now, because the person wants to know, and downloads it. [`after_closing`] does the rest. `say` is
/// called with each step, the first time before this returns, and then from another thread.
pub fn check_for_updates(say: impl Fn(UpdateNews) + Send + 'static) {
    say(UpdateNews::Checking);
    std::thread::spawn(move || {
        let news = check(&say).unwrap_or_else(|error| UpdateNews::Failed(format!("Could not check: {}", reason(&error))));
        say(news);
    });
}

fn check(say: &impl Fn(UpdateNews)) -> Result<UpdateNews, Error> {
    let Some(root) = root() else { return Err(Error::NotInstalled("this copy was not installed".into())) };
    // (a process that is still downloading, from a window that closed before, stops once it is done: a window is open)
    let _turn = Turn::take(Duration::MAX)?;
    tempfile_in(&root)?;
    let manager = UpdateManager::new(Releases(RELEASES), None, None)?;
    let notes = Notes::of(&root);
    match manager.check_for_updates()? {
        UpdateCheck::UpdateAvailable(newer) => {
            let version = &newer.TargetFullRelease.Version;
            // (before it is here: if the window closes now, the process after it goes on)
            notes.write(version, true)?;
            say(UpdateNews::Downloading(version.clone()));
            if let Err(error) = manager.download_updates(&newer, None) {
                notes.forget();
                return Ok(UpdateNews::Failed(format!("Could not download {version}: {}", reason(&error))));
            }
        }
        UpdateCheck::NoUpdateAvailable => {}
        UpdateCheck::RemoteIsEmpty => return Err(io::Error::other("the list of versions is empty").into()),
    }
    let waiting = manager.get_update_pending_restart().map(|waiting| waiting.Version);
    notes.write(waiting.as_deref().unwrap_or_default(), waiting.is_some())?;
    Ok(waiting.map_or(UpdateNews::Newest, UpdateNews::Ready))
}

/// Why something did not work, for the person.
fn reason(error: &Error) -> String {
    let Error::Io(error) = error else { return error.to_string() };
    // (WinHTTP's errors have no text of their own. The code is in the lower half of what `windows` makes of it)
    match error.raw_os_error().map(|code| code as u32).filter(|code| code >> 16 == 0x8007).map(|code| code & 0xffff) {
        Some(12002) => "the server took too long to answer".to_owned(),
        Some(12007 | 12029 | 12030) => "there is no connection to the server".to_owned(),
        Some(12175) => "the connection to the server is not secure".to_owned(),
        Some(code @ 12000..=12999) => format!("the network does not work (error {code})"),
        _ => error.to_string(),
    }
}

/// Starts the process that updates, when there may be something for it to do. Called when a window closes. `wanted`: the person
/// wants updates without asking for each.
pub fn after_closing(wanted: bool) {
    let Some(root) = root() else { return };
    let notes = Notes::of(&root);
    let by_itself = wanted && (notes.is_due(SystemTime::now()) || notes.is_waiting(VERSION));
    if !by_itself && !notes.is_asked(VERSION) {
        return;
    }
    if let Ok(program) = std::env::current_exe() {
        let nothing = std::process::Stdio::null;
        let mut command = std::process::Command::new(program);
        // (not in the folder with the person's files, which could not be removed or renamed until it ends)
        command.arg(ASKED).current_dir(&root).stdin(nothing()).stdout(nothing()).stderr(nothing());
        let _ = command.spawn();
    }
}

/// Updates, if this process was started for that. The answer is the exit code, or `None` in a normal start. `wanted` says
/// whether the person wants updates: that may change while this waits.
pub fn update_step(wanted: impl Fn() -> bool) -> Option<u8> {
    (std::env::args_os().nth(1)? == ASKED).then(|| update(wanted).is_err().into())
}

fn update(wanted: impl Fn() -> bool) -> Result<(), Error> {
    let Some(root) = root() else { return Err(Error::NotInstalled("this copy was not installed".into())) };
    // (it is this process's until it ends)
    let Some(_turn) = Turn::take(ENDING)? else { return Ok(()) };
    let notes = Notes::of(&root);
    let allowed = || wanted() || notes.is_asked(VERSION);
    if !allowed() {
        return Ok(());
    }
    // Velopack would ask for an administrator where this person may not write. RustMedia never does.
    tempfile_in(&root)?;

    let manager = UpdateManager::new(Releases(RELEASES), None, None)?;
    if wanted() && notes.is_due(SystemTime::now()) {
        download_newest(&manager)?;
    } else if notes.is_asked(VERSION) && manager.get_update_pending_restart().is_none() {
        // The window closed before it was here. This is tried once, and not at every closing.
        download_newest(&manager).inspect_err(|_| notes.forget())?;
    }
    let Some(waiting) = manager.get_update_pending_restart() else { return Ok(notes.write("", false)?) };
    notes.write(&waiting.Version, notes.is_asked(VERSION))?;
    let since = Instant::now();
    while since.elapsed() < QUIET {
        std::thread::sleep(AGAIN);
        if window_is_open() {
            return Ok(()); // (that window starts this again when it closes)
        }
    }
    if !allowed() {
        return Ok(());
    }
    // Waits until this process has ended, shows nothing, and starts nothing afterwards.
    manager.wait_exit_then_apply_updates(waiting, true, false, Vec::<String>::new())
}

/// Downloads the newest version, if it is newer than this one.
fn download_newest(manager: &UpdateManager) -> Result<(), Error> {
    if let UpdateCheck::UpdateAvailable(newer) = manager.check_for_updates()? {
        // (checks its size and its SHA-256, and does nothing when it is there already)
        manager.download_updates(&newer, None)?;
    }
    Ok(())
}

/// Whether files can be made in a folder: makes one, and removes it.
fn tempfile_in(folder: &Path) -> io::Result<()> {
    let probe = folder.join(format!("{}.probe", std::process::id()));
    std::fs::write(&probe, "")?;
    std::fs::remove_file(probe)
}

/// The files of the newest release. Unlike Velopack's own sources, it tells the server nothing about this copy.
struct Releases(&'static str);

impl UpdateSource for Releases {
    fn get_release_feed(&self, channel: &str, _: &Manifest, _: &str) -> Result<VelopackAssetFeed, Error> {
        let mut text = Vec::new();
        fetch(&format!("{}/releases.{channel}.json", self.0), LARGEST_LIST, &mut text)?;
        Ok(only_ours(serde_json::from_slice(&text)?))
    }

    fn download_release_entry(&self, asset: &VelopackAsset, file: &Path, _: Option<Sender<i16>>) -> Result<(), Error> {
        let mut file = std::fs::File::create(file)?;
        Ok(fetch(&format!("{}/{}", self.0, asset.FileName), asset.Size, &mut file)?)
    }
}

/// Leaves out what is not a version of this program, or has a name that could lead out of its folder.
fn only_ours(mut feed: VelopackAssetFeed) -> VelopackAssetFeed {
    let plain = |name: &str| name.ends_with(".nupkg") && name.chars().all(|c| c.is_ascii_alphanumeric() || "-._+".contains(c));
    feed.Assets.retain(|asset| asset.PackageId == PACKAGE && plain(&asset.FileName) && asset.SHA256.len() == 64);
    feed
}

/// An address in the parts that WinHTTP wants: whether it is encrypted, the server, its port and the path.
fn parts(address: &str) -> Option<(bool, &str, u16, &str)> {
    let (scheme, rest) = address.split_once("://")?;
    let secure = match scheme {
        "https" => true,
        "http" => false,
        _ => return None,
    };
    let (server, path) = rest.split_at(rest.find('/')?);
    let (server, port) = match server.split_once(':') {
        Some((server, port)) => (server, port.parse().ok()?),
        None => (server, if secure { 443 } else { 80 }),
    };
    (!server.is_empty()).then_some((secure, server, port, path))
}

/// Something of WinHTTP's, closed when it is dropped.
struct Handle(*mut c_void);

impl Handle {
    fn new(handle: *mut c_void) -> io::Result<Handle> {
        if handle.is_null() { Err(io::Error::last_os_error()) } else { Ok(Handle(handle)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: it is open, and closed only here.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

impl Read for Handle {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut read = 0;
        // SAFETY: the buffer is as long as is said.
        unsafe { WinHttpReadData(self.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut read) }?;
        Ok(read as usize)
    }
}

/// Downloads a file with what Windows has for it, so the person's proxy and certificates count. An error when it is not there, or
/// longer than `most`. It follows the server to another address, but never from an encrypted one to one that is not.
fn fetch(address: &str, most: u64, into: &mut impl Write) -> io::Result<()> {
    let (secure, server, port, path) = parts(address).ok_or(io::ErrorKind::InvalidInput)?;
    let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
    // SAFETY: the texts and the pointers to locals live through the calls. The handles are dropped in the order that WinHTTP wants:
    // the last one first.
    let session = Handle::new(unsafe { WinHttpOpen(w!("RustMedia"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0) })?;
    unsafe { WinHttpSetTimeouts(session.0, PATIENCE, PATIENCE, PATIENCE, PATIENCE) }?;
    let connection = Handle::new(unsafe { WinHttpConnect(session.0, &HSTRING::from(server), port, 0) })?;
    let request = unsafe { WinHttpOpenRequest(connection.0, w!("GET"), &HSTRING::from(path), None, None, null_mut(), flags) };
    let request = Handle::new(request)?;
    let (mut status, mut size) = (0u32, size_of::<u32>() as u32);
    unsafe {
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, null_mut())?;
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        WinHttpQueryHeaders(request.0, what, None, Some((&raw mut status).cast()), &mut size, null_mut())?;
    }
    if status != 200 {
        return Err(io::Error::other(format!("the server answered {status}")));
    }
    let copied = io::copy(&mut request.take(most.saturating_add(1)), into)?;
    if copied > most { Err(io::Error::other("the file is longer than it should be")) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A server on this computer that answers each path with a text, for as long as the test runs.
    fn serve(answers: &'static [(&'static str, &'static str, &'static str)]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut asked = [0; 2048];
                let length = stream.read(&mut asked).unwrap();
                let asked = String::from_utf8_lossy(&asked[..length]).into_owned();
                let path = asked.split(' ').nth(1).unwrap_or_default();
                let (_, head, body) = answers.iter().find(|(other, ..)| *other == path).unwrap_or(&("", "404 Not Found", ""));
                let _ = write!(stream, "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        address
    }

    #[test]
    fn files_are_downloaded_whole_or_not_at_all() {
        let server = serve(&[("/a", "200 OK", "hello"), ("/moved", "302 Found\r\nLocation: /a", ""), ("/broken", "500 Oh", "hello")]);
        let get = |path: &str, most| {
            let mut found = Vec::new();
            fetch(&format!("{server}{path}"), most, &mut found).map(|()| String::from_utf8(found).unwrap())
        };
        assert_eq!(get("/a", 5).unwrap(), "hello");
        assert_eq!(get("/moved", 100).unwrap(), "hello", "GitHub sends everyone on to another address");
        for (path, most) in [("/a", 4), ("/missing", 100), ("/broken", 100)] {
            assert!(get(path, most).is_err(), "{path}");
        }
        assert!(fetch("ftp://example.org/a", 5, &mut Vec::new()).is_err());
    }

    #[test]
    fn a_reason_can_be_read() {
        // (nobody listens there: the listener is gone at once)
        let address = format!("http://{}/a", TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap());
        let error = fetch(&address, 5, &mut Vec::new()).unwrap_err();
        assert_eq!(reason(&error.into()), "there is no connection to the server");
        let network = |code: u32| reason(&io::Error::from_raw_os_error((0x8007_0000 | code) as i32).into());
        assert_eq!(network(12007), "there is no connection to the server");
        assert_eq!(network(12152), "the network does not work (error 12152)");
        assert_eq!(reason(&io::Error::other("the server answered 500").into()), "the server answered 500");
    }

    #[test]
    fn an_address_has_its_parts() {
        assert_eq!(parts(&format!("{RELEASES}/a.json")).map(|(secure, server, port, _)| (secure, server, port)), Some((true, "github.com", 443)));
        assert_eq!(parts("http://127.0.0.1:81/x/y"), Some((false, "127.0.0.1", 81, "/x/y")));
        for wrong in ["", "github.com/a", "https://github.com", "https:///a", "file:///c:/a", "http://a:port/"] {
            assert_eq!(parts(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn only_versions_of_this_program_are_taken() {
        let asset = |package: &str, file: &str, sha256: String| VelopackAsset {
            PackageId: package.into(),
            FileName: file.into(),
            SHA256: sha256,
            ..VelopackAsset::default()
        };
        let good = "RustMediaPlayer-0.3.0-full.nupkg";
        let sum = || "A".repeat(64);
        let wrong = [
            asset("Other", good, sum()),
            asset(PACKAGE, r"..\..\evil.nupkg", sum()),
            asset(PACKAGE, "../evil.nupkg", sum()),
            asset(PACKAGE, "https://example.org/evil.nupkg", sum()),
            asset(PACKAGE, "evil.exe", sum()),
            asset(PACKAGE, good, String::new()),
        ];
        let feed = VelopackAssetFeed { Assets: wrong.into_iter().chain([asset(PACKAGE, good, sum())]).collect() };
        let left: Vec<_> = only_ours(feed).Assets.into_iter().map(|asset| asset.FileName).collect();
        assert_eq!(left, [good]);
    }

    #[test]
    fn it_looks_once_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let notes = Notes::of(dir.path());
        let now = SystemTime::now();
        assert!(notes.is_due(now) && !notes.is_waiting("0.2.0"), "it never looked");
        notes.write("", false).unwrap();
        assert!(!notes.is_due(SystemTime::now()) && !notes.is_waiting("0.2.0"));
        assert!(notes.is_due(SystemTime::now() + EVERY));
        assert!(notes.is_due(now - EVERY), "the clock was wrong");
        notes.write("0.3.0", false).unwrap();
        assert!(notes.is_waiting("0.2.0"));
        assert!(!notes.is_waiting("0.3.0"), "it is in place by now");
        std::fs::write(&notes.0, "0.3.0").unwrap();
        assert!(notes.is_waiting("0.2.0") && !notes.is_asked("0.2.0"), "version 0.4.0 wrote one line");
    }

    #[test]
    fn what_was_asked_for_is_done_once() {
        let dir = tempfile::tempdir().unwrap();
        let notes = Notes::of(dir.path());
        assert!(!notes.is_asked(VERSION));
        notes.write("99.0.0", true).unwrap();
        assert!(notes.is_waiting(VERSION) && notes.is_asked(VERSION));
        assert!(!notes.is_asked("99.0.0"), "it is in place by now");
        assert!(!notes.is_asked("100.0.0"), "the person put a newer one here themselves");
        notes.write("99.0.0", false).unwrap();
        assert!(notes.is_waiting(VERSION) && !notes.is_asked(VERSION), "it came by itself");
        notes.write("99.0.0", true).unwrap();
        notes.forget();
        assert!(!notes.is_asked(VERSION) && notes.is_due(SystemTime::now()));
    }

    #[test]
    fn one_at_a_time_updates() {
        let turn = Turn::take(Duration::ZERO).unwrap();
        assert!(turn.is_some());
        assert!(Turn::take(Duration::ZERO).unwrap().is_none());
        let waits = std::thread::spawn(|| Turn::take(ENDING).unwrap().is_some());
        drop(turn);
        assert!(waits.join().unwrap());
    }

    #[test]
    fn a_copy_that_was_only_built_is_never_updated() {
        assert_eq!(root(), None);
        assert!(update(|| true).is_err());
        assert!(!can_check_for_updates() && check(&|_| {}).is_err());
        assert_eq!(update_step(|| true), None, "a normal start does not update");
    }

    #[test]
    fn an_open_window_is_noticed() {
        assert!(!window_is_open());
        note_open_window();
        assert!(window_is_open());
    }
}
