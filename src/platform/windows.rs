//! Windows' side of [`crate::platform`].

mod install;
mod update;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use image::metadata::Orientation;
use windows::Win32::Foundation::{
    FILETIME, GENERIC_READ, WINCODEC_ERR_BADHEADER, WINCODEC_ERR_BADIMAGE, WINCODEC_ERR_COMPONENTINITIALIZEFAILURE,
    WINCODEC_ERR_COMPONENTNOTFOUND, WINCODEC_ERR_UNKNOWNIMAGEFORMAT,
};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN, GetFileAttributesW,
    INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes, TerminateProcess};
use windows::Win32::System::Variant::VT_UI2;
use windows::core::{HSTRING, Interface, w};

use crate::image::Picture;
use crate::image::decode::{self, Fixes};
use crate::view::Area;

pub use self::install::{can_be_default, choose_default_apps, installer_step, join_taskbar_button};
pub use self::update::{after_closing, can_check_for_updates, check_for_updates, note_open_window, update_step};

/// Keeps the screen on and the computer awake, or no longer. Lasts while the calling thread lives.
pub fn keep_display_awake(on: bool) {
    let what = if on { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
    // SAFETY: takes no pointers.
    unsafe { SetThreadExecutionState(what) };
}

/// Where the program may keep what it can make again at any time. `None` if Windows does not say.
pub fn cache_folder() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    local.is_absolute().then(|| local.join("RustMedia"))
}

/// Where the person's settings are kept. `None` if Windows does not say.
pub fn settings_file() -> Option<PathBuf> {
    let roaming = PathBuf::from(std::env::var_os("APPDATA")?);
    roaming.is_absolute().then(|| roaming.join("RustMedia").join("settings.toml"))
}

/// Keeps a window off the screen, whatever else is done to it, or lets it show again.
pub fn cloak(window: &winit::window::Window, on: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
    let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|handle| handle.as_raw()) else { return };
    let on = windows::core::BOOL::from(on);
    // SAFETY: the window lives through the call, and the value is a live local of the size that is given.
    let _ = unsafe { DwmSetWindowAttribute(HWND(handle.hwnd.get() as *mut _), DWMWA_CLOAK, (&raw const on).cast(), size_of_val(&on) as u32) };
}

/// What the taskbar leaves of a screen. `None` if Windows does not say.
pub fn free_area(monitor: &winit::monitor::MonitorHandle) -> Option<Area> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
    use winit::platform::windows::MonitorHandleExtWindows;
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: the struct is a live local that says how large it is. A screen that is gone makes the call fail.
    unsafe { GetMonitorInfoW(HMONITOR(monitor.hmonitor() as *mut _), &mut info) }.ok().ok()?;
    let free = info.rcWork;
    Some(Area { corner: (free.left, free.top), size: ((free.right - free.left) as u32, (free.bottom - free.top) as u32) })
}

/// How long ago this process was created. Zero if Windows does not say.
pub fn process_age() -> Duration {
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // SAFETY: the pointers are to live locals, and the handle is this process's own pseudo handle.
    unsafe {
        if GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user).is_err() {
            return Duration::ZERO;
        }
        // (FILETIME counts 100 ns steps)
        Duration::from_nanos(ticks(GetSystemTimePreciseAsFileTime()).saturating_sub(ticks(created)) * 100)
    }
}

/// Ends this process at once. Libraries get no chance to clean up, so none can get stuck at it: the graphics driver and mpv
/// have threads of their own.
pub fn end_process(code: u8) -> ! {
    let _ = std::io::stdout().flush();
    // SAFETY: no pointers; the handle is this process's own pseudo handle. No file is half written: only caches ever are.
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), u32::from(code)) };
    std::process::exit(code.into())
}

/// Ends this process after a time, whatever its threads are doing then. For a process that is ending anyway: a graphics driver
/// or mpv that is stuck must not leave it behind, unseen.
pub fn end_process_after(time: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(time);
        end_process(0);
    });
}

/// Sends what the program prints to the terminal it was started from, if there was one. A windowed program has no output
/// of its own; output that was redirected to a file or a pipe stays there.
pub fn attach_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: no pointers. It fails when there is no terminal, which is fine.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Says why the program cannot go on: in the terminal it was started from, or in a message box when there is none.
pub fn report(message: &str) {
    use windows::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    attach_console();
    // SAFETY: no pointers but the texts, which live through the call.
    unsafe {
        if GetStdHandle(STD_ERROR_HANDLE).is_ok_and(|handle| !handle.is_invalid()) {
            eprintln!("rustmedia: {message}");
        } else {
            MessageBoxW(None, &HSTRING::from(message), w!("RustMedia"), MB_OK | MB_ICONERROR);
        }
    }
}

