//! What Windows has to know before RustMedia can be a default app: which files it opens, and how it is started for them.
//!
//! The installer is made with Velopack (see `scripts/package.ps1`). It starts the program at each step, and the program then does
//! its part, without a window, and ends. A portable copy has no installer: it enters itself when the person asks for the page with
//! the default apps, and never before.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW,
    RegOpenKeyExW, RegQueryInfoKeyW, RegSetKeyValueW,
};
use windows::Win32::UI::Shell::{
    SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, SetCurrentProcessExplicitAppUserModelID, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, w};

use crate::media::{MediaKind, extensions};

/// Velopack's name for the program, also in `scripts/package.ps1`. Its folder is called so.
pub(super) const PACKAGE: &str = "RustMediaPlayer";
/// What the list of default apps calls it.
const NAME: &str = "RustMedia";
/// The program's own key: what it can open. `RegisteredApplications` points here.
const ABILITIES: &str = r"Software\RustMedia\Capabilities";
const OWN: &str = r"Software\RustMedia";
const REGISTERED: &str = r"Software\RegisteredApplications";
const CLASSES: &str = r"Software\Classes";

/// Does what the installer started this process for. The answer is the exit code, or `None` in a normal start.
pub fn installer_step() -> Option<u8> {
    let step = std::env::args_os().nth(1)?;
    let result = match step.to_str()?.strip_prefix("--veloapp-")? {
        // (a portable copy is updated too, and is only entered if it was before)
        "updated" if origin() == Origin::Portable && !is_registered(HKEY_CURRENT_USER) => Ok(()),
        "install" | "updated" => std::env::current_exe().and_then(|program| register(HKEY_CURRENT_USER, &program)),
        "uninstall" => {
            forget_files(super::settings_file(), super::cache_folder());
            unregister(HKEY_CURRENT_USER)
        }
        // (the old version, before it is replaced: the new one says what is different)
        _ => return Some(0),
    };
    file_types_changed();
    // (the installer says so when a step failed)
    Some(result.is_err().into())
}

/// Where this copy of the program came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    /// The installer put it here, and entered it into Windows' list of default apps.
    Installed,
    /// It was unpacked from the zip, and is not in that list unless it was asked to be.
    Portable,
    /// It was built here, or copied without the rest. It may be gone or replaced at any time, so it is never entered.
    Loose,
}

fn origin() -> Origin {
    static ORIGIN: OnceLock<Origin> = OnceLock::new();
    *ORIGIN.get_or_init(|| std::env::current_exe().map_or(Origin::Loose, |program| origin_of(&program)))
}

/// Velopack puts the program into a folder `current`, its own one beside it, and a mark there when it was only unpacked.
fn origin_of(program: &Path) -> Origin {
    let Some(folder) = program.parent().filter(|folder| folder.file_name().is_some_and(|name| name == "current")) else {
        return Origin::Loose;
    };
    if !folder.with_file_name("Update.exe").is_file() {
        Origin::Loose
    } else if folder.with_file_name(".portable").exists() {
        Origin::Portable
    } else {
        Origin::Installed
    }
}

/// Whether [`choose_default_apps`] works for this copy.
pub fn can_be_default() -> bool {
    origin() != Origin::Loose
}

/// Tells Explorer to read the file types again.
fn file_types_changed() {
    // SAFETY: no pointers.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// Gives the windows the name that the Start menu entry has, so that they share its button in the taskbar.
pub fn join_taskbar_button() {
    if origin() == Origin::Installed {
        // SAFETY: the text lives through the call.
        let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(format!("velopack.{PACKAGE}"))) };
    }
}

/// Opens Windows' page for choosing what RustMedia opens. Only the person can choose there.
pub fn choose_default_apps() {
    // (starting the settings app takes a while)
    std::thread::spawn(|| {
        // The page only knows programs that are entered. A portable copy enters itself again each time: its folder may have moved,
        // and what was chosen before then works again.
        if origin() == Origin::Portable {
            if let Err(error) = std::env::current_exe().and_then(|program| register(HKEY_CURRENT_USER, &program)) {
                super::report(&format!("RustMedia could not be added to Windows' list of default apps: {error}"));
                return;
            }
            file_types_changed();
        }
        let page = HSTRING::from(format!("ms-settings:defaultapps?registeredAppUser={NAME}"));
        // SAFETY: the texts live through the calls, and COM is this thread's own.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            ShellExecuteW(None, w!("open"), &page, None, None, SW_SHOWNORMAL);
        }
    });
}

/// Every file type to register, and what Windows calls it: `("jpg", "JPG image")`.
fn types() -> impl Iterator<Item = (&'static str, String)> {
    let named = |kind, word: &'static str| extensions(kind).iter().map(move |e| (*e, format!("{} {word}", e.to_uppercase())));
    named(MediaKind::Image, "image").chain(named(MediaKind::Video, "video"))
}

