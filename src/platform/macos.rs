//! The Mac's side of [`crate::platform`].

mod application;
mod imageio;

use std::ffi::{CString, c_char, c_int, c_void};
use std::io::{IsTerminal, Write};
use std::os::macos::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use objc2::rc::Retained;
use objc2_app_kit::{NSScreen, NSView, NSWindow, NSWindowStyleMask};
use objc2_foundation::NSRect;

use crate::view::Area;

pub use self::application::{Request, asked, connect, make_menu, scroll_coasts};
pub use self::imageio::{decode_with_system, dimensions_with_system, opens_as_tiff};

type CfString = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(allocator: *const c_void, text: *const c_char, encoding: u32) -> CfString;
    fn CFRelease(object: *const c_void);
    fn CFUserNotificationDisplayAlert(
        timeout: f64,
        level: u64,
        icon: *const c_void,
        sound: *const c_void,
        localization: *const c_void,
        header: CfString,
        message: CfString,
        default_button: CfString,
        alternate_button: CfString,
        other_button: CfString,
        response: *mut u64,
    ) -> i32;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(kind: CfString, level: u32, name: CfString, id: *mut u32) -> c_int;
    fn IOPMAssertionRelease(id: u32) -> c_int;
}

/// A text for macOS' C functions, released when it is dropped.
struct Text(CfString);

impl Text {
    fn new(text: &str) -> Text {
        const UTF8: u32 = 0x0800_0100;
        let text = CString::new(text.replace('\0', "")).unwrap_or_default();
        // SAFETY: the text lives through the call, which copies it.
        Text(unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8) })
    }
}

impl Drop for Text {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: made by a function that hands it over, and released once.
            unsafe { CFRelease(self.0) };
        }
    }
}

/// macOS' number for the promise to keep the screen on, while there is one.
static AWAKE: Mutex<Option<u32>> = Mutex::new(None);

/// Keeps the screen on and the computer awake, or no longer. Lasts while the process lives.
pub fn keep_display_awake(on: bool) {
    let mut awake = AWAKE.lock().unwrap_or_else(PoisonError::into_inner);
    match *awake {
        None if on => {
            const LEVEL_ON: u32 = 255;
            let (kind, name) = (Text::new("PreventUserIdleDisplaySleep"), Text::new("RustMedia plays a video"));
            let mut id = 0;
            // SAFETY: the texts and the local live through the call.
            if unsafe { IOPMAssertionCreateWithName(kind.0, LEVEL_ON, name.0, &mut id) } == 0 {
                *awake = Some(id);
            }
        }
        Some(id) if !on => {
            // SAFETY: takes no pointers.
            unsafe { IOPMAssertionRelease(id) };
            *awake = None;
        }
        _ => {}
    }
}

fn library_folder() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    home.is_absolute().then(|| home.join("Library"))
}

/// Where the program may keep what it can make again at any time. `None` if macOS does not say.
pub fn cache_folder() -> Option<PathBuf> {
    Some(library_folder()?.join("Caches").join("RustMedia"))
}

/// Where the person's settings are kept. `None` if macOS does not say.
pub fn settings_file() -> Option<PathBuf> {
    Some(library_folder()?.join("Application Support").join("RustMedia").join("settings.toml"))
}

/// AppKit's own window.
fn ns_window(window: &winit::window::Window) -> Option<Retained<NSWindow>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(RawWindowHandle::AppKit(handle)) = window.window_handle().map(|handle| handle.as_raw()) else { return None };
    // SAFETY: the view lives as long as the window, and winit gives handles to the main thread only.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    view.window()
}

/// Keeps a window off the screen, whatever else is done to it, or lets it show again.
pub fn cloak(window: &winit::window::Window, on: bool) {
    if let Some(window) = ns_window(window) {
        // SAFETY: a plain call on a live object.
        unsafe { window.setAlphaValue(if on { 0.0 } else { 1.0 }) };
    }
}