thread_local! {
    /// Windows' image decoders, made on first use in each thread.
    static IMAGING: windows::core::Result<IWICImagingFactory> = {
        // SAFETY: no pointers. When the thread already uses COM the other way this fails, and the next call works all the same.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
        }
    };
}

/// An image opened by Windows' own decoders.
struct SystemImage {
    factory: IWICImagingFactory,
    frame: IWICBitmapFrameDecode,
    /// As stored.
    size: (u32, u32),
    orientation: Orientation,
}

/// Why Windows could not read an image, in words that help.
fn explain(error: &windows::core::Error, path: &Path) -> String {
    // (Windows cannot tell an unknown kind of image from something that is no image at all)
    let heif = || {
        let mut start = [0; 8];
        std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut start)).is_ok() && start.ends_with(b"ftyp")
    };
    match error.code() {
        WINCODEC_ERR_COMPONENTNOTFOUND | WINCODEC_ERR_COMPONENTINITIALIZEFAILURE if heif() => {
            "Windows has no decoder for this image. HEIC and AVIF need \"HEIF Image Extensions\" from the Microsoft Store.".into()
        }
        WINCODEC_ERR_COMPONENTNOTFOUND
        | WINCODEC_ERR_COMPONENTINITIALIZEFAILURE
        | WINCODEC_ERR_UNKNOWNIMAGEFORMAT
        | WINCODEC_ERR_BADHEADER
        | WINCODEC_ERR_BADIMAGE => "This is not an image that can be read, or it is damaged".into(),
        _ => error.message(),
    }
}

