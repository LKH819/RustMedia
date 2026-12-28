//! What a Mac program is asked for from outside its window: files that Finder opens with it, and the menu bar.
//!
//! winit passes on neither. A request is put into a list here, and [`connect`]'s function wakes the window's thread to take it.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObject, Sel};
use objc2::{ClassType, DeclaredClass, declare_class, msg_send_id, mutability, sel};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSEventPhase, NSEventType, NSMenu, NSMenuItem};
use objc2_foundation::{MainThreadMarker, NSArray, NSString, NSURL};

use crate::actions::Action;

/// Something that was asked for outside the window.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // (only a few exist at a time)
pub enum Request {
    /// Shows this file instead of what is shown now.
    Open(PathBuf),
    Do(Action),
}

static ASKED: Mutex<VecDeque<Request>> = Mutex::new(VecDeque::new());
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// The next request, if there is one.
pub fn asked() -> Option<Request> {
    ASKED.lock().unwrap_or_else(PoisonError::into_inner).pop_front()
}

fn ask(request: Request) {
    ASKED.lock().unwrap_or_else(PoisonError::into_inner).push_back(request);
    if let Some(wake) = WAKE.get() {
        wake();
    }
}

/// `application:openURLs:`. Of several files the first one is shown: there is one window, and the others are beside it as a rule.
unsafe extern "C" fn open_urls(_: *mut AnyObject, _: Sel, _: *mut AnyObject, urls: *mut NSArray<NSURL>) {
    // SAFETY: AppKit passes a list of addresses that lives through the call.
    let Some(urls) = (unsafe { urls.as_ref() }) else { return };
    // SAFETY: plain calls on live objects.
    let path = urls.iter().find_map(|url| unsafe { if url.isFileURL() { url.path() } else { None } });
    if let Some(path) = path {
        ask(Request::Open(PathBuf::from(path.to_string())));
    }
}

/// Has Finder's files come here. `wake` is called when there is something to take with [`asked`]. Call it once the event loop is
/// made, and before it runs.
pub fn connect(wake: impl Fn() + Send + Sync + 'static) {
    let _ = WAKE.set(Box::new(wake));
    let Some(main) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(main);
    // winit's delegate has to stay, because winit looks for it. It gets one method more.
    // SAFETY: the function has the arguments that the encoding says: an application and a list.
    unsafe {
        let Some(delegate) = app.delegate() else { return };
        let object: *const AnyObject = Retained::as_ptr(&delegate).cast();
        let class: *const AnyClass = (*object).class();
        let function: Imp = std::mem::transmute::<unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut NSArray<NSURL>), Imp>(open_urls);
        objc2::ffi::class_addMethod(class.cast_mut().cast(), sel!(application:openURLs:).as_ptr(), Some(function), c"v@:@@".as_ptr());
        // (AppKit asks a delegate what it can do only when it is set)
        app.setDelegate(None);
        app.setDelegate(Some(&delegate));
    }
}

declare_class!(
    /// What the menus call.
    struct Menus;

    unsafe impl ClassType for Menus {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "RustMediaMenus";
    }

    impl DeclaredClass for Menus {}

    unsafe impl Menus {
        #[method(settings:)]
        fn settings(&self, _: Option<&AnyObject>) {
            ask(Request::Do(Action::ToggleSettings));
        }

        #[method(closeWindow:)]
        fn close_window(&self, _: Option<&AnyObject>) {
            ask(Request::Do(Action::Close));
        }

        #[method(minimize:)]
        fn minimize(&self, _: Option<&AnyObject>) {
            ask(Request::Do(Action::Minimize));
        }

        #[method(fullscreen:)]
        fn fullscreen(&self, _: Option<&AnyObject>) {
            ask(Request::Do(Action::ToggleFullscreen));
        }
    }
);

/// Whether the scrolling that is handled right now goes on by itself, after the fingers have left the touchpad.
pub fn scroll_coasts() -> bool {
    let Some(event) = MainThreadMarker::new().and_then(|main| NSApplication::sharedApplication(main).currentEvent()) else { return false };
    // SAFETY: plain calls on a live object. Only an event of this type has the second one.
    unsafe { event.r#type() == NSEventType::ScrollWheel && event.momentumPhase() != NSEventPhase::None }
}

/// Fills the menu bar.
pub fn make_menu() {
    let Some(main) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(main);
    // SAFETY: a new object of a class without anything to set up.
    let menus: Retained<Menus> = unsafe { msg_send_id![main.alloc::<Menus>(), init] };
    let command = NSEventModifierFlags::NSEventModifierFlagCommand;
    let bar = NSMenu::new(main);
    let add = |menu: &NSMenu, title: &str, action: Sel, key: &str, held: NSEventModifierFlags, own: bool| {
        // SAFETY: the selectors are AppKit's own, or methods of `Menus`, and each takes the sender.
        unsafe {
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(main.alloc(), &NSString::from_str(title), Some(action), &NSString::from_str(key));
            item.setKeyEquivalentModifierMask(held);
            if own {
                item.setTarget(Some(&menus));
            }
            menu.addItem(&item);
        }
    };
    let submenu = |title: &str| {
        // SAFETY: plain calls on live objects.
        unsafe {
            let menu = NSMenu::initWithTitle(main.alloc(), &NSString::from_str(title));
            let item = NSMenuItem::new(main);
            item.setSubmenu(Some(&menu));
            bar.addItem(&item);
            menu
        }
    };
    let line = |menu: &NSMenu| menu.addItem(&NSMenuItem::separatorItem(main));

    let menu = submenu("RustMedia");
    add(&menu, "About RustMedia", sel!(orderFrontStandardAboutPanel:), "", command, false);
    line(&menu);
    add(&menu, "Settings…", sel!(settings:), ",", command, true);
    line(&menu);
    add(&menu, "Hide RustMedia", sel!(hide:), "h", command, false);
    add(&menu, "Hide Others", sel!(hideOtherApplications:), "h", command | NSEventModifierFlags::NSEventModifierFlagOption, false);
    add(&menu, "Show All", sel!(unhideAllApplications:), "", command, false);
    line(&menu);
    add(&menu, "Quit RustMedia", sel!(closeWindow:), "q", command, true);

    let menu = submenu("Window");
    add(&menu, "Minimize", sel!(minimize:), "m", command, true);
    add(&menu, "Full Screen", sel!(fullscreen:), "f", command | NSEventModifierFlags::NSEventModifierFlagControl, true);
    line(&menu);
    add(&menu, "Close", sel!(closeWindow:), "w", command, true);

    app.setMainMenu(Some(&bar));
    // A menu's items do not keep what they call. The menus are there as long as the program.
    std::mem::forget(menus);
}
