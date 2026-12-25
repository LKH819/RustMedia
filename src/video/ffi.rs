//! mpv's C interface, loaded while running, and the only code that touches its pointers.
//!
//! The declarations follow `mpv/client.h`, client API version 2.

use std::ffi::{CStr, CString, c_char, c_double, c_int, c_ulong, c_void};
use std::path::Path;
use std::ptr;

const FORMAT_NONE: c_int = 0;
const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
const FORMAT_INT64: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;
const FORMAT_NODE: c_int = 6;
const FORMAT_NODE_ARRAY: c_int = 7;
const FORMAT_NODE_MAP: c_int = 8;

const EVENT_NONE: c_int = 0;
const EVENT_SHUTDOWN: c_int = 1;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_PROPERTY_CHANGE: c_int = 22;

const END_FILE_REASON_ERROR: c_int = 4;

/// The client API's major version this file is written for.
const API_MAJOR: c_ulong = 2;

#[repr(C)]
struct RawHandle {
    _private: [u8; 0],
}

#[repr(C)]
struct RawEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct RawProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct RawEndFile {
    reason: c_int,
    error: c_int,
    playlist_entry_id: i64,
    playlist_insert_id: i64,
    playlist_insert_num_entries: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
union RawValue {
    string: *mut c_char,
    flag: c_int,
    int64: i64,
    double: c_double,
    list: *mut RawList,
}

#[repr(C)]
struct RawNode {
    value: RawValue,
    format: c_int,
}

#[repr(C)]
struct RawList {
    num: c_int,
    values: *mut RawNode,
    keys: *mut *mut c_char,
}

/// Declares the function table and how to fill it, so a name is written once.
macro_rules! functions {
    ($($field:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        /// The functions of a loaded mpv library.
        struct Functions {
            $($field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        impl Functions {
            /// Looks every function up by its name, `mpv_` and the field's.
            fn find(library: &libloading::Library) -> Result<Functions, String> {
                Ok(Functions {
                    $($field: {
                        let name = concat!("mpv_", stringify!($field));
                        // SAFETY: the types above are the ones client.h declares for this name.
                        *unsafe { library.get(name.as_bytes()) }.map_err(|_| format!("the video engine has no {name}"))?
                    },)*
                })
            }
        }
    };
}

functions! {
    client_api_version: fn() -> c_ulong;
    error_string: fn(c_int) -> *const c_char;
    create: fn() -> *mut RawHandle;
    initialize: fn(*mut RawHandle) -> c_int;
    terminate_destroy: fn(*mut RawHandle);
    set_option_string: fn(*mut RawHandle, *const c_char, *const c_char) -> c_int;
    command_ret: fn(*mut RawHandle, *const *const c_char, *mut RawNode) -> c_int;
    free_node_contents: fn(*mut RawNode);
    observe_property: fn(*mut RawHandle, u64, *const c_char, c_int) -> c_int;
    wait_event: fn(*mut RawHandle, c_double) -> *mut RawEvent;
    wakeup: fn(*mut RawHandle);
}

/// A property's value, copied out of mpv.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// mpv has no value now, such as the length of nothing.
    None,
    Flag(bool),
    Int(i64),
    Double(f64),
    Text(String),
    List(Vec<Value>),
    Map(Vec<(String, Value)>),
}

impl Value {
    /// The entry of a map.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, value)| value),
            _ => None,
        }
    }

    /// The text of a text value.
    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The number of a whole-number value.
    pub fn int(&self) -> Option<i64> {
        match self {
            Value::Int(number) => Some(*number),
            _ => None,
        }
    }

    /// Whether this is a flag that is set.
    pub fn is_set(&self) -> bool {
        *self == Value::Flag(true)
    }
}

/// The type a property is asked for in.
#[derive(Clone, Copy, Debug)]
pub enum Format {
    Flag,
    Double,
    Text,
    Node,
}

/// Something mpv reports.
#[derive(Debug)]
pub enum Event {
    /// Nothing is waiting.
    None,
    /// mpv is quitting.
    Shutdown,
    /// The file is open and its tracks are known.
    FileLoaded,
    /// A file could not be played, with its playlist entry and the reason.
    Failed { entry: i64, reason: String },
    /// An observed property changed.
    Property { id: u64, value: Value },
    /// Anything this program does not use.
    Other,
}

/// Text mpv owns, copied.
///
/// # Safety
/// `text` is null or a NUL-terminated string.
unsafe fn copy_text(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the caller's promise.
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

/// A value of mpv's, copied with everything in it.
///
/// # Safety
/// `node` is one mpv filled in and has not freed.
unsafe fn copy_node(node: &RawNode) -> Value {
    // SAFETY: `format` says which member of the union is set, and a list has `num` entries.
    unsafe {
        match node.format {
            FORMAT_STRING => Value::Text(copy_text(node.value.string)),
            FORMAT_FLAG => Value::Flag(node.value.flag != 0),
            FORMAT_INT64 => Value::Int(node.value.int64),
            FORMAT_DOUBLE => Value::Double(node.value.double),
            FORMAT_NODE_ARRAY | FORMAT_NODE_MAP if !node.value.list.is_null() => {
                let list = &*node.value.list;
                let values = (0..list.num.max(0) as usize).map(|i| (i, copy_node(&*list.values.add(i))));
                if node.format == FORMAT_NODE_ARRAY {
                    Value::List(values.map(|(_, value)| value).collect())
                } else {
                    Value::Map(values.map(|(i, value)| (copy_text(*list.keys.add(i)), value)).collect())
                }
            }
            _ => Value::None,
        }
    }
}

/// Text for mpv. A NUL inside it cannot be passed on.
fn c_text(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| "the name has a zero byte in it".to_string())
}

/// A running mpv. Copies are the same mpv.
#[derive(Clone, Copy)]
pub struct Mpv {
    functions: &'static Functions,
    handle: *mut RawHandle,
}

// SAFETY: client.h: "the client API is generally fully thread-safe". What must not happen on the wrong thread is blocking
// (see `Player`), which is about responsiveness and deadlocks, not memory.
unsafe impl Send for Mpv {}
unsafe impl Sync for Mpv {}

impl Mpv {
    /// Loads the library at `path`, a full path, and makes an mpv that is not initialized yet.
    pub fn load(path: &Path) -> Result<Mpv, String> {
        // SAFETY: loading runs the library's own start-up code; the path is ours, never searched for.
        let library = unsafe { libloading::Library::new(path) }.map_err(|e| format!("the video engine could not be loaded: {e}"))?;
        let functions = Functions::find(&library)?;
        // Never unloaded: mpv has threads of its own that would lose their code.
        let functions: &'static Functions = Box::leak(Box::new(functions));
        std::mem::forget(library);
        // SAFETY: no arguments; the result is checked.
        let handle = unsafe {
            let version = (functions.client_api_version)();
            if version >> 16 != API_MAJOR {
                return Err(format!("the video engine has version {}.{}, not {API_MAJOR}", version >> 16, version & 0xffff));
            }
            (functions.create)()
        };
        if handle.is_null() {
            return Err("the video engine did not start".into());
        }
        Ok(Mpv { functions, handle })
    }