/// Leaves fullscreen when macOS has not, though winit was told to and believes it: macOS ignores that while the window is only
/// just entering. Returns whether the window was still fullscreen.
pub fn finish_leaving_fullscreen(window: &winit::window::Window) -> bool {
    if window.fullscreen().is_some() {
        return false;
    }
    let Some(window) = ns_window(window).filter(|window| window.styleMask().contains(NSWindowStyleMask::FullScreen)) else { return false };
    window.toggleFullScreen(None);
    true
}

/// What the menu bar and the Dock leave of a screen. `None` if macOS does not say.
pub fn free_area(monitor: &winit::monitor::MonitorHandle) -> Option<Area> {
    use winit::platform::macos::MonitorHandleExtMacOS;
    // SAFETY: winit gives a retained NSScreen, which this only looks at.
    let screen: &NSScreen = unsafe { monitor.ns_screen()?.cast::<NSScreen>().as_ref()? };
    Some(free_part(monitor.position().into(), screen.frame(), screen.visibleFrame(), monitor.scale_factor()))
}

/// The free part of a screen whose upper left corner is at `corner`, in pixels. macOS counts points, from the bottom up.
fn free_part(corner: (i32, i32), whole: NSRect, free: NSRect, scale: f64) -> Area {
    let left = free.origin.x - whole.origin.x;
    let top = (whole.origin.y + whole.size.height) - (free.origin.y + free.size.height);
    let pixels = |points: f64| (points * scale).round();
    Area {
        corner: (corner.0 + pixels(left) as i32, corner.1 + pixels(top) as i32),
        size: (pixels(free.size.width) as u32, pixels(free.size.height) as u32),
    }
}

/// How long ago this process was created. Zero if macOS does not say.
pub fn process_age() -> Duration {
    // SAFETY: the struct is plain numbers, for which zeros are fine, and the call gets its size.
    let (info, read) = unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = size_of::<libc::proc_bsdinfo>() as c_int;
        let read = libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size);
        (info, read == size)
    };
    let created = UNIX_EPOCH + Duration::from_secs(info.pbi_start_tvsec) + Duration::from_micros(info.pbi_start_tvusec);
    if read { SystemTime::now().duration_since(created).unwrap_or_default() } else { Duration::ZERO }
}

/// Ends this process at once. Libraries get no chance to clean up, so none can get stuck at it: the graphics driver and mpv
/// have threads of their own.
pub fn end_process(code: u8) -> ! {
    let _ = std::io::stdout().flush();
    // SAFETY: no pointers. No file is half written: only caches ever are.
    unsafe { libc::_exit(code.into()) }
}

/// Ends this process after a time, whatever its threads are doing then. For a process that is ending anyway: a graphics driver
/// or mpv that is stuck must not leave it behind, unseen.
pub fn end_process_after(time: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(time);
        end_process(0);
    });
}

/// Nothing to do here: a Mac program prints to the terminal it was started from.
pub fn attach_console() {}

/// Says why the program cannot go on: in the terminal it was started from, or in a message box when Finder started it.
pub fn report(message: &str) {
    eprintln!("rustmedia: {message}");
    // SAFETY: takes no pointers. (what Finder and the Dock start has launchd for a parent)
    let from_finder = unsafe { libc::getppid() } == 1 && !std::io::stderr().is_terminal();
    if from_finder {
        const STOP: u64 = 0;
        let (header, message) = (Text::new("RustMedia"), Text::new(message));
        let (none, mut response) = (std::ptr::null(), 0);
        // SAFETY: the texts and the local live through the call, and everything else may be null.
        unsafe { CFUserNotificationDisplayAlert(0.0, STOP, none, none, none, header.0, message.0, none, none, none, &mut response) };
    }
}

/// The system's font for a Chinese, Japanese or Korean character.
pub fn font_for(character: char) -> Option<PathBuf> {
    // (not PingFang: its outlines are in a format of Apple's own)
    let name = match character {
        '\u{3040}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9F}' => "ヒラギノ角ゴシック W3.ttc",
        '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{A960}'..='\u{A97F}' | '\u{AC00}'..='\u{D7FF}' => "AppleSDGothicNeo.ttc",
        '\u{2E80}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{FE30}'..='\u{FE4F}' | '\u{FF00}'..='\u{FFEF}' => "Hiragino Sans GB.ttc",
        _ => return None,
    };
    Some(Path::new("/System/Library/Fonts").join(name))
}