impl SystemImage {
    fn open(path: &Path) -> windows::core::Result<SystemImage> {
        let factory = IMAGING.with(Clone::clone)?;
        let name = HSTRING::from(path);
        // SAFETY: the name and the locals the results are written to live through the calls.
        unsafe {
            let decoder = factory.CreateDecoderFromFilename(&name, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
            let frame = decoder.GetFrame(0)?;
            let (mut width, mut height) = (0, 0);
            frame.GetSize(&mut width, &mut height)?;
            // (the HEIF decoder, which also reads AVIF, has already turned the picture)
            let upright = decoder.GetContainerFormat()? == GUID_ContainerFormatHeif;
            let orientation = if upright { None } else { orientation(&frame) };
            Ok(SystemImage { factory, frame, size: (width, height), orientation: orientation.unwrap_or(Orientation::NoTransforms) })
        }
    }

    /// The embedded colour profile.
    fn profile(&self) -> Option<Vec<u8>> {
        let mut count = 0;
        // SAFETY: the slices and locals live through the calls, and the bindings pass the slices' lengths.
        unsafe {
            self.frame.GetColorContexts(&mut [], &mut count).ok()?;
            let mut contexts = (0..count).map(|_| self.factory.CreateColorContext().map(Some)).collect::<Result<Vec<_>, _>>().ok()?;
            self.frame.GetColorContexts(&mut contexts, &mut count).ok()?;
            contexts.into_iter().flatten().find_map(|context| {
                if context.GetType().ok()? != WICColorContextProfile {
                    return None;
                }
                let mut length = 0;
                // (asked with no room for the bytes it gives the length, together with an error)
                let _ = context.GetProfileBytes(&mut [], &mut length);
                let mut bytes = vec![0; length as usize];
                context.GetProfileBytes(&mut bytes, &mut length).ok()?;
                Some(bytes)
            })
        }
    }

    /// The pixels as stored, made `width` x `height`, as RGBA.
    fn pixels(&self, (width, height): (u32, u32)) -> windows::core::Result<Vec<u8>> {
        // SAFETY: the buffer has the size that the stride and height ask for, and lives through the call.
        unsafe {
            let mut source: IWICBitmapSource = self.frame.cast()?;
            if (width, height) != self.size {
                // Directly on the frame: a JPEG is then decoded at a half, a quarter or an eighth of its size.
                let scaler = self.factory.CreateBitmapScaler()?;
                scaler.Initialize(&source, width, height, WICBitmapInterpolationModeFant)?;
                source = scaler.cast()?;
            }
            let converter = self.factory.CreateFormatConverter()?;
            let format = &GUID_WICPixelFormat32bppRGBA;
            converter.Initialize(&source, format, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            let stride = width * 4;
            let mut pixels = vec![0; stride as usize * height as usize];
            converter.CopyPixels(std::ptr::null(), stride, &mut pixels)?;
            Ok(pixels)
        }
    }
}

/// How the camera was held.
fn orientation(frame: &IWICBitmapFrameDecode) -> Option<Orientation> {
    // SAFETY: the variant is a live local, its type is checked before its value is read, and it is cleared by its drop.
    unsafe {
        let mut value = PROPVARIANT::default();
        frame.GetMetadataQueryReader().ok()?.GetMetadataByName(w!("System.Photo.Orientation"), &mut value).ok()?;
        let inner = &value.Anonymous.Anonymous;
        if inner.vt != VT_UI2 {
            return None;
        }
        Orientation::from_exif(u8::try_from(inner.Anonymous.uiVal).ok()?)
    }
}

/// Reads an image with Windows' own decoders: HEIC, AVIF and camera files, as far as their extensions are installed, and
/// everything Windows itself knows. `fit` as in [`crate::image::decode()`].
pub fn decode_with_system(path: &Path, fit: Option<(u32, u32)>) -> Result<Picture, String> {
    let image = SystemImage::open(path).map_err(|e| explain(&e, path))?;
    decode::check_size(image.size)?;
    let fixes = Fixes { orientation: image.orientation, profile: image.profile() };
    let (width, height) = decode::target_size(image.size, image.orientation, fit);
    let pixels = image.pixels((width, height)).map_err(|e| explain(&e, path))?;
    let pixels = image::RgbaImage::from_raw(width, height, pixels).ok_or("The image has an unexpected size")?;
    Ok(decode::finish(pixels.into(), image.size, &fixes, fit))
}

/// Whether Windows reads this file as an ordinary TIFF.
pub fn opens_as_tiff(path: &Path) -> bool {
    let format = || {
        let factory = IMAGING.with(Clone::clone)?;
        // SAFETY: the name lives through the call.
        unsafe { factory.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?.GetContainerFormat() }
    };
    format().is_ok_and(|format: windows::core::GUID| format == GUID_ContainerFormatTiff)
}

/// The upright size, from the start of the file.
pub fn dimensions_with_system(path: &Path) -> Option<(u32, u32)> {
    let image = SystemImage::open(path).ok()?;
    Some(decode::turned(image.size, image.orientation))
}

/// The system's font for a Chinese, Japanese or Korean character.
pub fn font_for(character: char) -> Option<PathBuf> {
    let name = match character {
        '\u{3040}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9F}' => "YuGothM.ttc",
        '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{A960}'..='\u{A97F}' | '\u{AC00}'..='\u{D7FF}' => "malgun.ttf",
        '\u{2E80}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{FE30}'..='\u{FE4F}' | '\u{FF00}'..='\u{FFEF}' => "msyh.ttc",
        _ => return None,
    };
    let windows = std::env::var_os("SystemRoot")?;
    Some(Path::new(&windows).join("Fonts").join(name))
}

/// Whether a file's content is on this computer. False for one that OneDrive and the like would download first.
pub fn is_local(path: &Path) -> bool {
    // SAFETY: the name lives through the call.
    let attributes = unsafe { GetFileAttributesW(&HSTRING::from(path)) };
    let away = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_OFFLINE;
    attributes != INVALID_FILE_ATTRIBUTES && attributes & away.0 == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_elsewhere_is_not_local() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        std::fs::write(&path, "x").unwrap();
        assert!(is_local(&path));
        // (the one of the three marks that a program may set)
        // SAFETY: the name lives through the call.
        unsafe { windows::Win32::Storage::FileSystem::SetFileAttributesW(&HSTRING::from(&*path), FILE_ATTRIBUTE_OFFLINE).unwrap() };
        assert!(!is_local(&path));
        assert!(!is_local(&dir.path().join("missing")));
    }

    #[test]
    fn the_screen_stays_on_only_while_asked() {
        // (each call returns what was set before)
        // SAFETY: takes no pointers.
        let set_before = || unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        keep_display_awake(true);
        assert_ne!(set_before().0 & ES_DISPLAY_REQUIRED.0, 0);
        keep_display_awake(true);
        keep_display_awake(false);
        assert_eq!(set_before().0 & ES_DISPLAY_REQUIRED.0, 0);
    }
}