    /// An mpv result as ours: negative numbers are errors.
    fn check(&self, code: c_int) -> Result<(), String> {
        if code >= 0 { Ok(()) } else { Err(self.error_text(code)) }
    }

    /// mpv's words for an error code.
    fn error_text(&self, code: c_int) -> String {
        // SAFETY: returns a constant string for any number.
        unsafe { copy_text((self.functions.error_string)(code)) }
    }

    /// Sets an option, before `initialize`.
    pub fn option(&self, name: &str, value: &str) -> Result<(), String> {
        let (c_name, c_value) = (c_text(name)?, c_text(value)?);
        // SAFETY: both strings outlive the call.
        let code = unsafe { (self.functions.set_option_string)(self.handle, c_name.as_ptr(), c_value.as_ptr()) };
        self.check(code).map_err(|e| format!("option {name}: {e}"))
    }

    /// Starts mpv with the options set so far.
    pub fn initialize(&self) -> Result<(), String> {
        // SAFETY: the handle is alive.
        self.check(unsafe { (self.functions.initialize)(self.handle) })
    }

    /// Runs a command, waits for it, and returns its result.
    pub fn command(&self, args: &[&str]) -> Result<Value, String> {
        let texts = args.iter().map(|arg| c_text(arg)).collect::<Result<Vec<_>, _>>()?;
        let mut pointers: Vec<*const c_char> = texts.iter().map(|text| text.as_ptr()).collect();
        pointers.push(ptr::null());
        let mut node = RawNode { value: RawValue { int64: 0 }, format: FORMAT_NONE };
        // SAFETY: the list ends with a null, the strings outlive the call, and the result is freed once, after copying.
        unsafe {
            self.check((self.functions.command_ret)(self.handle, pointers.as_ptr(), &mut node))?;
            let value = copy_node(&node);
            (self.functions.free_node_contents)(&mut node);
            Ok(value)
        }
    }

