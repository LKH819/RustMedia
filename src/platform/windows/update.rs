//! Keeps an installed or portable copy up to date, with the releases on GitHub.
//!
//! Nothing of it happens while a window is open. A window that closes starts this program once more, without a window. That
//! process looks for a newer version at most once a day, downloads it, and has Velopack's `Update.exe` put it in place. That ends
//! every running copy, so it only starts when no window has been open for a while.

use std::ffi::c_void;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant, SystemTime};

use velopack::sources::UpdateSource;
use velopack::{Error, UpdateCheck, UpdateManager, VelopackAsset, VelopackAssetFeed, bundle::Manifest};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::core::{HSTRING, w};

use super::install::{self, PACKAGE};

/// Where the newest release's files are. A build that tests updating is made with another address in this variable.
const RELEASES: &str = match option_env!("RUSTMEDIA_UPDATES") {
    Some(address) => address,
    None => "https://github.com/LKH819/RustMedia/releases/latest/download",
};
/// What starts the process that updates.
const ASKED: &str = "--update";
/// The next look for a newer version is this long after the last one.
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// No window may have been open for this long: whoever closes one often opens the next.
const QUIET: Duration = Duration::from_secs(30);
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

/// What this copy remembers about updates: when it last looked (the file's time), and the version that is downloaded (its text).
struct Notes(PathBuf);

impl Notes {
    fn of(root: &Path) -> Notes {
        Notes(root.join("packages").join("last-check.txt"))
    }

    fn write(&self, downloaded: &str) -> io::Result<()> {
        std::fs::create_dir_all(self.0.parent().unwrap_or(Path::new("")))?;
        std::fs::write(&self.0, downloaded)
    }

    /// Whether it is time to look again.
    fn is_due(&self, now: SystemTime) -> bool {
        let looked = std::fs::metadata(&self.0).and_then(|about| about.modified());
        // (a time in the future comes from a clock that was wrong)
        looked.map_or(true, |looked| now.duration_since(looked).map_or(true, |passed| passed >= EVERY))
    }

    /// Whether another version than this one is there already.
    fn is_waiting(&self, version: &str) -> bool {
        std::fs::read_to_string(&self.0).is_ok_and(|text| !text.trim().is_empty() && text.trim() != version)
    }
}

/// Starts the process that updates, when there may be something for it to do. Called when a window closes.
pub fn after_closing() {
    let Some(root) = root() else { return };
    let notes = Notes::of(&root);
    if !notes.is_due(SystemTime::now()) && !notes.is_waiting(env!("CARGO_PKG_VERSION")) {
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
    // One at a time. It is this process's until it ends.
    let name = shared_name("update").ok_or_else(|| Error::NotInstalled("this copy has no path".into()))?;
    // SAFETY: the name lives through the call, and the error is read right after it.
    let (_mutex, taken) = unsafe { (CreateMutexW(None, false, &name), GetLastError() == ERROR_ALREADY_EXISTS) };
    if taken || !wanted() {
        return Ok(());
    }
    // Velopack would ask for an administrator where this person may not write. RustMedia never does.
    tempfile_in(&root)?;

    let manager = UpdateManager::new(Releases(RELEASES), None, None)?;
    let notes = Notes::of(&root);
    if notes.is_due(SystemTime::now()) {
        if let UpdateCheck::UpdateAvailable(newer) = manager.check_for_updates()? {
            // (checks its size and its SHA-256, and does nothing when it is there already)
            manager.download_updates(&newer, None)?;
        }
    }
    let Some(waiting) = manager.get_update_pending_restart() else { return Ok(notes.write("")?) };
    notes.write(&waiting.Version)?;
    let since = Instant::now();
    while since.elapsed() < QUIET {
        std::thread::sleep(Duration::from_millis(500));
        if window_is_open() {
            return Ok(()); // (that window starts this again when it closes)
        }
    }
    if !wanted() {
        return Ok(());
    }
    // Waits until this process has ended, shows nothing, and starts nothing afterwards.
    manager.wait_exit_then_apply_updates(waiting, true, false, Vec::<String>::new())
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
        notes.write("").unwrap();
        assert!(!notes.is_due(SystemTime::now()) && !notes.is_waiting("0.2.0"));
        assert!(notes.is_due(SystemTime::now() + EVERY));
        assert!(notes.is_due(now - EVERY), "the clock was wrong");
        notes.write("0.3.0").unwrap();
        assert!(notes.is_waiting("0.2.0"));
        assert!(!notes.is_waiting("0.3.0"), "it is in place by now");
    }

    #[test]
    fn a_copy_that_was_only_built_is_never_updated() {
        assert_eq!(root(), None);
        assert!(update(|| true).is_err());
        assert_eq!(update_step(|| true), None, "a normal start does not update");
    }

    #[test]
    fn an_open_window_is_noticed() {
        assert!(!window_is_open());
        note_open_window();
        assert!(window_is_open());
    }
}
