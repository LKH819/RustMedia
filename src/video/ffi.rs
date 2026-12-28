//! mpv's C interface, loaded while running, and the only code that touches its pointers.
//!
//! The declarations follow `mpv/client.h`, `render.h`, `render_d3d11.h` and `render_gl.h`, client API version 2.

use std::ffi::{CStr, CString, c_char, c_double, c_int, c_ulong, c_void};
use std::path::Path;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::gpu::VideoTarget;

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
const EVENT_START_FILE: c_int = 6;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_PLAYBACK_RESTART: c_int = 21;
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
    render_context_create: fn(*mut *mut RawRender, *mut RawHandle, *mut RawParam) -> c_int;
    render_context_set_update_callback: fn(*mut RawRender, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
    render_context_update: fn(*mut RawRender) -> u64;
    render_context_render: fn(*mut RawRender, *mut RawParam) -> c_int;
    render_context_report_swap: fn(*mut RawRender);
    render_context_free: fn(*mut RawRender);
}

/// A property's value, copied out of mpv.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    /// mpv has no value now, such as the length of nothing.
    #[default]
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
    /// mpv begins opening the file with this playlist entry.
    Opening { entry: i64 },
    /// The file is open and its tracks are known.
    FileLoaded,
    /// Playback started, or went on after a jump: the picture is the open file's now.
    Playing,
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
                // (mpv_event_start_file is the entry's number and nothing else)
                EVENT_START_FILE => Event::Opening { entry: *event.data.cast::<i64>() },
                EVENT_FILE_LOADED => Event::FileLoaded,
                EVENT_PLAYBACK_RESTART => Event::Playing,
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

const RENDER_PARAM_API_TYPE: c_int = 1;
#[cfg(target_os = "macos")]
const RENDER_PARAM_FLIP_Y: c_int = 4;
const RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
const RENDER_UPDATE_FRAME: u64 = 1;

#[repr(C)]
struct RawRender {
    _private: [u8; 0],
}

#[repr(C)]
struct RawParam {
    kind: c_int,
    data: *mut c_void,
}

/// How mpv draws on Direct3D 11.
#[cfg(windows)]
mod system {
    use super::*;

    pub const API: &CStr = c"d3d11";
    pub const PARAM_INIT: c_int = 21;
    pub const PARAM_TARGET: c_int = 22;

    /// Both of render_d3d11.h's structures: one pointer, the device or the texture.
    #[repr(C)]
    pub struct Raw {
        object: *mut c_void,
    }

    pub fn init(target: &VideoTarget) -> Raw {
        let VideoTarget::D3d11 { device, .. } = *target;
        Raw { object: device }
    }

    pub fn surface(target: &VideoTarget) -> Raw {
        let VideoTarget::D3d11 { texture, .. } = *target;
        Raw { object: texture }
    }
}

/// How mpv draws on OpenGL.
#[cfg(target_os = "macos")]
mod system {
    use super::*;

    pub const API: &CStr = c"opengl";
    pub const PARAM_INIT: c_int = 2;
    pub const PARAM_TARGET: c_int = 3;

    /// `mpv_opengl_init_params`: how mpv finds OpenGL's functions.
    #[repr(C)]
    pub struct RawInit {
        address: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
        context: *mut c_void,
    }

    /// `mpv_opengl_fbo`.
    #[repr(C)]
    pub struct RawSurface {
        framebuffer: c_int,
        width: c_int,
        height: c_int,
        /// 0: mpv finds out by itself.
        format: c_int,
    }

    pub fn init(_: &VideoTarget) -> RawInit {
        RawInit { address: crate::gpu::opengl::address, context: ptr::null_mut() }
    }

    pub fn surface(target: &VideoTarget) -> RawSurface {
        let VideoTarget::OpenGl { framebuffer, size: (width, height) } = *target;
        RawSurface { framebuffer, width, height, format: 0 }
    }
}

/// The end of a parameter list.
const LAST_PARAM: RawParam = RawParam { kind: 0, data: ptr::null_mut() };