/// The name of our entry for a file type. It has no `.` at its start, so it cannot be another program's.
fn class(extension: &str) -> String {
    format!("{NAME}.{extension}")
}

/// Enters everything below `root`, which is the person's own part of the registry.
fn register(root: HKEY, program: &Path) -> io::Result<()> {
    let command = quoted(program);
    let icon = with(program, ",-1");
    for (extension, name) in types() {
        let class = class(extension);
        let key = format!(r"{CLASSES}\{class}");
        set(root, &key, "", &name)?;
        set(root, &format!(r"{key}\DefaultIcon"), "", &icon)?;
        set(root, &format!(r"{key}\shell\open\command"), "", &command)?;
        // (this key belongs to every program that opens such files: each has one value in it)
        set(root, &format!(r"{CLASSES}\.{extension}\OpenWithProgids"), &class, "")?;
        set(root, &format!(r"{ABILITIES}\FileAssociations"), &format!(".{extension}"), &class)?;
    }
    set(root, ABILITIES, "ApplicationName", NAME)?;
    set(root, ABILITIES, "ApplicationDescription", "A small, fast viewer for images and videos")?;
    set(root, ABILITIES, "ApplicationIcon", &icon)?;
    // The last one: from now on Windows offers it.
    set(root, REGISTERED, NAME, ABILITIES)
}

/// Whether this very copy is entered: another one may be, and stays.
fn is_registered(root: HKEY) -> bool {
    let command = std::env::current_exe().map(|program| quoted(&program));
    let entered = get(root, &format!(r"{CLASSES}\{}\shell\open\command", class("jpg")), "");
    command.is_ok_and(|command| entered.is_some_and(|entered| entered == command))
}

/// Removes what [`register`] entered, and nothing else. Goes on after an error, and returns the first one.
fn unregister(root: HKEY) -> io::Result<()> {
    let mut results = vec![remove_value(root, REGISTERED, NAME)];
    for (extension, _) in types() {
        let class = class(extension);
        let shared = format!(r"{CLASSES}\.{extension}");
        results.push(remove_value(root, &format!(r"{shared}\OpenWithProgids"), &class));
        results.push(remove_if_empty(root, &format!(r"{shared}\OpenWithProgids")));
        results.push(remove_if_empty(root, &shared));
        results.push(remove(root, &format!(r"{CLASSES}\{class}")));
    }
    results.push(remove(root, ABILITIES));
    results.push(remove_if_empty(root, OWN));
    results.into_iter().collect()
}

/// Removes the settings and what mpv kept, but no file that is not ours.
fn forget_files(settings: Option<PathBuf>, cache: Option<PathBuf>) {
    if let Some(settings) = settings {
        let _ = std::fs::remove_file(&settings);
        // (a folder that is not empty stays)
        let _ = settings.parent().map(std::fs::remove_dir);
    }
    if let Some(cache) = cache {
        let _ = std::fs::remove_dir_all(cache.join("shaders"));
        let _ = std::fs::remove_dir(cache);
    }
}

/// How the program is started for a file.
fn quoted(program: &Path) -> OsString {
    let mut command = OsString::from("\"");
    command.push(program);
    command.push("\" \"%1\"");
    command
}

fn with(path: &Path, end: &str) -> OsString {
    let mut path = path.as_os_str().to_owned();
    path.push(end);
    path
}

fn done(code: WIN32_ERROR) -> io::Result<()> {
    if code.is_ok() { Ok(()) } else { Err(io::Error::from_raw_os_error(code.0 as i32)) }
}

/// The same, for a removal: what is not there needs none.
fn gone(code: WIN32_ERROR) -> io::Result<()> {
    if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND { Ok(()) } else { done(code) }
}

/// Sets a text, and makes the key when there is none. The value without a name is the key's own.
fn set(root: HKEY, key: &str, name: &str, value: impl AsRef<std::ffi::OsStr>) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let value: Vec<u16> = value.as_ref().encode_wide().chain([0]).collect();
    let bytes = size_of_val(value.as_slice()) as u32;
    // SAFETY: the texts live through the call, and the size is the value's, with its end.
    done(unsafe { RegSetKeyValueW(root, &HSTRING::from(key), &HSTRING::from(name), REG_SZ.0, Some(value.as_ptr().cast()), bytes) })
}