    /// Asks for an event with `id` now and whenever the property changes.
    pub fn observe(&self, id: u64, name: &str, format: Format) -> Result<(), String> {
        let c_name = c_text(name)?;
        let format = match format {
            Format::Flag => FORMAT_FLAG,
            Format::Double => FORMAT_DOUBLE,
            Format::Text => FORMAT_STRING,
            Format::Node => FORMAT_NODE,
        };
        // SAFETY: the name outlives the call.
        let code = unsafe { (self.functions.observe_property)(self.handle, id, c_name.as_ptr(), format) };
        self.check(code).map_err(|e| format!("property {name}: {e}"))
    }

    /// Waits for the next event, or for [`Mpv::wake`]. One thread only.
    pub fn wait(&self) -> Event {
        // SAFETY: the event and its data are valid until the next call, and everything is copied out before that.
        unsafe {
            let event = &*(self.functions.wait_event)(self.handle, -1.0);
            match event.event_id {
                EVENT_NONE => Event::None,
                EVENT_SHUTDOWN => Event::Shutdown,
                EVENT_FILE_LOADED => Event::FileLoaded,
                EVENT_END_FILE => {
                    let end = &*event.data.cast::<RawEndFile>();
                    if end.reason != END_FILE_REASON_ERROR {
                        return Event::Other;
                    }
                    Event::Failed { entry: end.playlist_entry_id, reason: self.error_text(end.error) }
                }
                EVENT_PROPERTY_CHANGE => {
                    let property = &*event.data.cast::<RawProperty>();
                    let value = match property.format {
                        FORMAT_FLAG => Value::Flag(*property.data.cast::<c_int>() != 0),
                        FORMAT_DOUBLE => Value::Double(*property.data.cast::<c_double>()),
                        FORMAT_STRING => Value::Text(copy_text(*property.data.cast::<*const c_char>())),
                        FORMAT_NODE => copy_node(&*property.data.cast::<RawNode>()),
                        _ => Value::None,
                    };
                    Event::Property { id: event.reply_userdata, value }
                }
                _ => Event::Other,
            }
        }
    }

    /// Makes [`Mpv::wait`] return. Any thread may call it, and it does not block.
    pub fn wake(&self) {
        // SAFETY: the handle is alive: only `destroy` ends it.
        unsafe { (self.functions.wakeup)(self.handle) }
    }

    /// Ends mpv. No copy may be used afterwards, which is why this is unsafe to call.
    ///
    /// # Safety
    /// This is the last use of this mpv in any thread, and nothing draws with it any more.
    pub unsafe fn destroy(self) {
        // SAFETY: the caller's promise.
        unsafe { (self.functions.terminate_destroy)(self.handle) }
    }
}