/// What mpv's update callback needs.
struct OnUpdate {
    pending: AtomicBool,
    wake: Arc<dyn Fn() + Send + Sync>,
}

/// Called by mpv, from any thread, when there is a new frame. It must not call mpv.
unsafe extern "C" fn on_update(context: *mut c_void) {
    // SAFETY: `RenderContext` keeps the box alive for as long as this callback is set.
    let on_update = unsafe { &*context.cast::<OnUpdate>() };
    on_update.pending.store(true, Ordering::Release);
    (on_update.wake)();
}

/// mpv's drawing side, on one graphics device. Used on the window's thread only.
pub struct RenderContext {
    mpv: Mpv,
    raw: *mut RawRender,
    on_update: Box<OnUpdate>,
}

impl RenderContext {
    /// Prepares mpv to draw on the target's device. Needed before the first file is opened. `wake` is called when there is
    /// a new frame.
    pub fn new(mpv: Mpv, target: &VideoTarget, wake: Arc<dyn Fn() + Send + Sync>) -> Result<RenderContext, String> {
        let on_update_data = Box::new(OnUpdate { pending: AtomicBool::new(false), wake });
        let mut init = system::init(target);
        let mut params = [
            RawParam { kind: RENDER_PARAM_API_TYPE, data: system::API.as_ptr().cast_mut().cast() },
            RawParam { kind: system::PARAM_INIT, data: (&raw mut init).cast() },
            LAST_PARAM,
        ];
        let mut raw = ptr::null_mut();
        // SAFETY: the parameters outlive the call. mpv keeps its own reference to a Direct3D device, and an OpenGL context is current.
        unsafe {
            mpv.check((mpv.functions.render_context_create)(&mut raw, mpv.handle, params.as_mut_ptr()))
                .map_err(|e| format!("the video engine cannot draw here: {e}"))?;
            let data = (&raw const *on_update_data).cast_mut().cast();
            (mpv.functions.render_context_set_update_callback)(raw, Some(on_update), data);
        }
        Ok(RenderContext { mpv, raw, on_update: on_update_data })
    }

    /// Whether a frame waits to be drawn that was not there at the last call.
    pub fn frame_ready(&self) -> bool {
        // SAFETY: the context is alive.
        self.on_update.pending.swap(false, Ordering::AcqRel)
            && unsafe { (self.mpv.functions.render_context_update)(self.raw) } & RENDER_UPDATE_FRAME != 0
    }

    /// Draws the newest frame over the whole target. Does not wait for the frame's time: `video-timing-offset` is 0, so mpv
    /// announces a frame when it is due.
    pub fn render(&self, target: &VideoTarget) -> Result<(), String> {
        let mut surface = system::surface(target);
        let mut block: c_int = 0;
        // (OpenGL counts a frame's rows from the bottom)
        #[cfg(target_os = "macos")]
        let mut flip: c_int = 1;
        let mut params = [
            RawParam { kind: system::PARAM_TARGET, data: (&raw mut surface).cast() },
            #[cfg(target_os = "macos")]
            RawParam { kind: RENDER_PARAM_FLIP_Y, data: (&raw mut flip).cast() },
            RawParam { kind: RENDER_PARAM_BLOCK_FOR_TARGET_TIME, data: (&raw mut block).cast() },
            LAST_PARAM,
        ];
        // SAFETY: the parameters and the texture outlive the call, and mpv keeps no reference to the texture.
        self.mpv.check(unsafe { (self.mpv.functions.render_context_render)(self.raw, params.as_mut_ptr()) })
    }

    /// Tells mpv that the frame it drew is on screen now, which helps its timing.
    pub fn swapped(&self) {
        // SAFETY: the context is alive.
        unsafe { (self.mpv.functions.render_context_report_swap)(self.raw) }
    }
}

impl Drop for RenderContext {
    fn drop(&mut self) {
        // SAFETY: the callback is taken away first, so its data can go with `self`.
        unsafe {
            (self.mpv.functions.render_context_set_update_callback)(self.raw, None, ptr::null_mut());
            (self.mpv.functions.render_context_free)(self.raw);
        }
    }
}