/// A text. `None` if there is none.
fn get(root: HKEY, key: &str, name: &str) -> Option<OsString> {
    use std::os::windows::ffi::OsStringExt;
    // (a command is a path, and those have 32,767 characters at most)
    let mut text = vec![0u16; 32_800];
    let mut bytes = size_of_val(text.as_slice()) as u32;
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    // SAFETY: the buffer is as large as is said, and the texts live through the call.
    let code = unsafe { RegGetValueW(root, &key, &name, RRF_RT_REG_SZ, None, Some(text.as_mut_ptr().cast()), Some(&mut bytes)) };
    code.is_ok().then(|| OsString::from_wide(&text[..(bytes as usize / 2).saturating_sub(1)]))
}

fn remove_value(root: HKEY, key: &str, name: &str) -> io::Result<()> {
    // SAFETY: the texts live through the call.
    gone(unsafe { RegDeleteKeyValueW(root, &HSTRING::from(key), &HSTRING::from(name)) })
}

/// Removes a key with everything in it.
fn remove(root: HKEY, key: &str) -> io::Result<()> {
    // SAFETY: the text lives through the call.
    gone(unsafe { RegDeleteTreeW(root, &HSTRING::from(key)) })
}

/// Removes a key that has nothing in it. Others may use it too, so it stays when there is anything.
fn remove_if_empty(root: HKEY, key: &str) -> io::Result<()> {
    let name = HSTRING::from(key);
    let (mut opened, mut keys, mut values) = (HKEY::default(), 0, 0);
    // SAFETY: the pointers are to live locals, and the key is closed once.
    let found = unsafe {
        let code = RegOpenKeyExW(root, &name, None, KEY_READ, &mut opened);
        if code.is_err() {
            return gone(code);
        }
        let code = RegQueryInfoKeyW(opened, None, None, None, Some(&mut keys), None, None, Some(&mut values), None, None, None, None);
        let _ = RegCloseKey(opened);
        code
    };
    done(found)?;
    if keys == 0 && values == 0 { remove(root, key) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::{KEY_ALL_ACCESS, RegEnumKeyExW, RegEnumValueW, RegLoadAppKeyW};
    use windows::core::PWSTR;

    /// A registry of the test's own, in a file. The person's is never touched.
    struct Hive {
        root: HKEY,
        _dir: tempfile::TempDir,
    }

    impl Hive {
        fn new() -> Hive {
            let dir = tempfile::tempdir().unwrap();
            let file = HSTRING::from(dir.path().join("test.hive").as_path());
            let mut root = HKEY::default();
            // SAFETY: the text and the pointer live through the call.
            done(unsafe { RegLoadAppKeyW(&file, &mut root, KEY_ALL_ACCESS.0, 0, None) }).unwrap();
            assert_ne!(root, HKEY_CURRENT_USER);
            Hive { root, _dir: dir }
        }

        fn get(&self, key: &str, name: &str) -> Option<String> {
            super::get(self.root, key, name).map(|text| text.into_string().unwrap())
        }

        /// Every key and value there is.
        fn all(&self) -> Vec<String> {
            fn walk(key: HKEY, path: &str, found: &mut Vec<String>) {
                for index in 0.. {
                    let (mut name, mut length) = ([0u16; 512], 512);
                    // SAFETY: the buffer is as large as is said.
                    if unsafe { RegEnumValueW(key, index, Some(PWSTR(name.as_mut_ptr())), &mut length, None, None, None, None) }.is_err() {
                        break;
                    }
                    found.push(format!("{path} = {}", String::from_utf16_lossy(&name[..length as usize])));
                }
                for index in 0.. {
                    let (mut name, mut length) = ([0u16; 512], 512);
                    // SAFETY: as above, and the key is closed once.
                    unsafe {
                        if RegEnumKeyExW(key, index, Some(PWSTR(name.as_mut_ptr())), &mut length, None, None, None, None).is_err() {
                            break;
                        }
                        let path = format!(r"{path}\{}", String::from_utf16_lossy(&name[..length as usize]));
                        let mut inner = HKEY::default();
                        done(RegOpenKeyExW(key, PWSTR(name.as_mut_ptr()), None, KEY_READ, &mut inner)).unwrap();
                        found.push(path.clone());
                        walk(inner, &path, found);
                        let _ = RegCloseKey(inner);
                    }
                }
            }
            let mut found = Vec::new();
            walk(self.root, "", &mut found);
            found
        }
    }

    impl Drop for Hive {
        fn drop(&mut self) {
            // SAFETY: closed once.
            let _ = unsafe { RegCloseKey(self.root) };
        }
    }

    #[test]
    fn every_type_is_registered_with_the_program_that_opens_it() {
        let hive = Hive::new();
        let program = Path::new(r"C:\Users\Zoë Müller\AppData\Local\RustMediaPlayer\current\rustmedia.exe");
        register(hive.root, program).unwrap();
        for extension in extensions(MediaKind::Image).iter().chain(extensions(MediaKind::Video)) {
            let class = hive.get(&format!(r"{ABILITIES}\FileAssociations"), &format!(".{extension}")).expect(extension);
            let command = hive.get(&format!(r"Software\Classes\{class}\shell\open\command"), "");
            assert_eq!(command.unwrap(), format!("\"{}\" \"%1\"", program.display()), "{extension}");
            assert_eq!(hive.get(&format!(r"Software\Classes\.{extension}\OpenWithProgids"), &class).as_deref(), Some(""), "{extension}");
            assert!(hive.get(&format!(r"Software\Classes\{class}\DefaultIcon"), "").unwrap().ends_with("rustmedia.exe,-1"));
        }
        assert_eq!(hive.get(r"Software\Classes\RustMedia.jpg", "").as_deref(), Some("JPG image"));
        assert_eq!(hive.get(r"Software\Classes\RustMedia.mkv", "").as_deref(), Some("MKV video"));
        assert_eq!(hive.get(REGISTERED, "RustMedia").as_deref(), Some(ABILITIES));
        assert_eq!(hive.get(ABILITIES, "ApplicationName").as_deref(), Some("RustMedia"));
        assert_eq!(hive.get(&format!(r"{ABILITIES}\FileAssociations"), ".ts"), None, ".ts is usually TypeScript");
        // An update registers again, perhaps from another place.
        register(hive.root, Path::new(r"D:\Apps\rustmedia.exe")).unwrap();
        assert_eq!(hive.get(r"Software\Classes\RustMedia.jpg\shell\open\command", "").as_deref(), Some("\"D:\\Apps\\rustmedia.exe\" \"%1\""));
    }

    #[test]
    fn removing_leaves_what_belongs_to_others() {
        let hive = Hive::new();
        // Another program's default and entry, in the keys that are shared, and one with a similar name.
        set(hive.root, r"Software\Classes\.jpg", "", "Other.Picture").unwrap();
        set(hive.root, r"Software\Classes\.mp4\OpenWithProgids", "Other.Film", "").unwrap();
        set(hive.root, r"Software\Classes\.png\ShellEx", "", "thumbnails").unwrap();
        set(hive.root, REGISTERED, "Other", r"Software\Other").unwrap();
        set(hive.root, r"Software\Classes\RustMedia.jpg2", "", "someone else's").unwrap();
        let before = hive.all();
        register(hive.root, Path::new(r"C:\rustmedia.exe")).unwrap();
        assert!(hive.all().len() > before.len());
        unregister(hive.root).unwrap();
        assert_eq!(hive.all(), before);
        assert_eq!(hive.get(r"Software\Classes\.jpg", "").as_deref(), Some("Other.Picture"));
        // There may be nothing left to remove.
        unregister(hive.root).unwrap();
        assert_eq!(hive.all(), before);
    }

    #[test]
    fn a_copy_knows_whether_it_is_entered() {
        let hive = Hive::new();
        assert!(!is_registered(hive.root));
        register(hive.root, Path::new(r"C:\another copy\rustmedia.exe")).unwrap();
        assert!(!is_registered(hive.root));
        register(hive.root, &std::env::current_exe().unwrap()).unwrap();
        assert!(is_registered(hive.root));
    }

    #[test]
    fn a_copy_knows_where_it_came_from() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("current").join("rustmedia.exe");
        std::fs::create_dir(program.parent().unwrap()).unwrap();
        assert_eq!(origin_of(&program), Origin::Loose);
        std::fs::write(dir.path().join("Update.exe"), "").unwrap();
        assert_eq!(origin_of(&program), Origin::Installed);
        assert_eq!(origin_of(&dir.path().join("release").join("rustmedia.exe")), Origin::Loose);
        std::fs::write(dir.path().join(".portable"), "").unwrap();
        assert_eq!(origin_of(&program), Origin::Portable);
        assert!(!can_be_default(), "the tests are never entered into the person's registry");
    }

    #[test]
    fn only_our_own_files_are_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let (settings, cache) = (dir.path().join("roaming").join("settings.toml"), dir.path().join("local"));
        let make = || {
            std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
            std::fs::create_dir_all(cache.join("shaders").join("a")).unwrap();
            std::fs::write(&settings, "").unwrap();
        };
        make();
        let theirs = cache.join("holiday.jpg");
        std::fs::write(&theirs, "").unwrap();
        forget_files(Some(settings.clone()), Some(cache.clone()));
        assert!(theirs.exists() && !cache.join("shaders").exists() && !settings.parent().unwrap().exists());
        std::fs::remove_file(theirs).unwrap();
        make();
        forget_files(Some(settings.clone()), Some(cache.clone()));
        assert!(!cache.exists());
        forget_files(Some(settings), Some(cache));
        forget_files(None, None);
    }
}