/// Whether a file's content is on this computer. False for one that iCloud and the like would download first.
pub fn is_local(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|about| !is_away(about.st_flags()))
}

fn is_away(flags: u32) -> bool {
    /// `SF_DATALESS`: the name is here, and the content is not.
    const DATALESS: u32 = 0x4000_0000;
    flags & DATALESS != 0
}

/// Where the newest version is.
const DOWNLOADS: &str = "https://github.com/LKH819/RustMedia/releases/latest";

/// Whether this copy can open a list of default apps. Not on a Mac: Finder's Get Info chooses.
pub fn can_be_default() -> bool {
    false
}

pub fn choose_default_apps() {}

/// There is no installer that starts the program.
pub fn installer_step() -> Option<u8> {
    None
}

/// The Mac version does not update itself.
pub fn update_step(_wanted: impl Fn() -> bool) -> Option<u8> {
    None
}

pub fn after_closing(_wanted: bool) {}

/// The button for it only opens a page, which every copy can.
pub fn can_check_for_updates() -> bool {
    true
}

/// Opens the page with the newest version in the browser. There is nothing to say about it: this program uses no network.
pub fn check_for_updates(_say: impl Fn(super::UpdateNews) + Send + 'static) {
    std::thread::spawn(|| std::process::Command::new("/usr/bin/open").arg(DOWNLOADS).status());
}

pub fn note_open_window() {}

pub fn join_taskbar_button() {}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::{NSPoint, NSSize};

    #[test]
    fn a_file_that_is_elsewhere_is_not_local() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        std::fs::write(&path, "x").unwrap();
        assert!(is_local(&path));
        assert!(!is_local(&dir.path().join("missing")));
        // (only macOS itself can set the mark)
        assert!(is_away(0x4000_0000 | 0x20) && !is_away(0x20));
    }

    #[test]
    fn the_screen_stays_on_only_while_asked() {
        let promised = || AWAKE.lock().unwrap().is_some();
        keep_display_awake(true);
        assert!(promised());
        keep_display_awake(true);
        keep_display_awake(false);
        assert!(!promised());
    }

    #[test]
    fn files_are_kept_where_macos_wants_them() {
        let ends = |path: Option<PathBuf>, end: &str| path.unwrap().ends_with(end);
        assert!(ends(settings_file(), "Library/Application Support/RustMedia/settings.toml"));
        assert!(ends(cache_folder(), "Library/Caches/RustMedia"));
    }

    #[test]
    fn far_eastern_characters_have_a_font() {
        for character in ['照', 'あ', '한', '，'] {
            let path = font_for(character).unwrap();
            assert!(path.is_file(), "{character}: {}", path.display());
        }
        assert_eq!(font_for('é'), None);
    }

    #[test]
    fn the_menu_bar_and_the_dock_are_left_free() {
        let rect = |x, y, w, h| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
        // A Retina screen with a menu bar of 30 points and a Dock of 70 below.
        let free = free_part((0, 0), rect(0.0, 0.0, 1500.0, 1000.0), rect(0.0, 70.0, 1500.0, 900.0), 2.0);
        assert_eq!((free.corner, free.size), ((0, 60), (3000, 1800)));
        // One left of it, a little higher, with the Dock at its left.
        let free = free_part((-1920, -80), rect(-1920.0, 0.0, 1920.0, 1080.0), rect(-1850.0, 0.0, 1850.0, 1050.0), 1.0);
        assert_eq!((free.corner, free.size), ((-1850, -50), (1850, 1050)));
    }

    #[test]
    fn a_process_knows_its_age() {
        assert!(process_age() > Duration::ZERO && process_age() < Duration::from_secs(3600));
    }
}
