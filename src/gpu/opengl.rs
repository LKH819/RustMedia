//! The drawing layer on OpenGL, for the Mac. Apple calls OpenGL outdated, but it is all that mpv can draw with there.
//!
//! A frame is drawn into a framebuffer of our own, and [`Gpu::present`] copies it to the window. The window's own surface is not
//! there while the window is hidden, and the first frame is drawn before it shows.

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_float, c_int, c_uint, c_void};
use std::mem::{offset_of, size_of, size_of_val};
use std::ptr;
use std::ptr::NonNull;

use objc2::rc::{Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send, msg_send_id};
use objc2_app_kit::{NSColorSpace, NSScreen, NSView};
use objc2_foundation::MainThreadMarker;

use super::{ClipRect, Filter, Gpu, GpuError, TextureId, Vertex, VideoTarget, check_size};

/// One pair of shaders draws everything: pixels to clip space, then texture times colour, both premultiplied.
const VERTEX_SHADER: &CStr = c"#version 150
uniform vec2 size;
in vec2 pos; in vec2 uv; in vec4 color;
out vec2 at; out vec4 tint;
void main() {
    gl_Position = vec4(pos.x / size.x * 2.0 - 1.0, 1.0 - pos.y / size.y * 2.0, 0.0, 1.0);
    at = uv;
    tint = color;
}
";
const FRAGMENT_SHADER: &CStr = c"#version 150
uniform sampler2D picture;
in vec2 at; in vec4 tint;
out vec4 result;
void main() { result = texture(picture, at) * tint; }
";

/// OpenGL's own functions and numbers, as far as they are used here.
mod gl {
    use super::*;

    pub const COLOR_BUFFER_BIT: c_uint = 0x4000;
    pub const TRIANGLES: c_uint = 4;
    pub const ONE: c_uint = 1;
    pub const ONE_MINUS_SRC_ALPHA: c_uint = 0x0303;
    pub const FUNC_ADD: c_uint = 0x8006;
    pub const CULL_FACE: c_uint = 0x0B44;
    pub const DEPTH_TEST: c_uint = 0x0B71;
    pub const STENCIL_TEST: c_uint = 0x0B90;
    pub const BLEND: c_uint = 0x0BE2;
    pub const SCISSOR_TEST: c_uint = 0x0C11;
    pub const FRAMEBUFFER_SRGB: c_uint = 0x8DB9;
    pub const UNPACK_ROW_LENGTH: c_uint = 0x0CF2;
    pub const UNPACK_ALIGNMENT: c_uint = 0x0CF5;
    pub const PACK_ALIGNMENT: c_uint = 0x0D05;
    pub const MAX_TEXTURE_SIZE: c_uint = 0x0D33;
    pub const TEXTURE_2D: c_uint = 0x0DE1;
    pub const UNSIGNED_BYTE: c_uint = 0x1401;
    pub const UNSIGNED_INT: c_uint = 0x1405;
    pub const FLOAT: c_uint = 0x1406;
    pub const RGBA: c_uint = 0x1908;
    pub const RGBA8: c_int = 0x8058;
    pub const NEAREST: c_int = 0x2600;
    pub const LINEAR: c_int = 0x2601;
    pub const LINEAR_MIPMAP_LINEAR: c_int = 0x2703;
    pub const TEXTURE_MAG_FILTER: c_uint = 0x2800;
    pub const TEXTURE_MIN_FILTER: c_uint = 0x2801;
    pub const TEXTURE_WRAP_S: c_uint = 0x2802;
    pub const TEXTURE_WRAP_T: c_uint = 0x2803;
    pub const TEXTURE_MAX_LEVEL: c_uint = 0x813D;
    pub const CLAMP_TO_EDGE: c_int = 0x812F;
    pub const TEXTURE0: c_uint = 0x84C0;
    pub const ARRAY_BUFFER: c_uint = 0x8892;
    pub const ELEMENT_ARRAY_BUFFER: c_uint = 0x8893;
    pub const PIXEL_PACK_BUFFER: c_uint = 0x88EB;
    pub const PIXEL_UNPACK_BUFFER: c_uint = 0x88EC;
    pub const STREAM_DRAW: c_uint = 0x88E0;
    pub const FRAGMENT_SHADER: c_uint = 0x8B30;
    pub const VERTEX_SHADER: c_uint = 0x8B31;
    pub const COMPILE_STATUS: c_uint = 0x8B81;
    pub const LINK_STATUS: c_uint = 0x8B82;
    pub const READ_FRAMEBUFFER: c_uint = 0x8CA8;
    pub const DRAW_FRAMEBUFFER: c_uint = 0x8CA9;
    pub const FRAMEBUFFER_COMPLETE: c_uint = 0x8CD5;
    pub const COLOR_ATTACHMENT0: c_uint = 0x8CE0;
    pub const FRAMEBUFFER: c_uint = 0x8D40;

    #[link(name = "OpenGL", kind = "framework")]
    unsafe extern "C" {
        pub fn glActiveTexture(unit: c_uint);
        pub fn glAttachShader(program: c_uint, shader: c_uint);
        pub fn glBindAttribLocation(program: c_uint, index: c_uint, name: *const c_char);
        pub fn glBindBuffer(target: c_uint, buffer: c_uint);
        pub fn glBindFramebuffer(target: c_uint, framebuffer: c_uint);
        pub fn glBindSampler(unit: c_uint, sampler: c_uint);
        pub fn glBindTexture(target: c_uint, texture: c_uint);
        pub fn glBindVertexArray(array: c_uint);
        pub fn glBlendEquation(mode: c_uint);
        pub fn glBlendFunc(source: c_uint, destination: c_uint);
        pub fn glBlitFramebuffer(
            sx0: c_int,
            sy0: c_int,
            sx1: c_int,
            sy1: c_int,
            dx0: c_int,
            dy0: c_int,
            dx1: c_int,
            dy1: c_int,
            mask: c_uint,
            filter: c_uint,
        );
        pub fn glBufferData(target: c_uint, bytes: isize, data: *const c_void, usage: c_uint);
        pub fn glCheckFramebufferStatus(target: c_uint) -> c_uint;
        pub fn glClear(mask: c_uint);
        pub fn glClearColor(r: c_float, g: c_float, b: c_float, a: c_float);
        pub fn glColorMask(r: u8, g: u8, b: u8, a: u8);
        pub fn glCompileShader(shader: c_uint);
        pub fn glCreateProgram() -> c_uint;
        pub fn glCreateShader(kind: c_uint) -> c_uint;
        pub fn glDeleteBuffers(count: c_int, buffers: *const c_uint);
        pub fn glDeleteFramebuffers(count: c_int, framebuffers: *const c_uint);
        pub fn glDeleteProgram(program: c_uint);
        pub fn glDeleteSamplers(count: c_int, samplers: *const c_uint);
        pub fn glDeleteShader(shader: c_uint);
        pub fn glDeleteTextures(count: c_int, textures: *const c_uint);
        pub fn glDeleteVertexArrays(count: c_int, arrays: *const c_uint);
        pub fn glDisable(what: c_uint);
        pub fn glDrawElements(mode: c_uint, count: c_int, kind: c_uint, offset: *const c_void);
        pub fn glEnable(what: c_uint);
        pub fn glEnableVertexAttribArray(index: c_uint);
        pub fn glFramebufferTexture2D(target: c_uint, attachment: c_uint, kind: c_uint, texture: c_uint, level: c_int);
        pub fn glGenBuffers(count: c_int, buffers: *mut c_uint);
        pub fn glGenFramebuffers(count: c_int, framebuffers: *mut c_uint);
        pub fn glGenSamplers(count: c_int, samplers: *mut c_uint);
        pub fn glGenTextures(count: c_int, textures: *mut c_uint);
        pub fn glGenVertexArrays(count: c_int, arrays: *mut c_uint);
        pub fn glGenerateMipmap(target: c_uint);
        pub fn glGetError() -> c_uint;
        pub fn glGetIntegerv(what: c_uint, value: *mut c_int);
        pub fn glGetProgramiv(program: c_uint, what: c_uint, value: *mut c_int);
        pub fn glGetShaderInfoLog(shader: c_uint, room: c_int, length: *mut c_int, text: *mut c_char);
        pub fn glGetShaderiv(shader: c_uint, what: c_uint, value: *mut c_int);
        pub fn glGetUniformLocation(program: c_uint, name: *const c_char) -> c_int;
        pub fn glLinkProgram(program: c_uint);
        pub fn glPixelStorei(what: c_uint, value: c_int);
        pub fn glReadPixels(x: c_int, y: c_int, w: c_int, h: c_int, format: c_uint, kind: c_uint, pixels: *mut c_void);
        pub fn glSamplerParameteri(sampler: c_uint, what: c_uint, value: c_int);
        pub fn glScissor(x: c_int, y: c_int, w: c_int, h: c_int);
        pub fn glShaderSource(shader: c_uint, count: c_int, texts: *const *const c_char, lengths: *const c_int);
        pub fn glTexImage2D(
            target: c_uint,
            level: c_int,
            stored: c_int,
            w: c_int,
            h: c_int,
            border: c_int,
            format: c_uint,
            kind: c_uint,
            pixels: *const c_void,
        );
        pub fn glTexParameteri(target: c_uint, what: c_uint, value: c_int);
        pub fn glTexSubImage2D(
            target: c_uint,
            level: c_int,
            x: c_int,
            y: c_int,
            w: c_int,
            h: c_int,
            format: c_uint,
            kind: c_uint,
            pixels: *const c_void,
        );
        pub fn glUniform1i(place: c_int, value: c_int);
        pub fn glUniform2f(place: c_int, x: c_float, y: c_float);
        pub fn glUseProgram(program: c_uint);
        pub fn glVertexAttribPointer(index: c_uint, size: c_int, kind: c_uint, normalized: u8, stride: c_int, offset: *const c_void);
        pub fn glViewport(x: c_int, y: c_int, w: c_int, h: c_int);
    }
}

/// The address of one of OpenGL's functions, for mpv. The framework is linked, so all of them are in this process.
///
/// # Safety
/// `name` is a text that ends with a zero.
pub unsafe extern "C" fn address(_: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: the caller's promise.
    unsafe { libc::dlsym(libc::RTLD_DEFAULT, name) }
}

fn other(message: impl Into<String>) -> GpuError {
    GpuError::Other(message.into())
}

/// Compiles one of the shaders. A context is current.
fn compile(kind: c_uint, source: &CStr) -> Result<c_uint, GpuError> {
    // SAFETY: the source and the locals live through the calls.
    unsafe {
        let shader = gl::glCreateShader(kind);
        gl::glShaderSource(shader, 1, &source.as_ptr(), ptr::null());
        gl::glCompileShader(shader);
        let mut done = 0;
        gl::glGetShaderiv(shader, gl::COMPILE_STATUS, &mut done);
        if done == 0 {
            let mut text = [0 as c_char; 1024];
            gl::glGetShaderInfoLog(shader, text.len() as c_int, ptr::null_mut(), text.as_mut_ptr());
            let text = CStr::from_ptr(text.as_ptr()).to_string_lossy().into_owned();
            gl::glDeleteShader(shader);
            return Err(other(format!("compiling a shader: {text}")));
        }
        Ok(shader)
    }
}

/// An `NSOpenGLContext`.
struct Context(Retained<AnyObject>);

// SAFETY (in all of these): the object is alive and of that class, and the arguments are of the types that its header gives.
impl Context {
    fn enter(&self) {
        // (asking is much cheaper than changing it)
        let current: Option<Retained<AnyObject>> = unsafe { msg_send_id![class!(NSOpenGLContext), currentContext] };
        if current.is_none_or(|current| Retained::as_ptr(&current) != Retained::as_ptr(&self.0)) {
            let _: () = unsafe { msg_send![&self.0, makeCurrentContext] };
        }
    }

    fn leave() {
        let _: () = unsafe { msg_send![class!(NSOpenGLContext), clearCurrentContext] };
    }

    fn set_view(&self, view: &NSView, _: MainThreadMarker) {
        let _: () = unsafe { msg_send![&self.0, setView: view] };
    }

    /// Follows its view's size and screen.
    fn update(&self, _: MainThreadMarker) {
        let _: () = unsafe { msg_send![&self.0, update] };
    }

    /// Has [`Context::flush`] wait for the screen's refresh.
    fn wait_for_refresh(&self) {
        // (NSOpenGLContextParameterSwapInterval)
        let (parameter, value) = (222isize, 1i32);
        let _: () = unsafe { msg_send![&self.0, setValues: &raw const value, forParameter: parameter] };
    }

    fn flush(&self) {
        let _: () = unsafe { msg_send![&self.0, flushBuffer] };
    }
}

/// The context, and everything in it that does not depend on a window.
pub struct Kit {
    context: Context,
    max_side: u32,
    program: c_uint,
    size_place: c_int,
    linear: c_uint,
    nearest: c_uint,
}

// SAFETY: a context may be used by any thread, but by one at a time. `Kit::new` lets go of it before it hands the kit over.
unsafe impl Send for Kit {}

impl Kit {
    /// Makes the context. That takes longer than anything else at the start, so it is worth starting early.
    pub fn new() -> Result<Kit, GpuError> {
        let context = make_context()?;
        context.enter();
        let kit = Kit::on(context);
        Context::leave();
        kit
    }

    fn on(context: Context) -> Result<Kit, GpuError> {
        // SAFETY: the context is current, and every pointer is to a live local or a text that never goes.
        unsafe {
            let vertex = compile(gl::VERTEX_SHADER, VERTEX_SHADER)?;
            let fragment = compile(gl::FRAGMENT_SHADER, FRAGMENT_SHADER)?;
            let program = gl::glCreateProgram();
            gl::glAttachShader(program, vertex);
            gl::glAttachShader(program, fragment);
            for (index, name) in [c"pos", c"uv", c"color"].into_iter().enumerate() {
                gl::glBindAttribLocation(program, index as c_uint, name.as_ptr());
            }
            gl::glLinkProgram(program);
            gl::glDeleteShader(vertex);
            gl::glDeleteShader(fragment);
            let mut done = 0;
            gl::glGetProgramiv(program, gl::LINK_STATUS, &mut done);
            if done == 0 {
                return Err(other("the shaders do not fit together"));
            }
            gl::glUseProgram(program);
            gl::glUniform1i(gl::glGetUniformLocation(program, c"picture".as_ptr()), 0);
            // (only enlarging is sharp: shrinking without smoothing would shimmer)
            let sampler = |enlarged| {
                let mut sampler = 0;
                gl::glGenSamplers(1, &mut sampler);
                gl::glSamplerParameteri(sampler, gl::TEXTURE_MIN_FILTER, gl::LINEAR_MIPMAP_LINEAR);
                gl::glSamplerParameteri(sampler, gl::TEXTURE_MAG_FILTER, enlarged);
                gl::glSamplerParameteri(sampler, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE);
                gl::glSamplerParameteri(sampler, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE);
                sampler
            };
            let mut max_side = 0;
            gl::glGetIntegerv(gl::MAX_TEXTURE_SIZE, &mut max_side);
            Ok(Kit {
                max_side: max_side.clamp(1024, 16384) as u32,
                program,
                size_place: gl::glGetUniformLocation(program, c"size".as_ptr()),
                linear: sampler(gl::LINEAR),
                nearest: sampler(gl::NEAREST),
                context,
            })
        }
    }
}

/// A context on the graphics card, or on whatever there is: a virtual Mac may have no card.
fn make_context() -> Result<Context, GpuError> {
    // (numbers from NSOpenGL.h: OpenGL 4.1 without its oldest parts, 32 bits a pixel, two buffers, also a card with no screen)
    const PROFILE: [u32; 2] = [99, 0x4100];
    const COLOR: [u32; 2] = [8, 24];
    const ALPHA: [u32; 2] = [11, 8];
    const DOUBLE_BUFFER: u32 = 5;
    const ALLOW_OFFLINE: u32 = 96;
    const ACCELERATED: u32 = 73;
    for accelerated in [true, false] {
        let mut wanted = [PROFILE, COLOR, ALPHA].concat();
        wanted.extend([DOUBLE_BUFFER, ALLOW_OFFLINE]);
        wanted.extend(accelerated.then_some(ACCELERATED));
        wanted.push(0);
        // SAFETY: the list ends with a zero and lives through the call, and both objects are made as their headers say.
        let context = unsafe {
            let format: Allocated<AnyObject> = msg_send_id![class!(NSOpenGLPixelFormat), alloc];
            let format: Option<Retained<AnyObject>> = msg_send_id![format, initWithAttributes: wanted.as_ptr()];
            let Some(format) = format else { continue };
            let context: Allocated<AnyObject> = msg_send_id![class!(NSOpenGLContext), alloc];
            let nothing: Option<&AnyObject> = None;
            let context: Option<Retained<AnyObject>> = msg_send_id![context, initWithFormat: &*format, shareContext: nothing];
            context
        };
        if let Some(context) = context {
            return Ok(Context(context));
        }
    }
    Err(other("no graphics device"))
}

/// A window's OpenGL context, and the framebuffer that its frames are drawn into.
pub struct OpenGlGpu {
    kit: Kit,
    /// Where frames go. Without one they are for [`Gpu::read_back`] only.
    view: Option<Retained<NSView>>,
    /// The window has another size since the context last looked at it.
    resized: bool,
    /// The screen that the window was on then. Only to compare: it may be gone.
    screen: Option<*const NSScreen>,
    size: (u32, u32),
    framebuffer: c_uint,
    /// What the framebuffer draws into.
    surface: c_uint,
    array: c_uint,
    vertices: c_uint,
    indices: c_uint,
    textures: HashMap<TextureId, (c_uint, (u32, u32))>,
    next_id: u32,
}

impl OpenGlGpu {
    /// Draws in a view, `w` by `h` pixels. On the main thread only.
    pub fn new(kit: Kit, view: NonNull<c_void>, w: u32, h: u32) -> Result<OpenGlGpu, GpuError> {
        let main = MainThreadMarker::new().ok_or_else(|| other("a window can only be drawn on by the main thread"))?;
        // SAFETY: the caller's handle is an NSView's, which lives through this call. The context keeps it alive afterwards.
        let view = unsafe { Retained::retain(view.as_ptr().cast::<NSView>()) }.ok_or_else(|| other("the window has no view"))?;
        if let Some(window) = view.window() {
            // Everything is drawn in sRGB. Without this the numbers would be taken for the screen's own colours, which are stronger.
            // SAFETY: plain calls on live objects.
            unsafe { window.setColorSpace(Some(&NSColorSpace::sRGBColorSpace())) };
        }
        kit.context.set_view(&view, main);
        let gpu = OpenGlGpu::on(kit, Some(view), w, h)?;
        // (present waits for the screen's refresh)
        gpu.kit.context.wait_for_refresh();
        Ok(gpu)
    }

    /// Draws for [`Gpu::read_back`] only.
    pub fn without_window(kit: Kit, w: u32, h: u32) -> Result<OpenGlGpu, GpuError> {
        OpenGlGpu::on(kit, None, w, h)
    }

    fn on(kit: Kit, view: Option<Retained<NSView>>, w: u32, h: u32) -> Result<OpenGlGpu, GpuError> {
        kit.context.enter();
        let (mut framebuffer, mut array, mut buffers) = (0, 0, [0; 2]);
        // SAFETY: the context is current, and every pointer is to a live local.
        unsafe {
            gl::glGenFramebuffers(1, &mut framebuffer);
            gl::glGenVertexArrays(1, &mut array);
            gl::glGenBuffers(2, buffers.as_mut_ptr());
        }
        let mut gpu = OpenGlGpu {
            kit,
            view,
            resized: true,
            screen: None,
            size: (w.max(1), h.max(1)),
            framebuffer,
            surface: 0,
            array,
            vertices: buffers[0],
            indices: buffers[1],
            textures: HashMap::new(),
            next_id: 0,
        };
        gpu.make_surface()?;
        Ok(gpu)
    }

    /// Makes this window's context the one that OpenGL's functions work on.
    fn enter(&self) {
        self.kit.context.enter();
    }

    /// Makes the texture that frames are drawn into, in the size of now.
    fn make_surface(&mut self) -> Result<(), GpuError> {
        self.enter();
        let (w, h) = self.size;
        // SAFETY: the context is current. The texture gets no pixels, so no memory is read.
        unsafe {
            gl::glDeleteTextures(1, &self.surface);
            self.surface = new_texture(w, h, None, false);
            gl::glBindFramebuffer(gl::FRAMEBUFFER, self.framebuffer);
            gl::glFramebufferTexture2D(gl::FRAMEBUFFER, gl::COLOR_ATTACHMENT0, gl::TEXTURE_2D, self.surface, 0);
            match gl::glCheckFramebufferStatus(gl::FRAMEBUFFER) {
                gl::FRAMEBUFFER_COMPLETE => Ok(()),
                status => Err(other(format!("the window has no surface: {status:#x}"))),
            }
        }
    }
}

impl Drop for OpenGlGpu {
    fn drop(&mut self) {
        self.enter();
        let textures: Vec<c_uint> = self.textures.values().map(|(texture, _)| *texture).chain([self.surface]).collect();
        // SAFETY: the context is current, everything was made in it, and nothing is used afterwards.
        unsafe {
            gl::glDeleteTextures(textures.len() as c_int, textures.as_ptr());
            gl::glDeleteFramebuffers(1, &self.framebuffer);
            gl::glDeleteVertexArrays(1, &self.array);
            gl::glDeleteBuffers(2, [self.vertices, self.indices].as_ptr());
            gl::glDeleteSamplers(2, [self.kit.linear, self.kit.nearest].as_ptr());
            gl::glDeleteProgram(self.kit.program);
        }
        Context::leave();
    }
}

/// Forgets errors of before, so that the next one is about what is done next.
fn clear_errors() {
    // (a context that is gone reports one for ever)
    // SAFETY: a plain call.
    for _ in 0..16 {
        if unsafe { gl::glGetError() } == 0 {
            break;
        }
    }
}

/// Makes a texture and leaves it bound.
///
/// # Safety
/// A context is current, and `rgba` holds `w` by `h` pixels.
unsafe fn new_texture(w: u32, h: u32, rgba: Option<&[u8]>, mipmaps: bool) -> c_uint {
    let mut texture = 0;
    // SAFETY: the caller's promise.
    unsafe {
        gl::glActiveTexture(gl::TEXTURE0);
        gl::glGenTextures(1, &mut texture);
        gl::glBindTexture(gl::TEXTURE_2D, texture);
        // (a texture is not whole, and draws black, while it misses a size that it says it has)
        gl::glTexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAX_LEVEL, if mipmaps { 1000 } else { 0 });
        let pixels = rgba.map_or(ptr::null(), |rgba| rgba.as_ptr().cast());
        plain_uploads();
        gl::glTexImage2D(gl::TEXTURE_2D, 0, gl::RGBA8, w as c_int, h as c_int, 0, gl::RGBA, gl::UNSIGNED_BYTE, pixels);
        if mipmaps {
            gl::glGenerateMipmap(gl::TEXTURE_2D);
        }
    }
    texture
}

/// Pixels come from memory, row after row. mpv uses the same context and may have left something else.
///
/// # Safety
/// A context is current.
unsafe fn plain_uploads() {
    // SAFETY: the caller's promise.
    unsafe {
        gl::glBindBuffer(gl::PIXEL_UNPACK_BUFFER, 0);
        gl::glPixelStorei(gl::UNPACK_ROW_LENGTH, 0);
        gl::glPixelStorei(gl::UNPACK_ALIGNMENT, 4);
    }
}

impl Gpu for OpenGlGpu {
    fn max_texture_side(&self) -> u32 {
        self.kit.max_side
    }

    fn create_texture(&mut self, w: u32, h: u32, rgba: &[u8], mipmaps: bool) -> Result<TextureId, GpuError> {
        check_size(w, h, rgba)?;
        if w.max(h) > self.kit.max_side {
            return Err(other(format!("a {w}x{h} texture is too large")));
        }
        self.enter();
        clear_errors();
        // SAFETY: the context is current, and `rgba` holds w * h pixels, which was checked above.
        let (texture, error) = unsafe { (new_texture(w, h, Some(rgba), mipmaps), gl::glGetError()) };
        if error != 0 {
            // SAFETY: the context is current.
            unsafe { gl::glDeleteTextures(1, &texture) };
            return Err(other(format!("making a texture: error {error:#x}")));
        }
        self.next_id += 1;
        let id = TextureId(self.next_id);
        self.textures.insert(id, (texture, (w, h)));
        Ok(id)
    }

    fn update_texture(&mut self, id: TextureId, x: u32, y: u32, w: u32, h: u32, rgba: &[u8]) -> Result<(), GpuError> {
        check_size(w, h, rgba)?;
        let Some((texture, size)) = self.textures.get(&id) else {
            return Err(other("updating a texture that does not exist"));
        };
        let inside = |start: u32, length: u32, side: u32| start.checked_add(length).is_some_and(|end| end <= side);
        if !inside(x, w, size.0) || !inside(y, h, size.1) {
            return Err(other("updating outside a texture"));
        }
        self.enter();
        // SAFETY: the context is current, the area is inside the texture, and `rgba` holds w * h pixels, both checked above.
        unsafe {
            gl::glActiveTexture(gl::TEXTURE0);
            gl::glBindTexture(gl::TEXTURE_2D, *texture);
            plain_uploads();
            let (x, y, w, h) = (x as c_int, y as c_int, w as c_int, h as c_int);
            gl::glTexSubImage2D(gl::TEXTURE_2D, 0, x, y, w, h, gl::RGBA, gl::UNSIGNED_BYTE, rgba.as_ptr().cast());
        }
        Ok(())
    }

    fn destroy_texture(&mut self, id: TextureId) {
        if let Some((texture, _)) = self.textures.remove(&id) {
            self.enter();
            // SAFETY: the context is current, and the texture was made in it.
            unsafe { gl::glDeleteTextures(1, &texture) };
        }
    }

    fn resize(&mut self, w: u32, h: u32) -> Result<(), GpuError> {
        let size = (w.max(1), h.max(1));
        if size == self.size {
            return Ok(());
        }
        self.size = size;
        self.resized = true;
        self.make_surface()
    }

    fn begin_frame(&mut self, clear: [f32; 4]) -> Result<(), GpuError> {
        self.enter();
        // SAFETY: the context is current.
        unsafe {
            gl::glBindFramebuffer(gl::FRAMEBUFFER, self.framebuffer);
            gl::glDisable(gl::SCISSOR_TEST);
            gl::glColorMask(1, 1, 1, 1);
            gl::glClearColor(clear[0], clear[1], clear[2], clear[3]);
            gl::glClear(gl::COLOR_BUFFER_BIT);
        }
        Ok(())
    }

    fn draw(&mut self, tex: TextureId, vertices: &[Vertex], indices: &[u32], clip: Option<ClipRect>, filter: Filter) {
        let Some((texture, _)) = self.textures.get(&tex) else { return };
        // The card reads vertices by index, unchecked.
        if indices.is_empty() || indices.iter().any(|&i| i as usize >= vertices.len()) {
            return;
        }
        self.enter();
        let (w, h) = self.size;
        let clip = clip.unwrap_or(ClipRect { x: 0, y: 0, w, h });
        let (left, top) = (clip.x.min(w), clip.y.min(h));
        let (right, bottom) = (clip.x.saturating_add(clip.w).min(w), clip.y.saturating_add(clip.h).min(h));
        let sampler = match filter {
            Filter::Linear => self.kit.linear,
            Filter::Nearest => self.kit.nearest,
        };
        // Everything is set for every draw: mpv draws with the same context and does not put all of its state back.
        // SAFETY: the context is current, the buffers hold what is said, and every index was checked against the vertices above.
        unsafe {
            gl::glBindFramebuffer(gl::FRAMEBUFFER, self.framebuffer);
            gl::glViewport(0, 0, w as c_int, h as c_int);
            gl::glEnable(gl::SCISSOR_TEST);
            // (OpenGL counts rows from the bottom)
            gl::glScissor(left as c_int, (h - bottom) as c_int, (right - left) as c_int, (bottom - top) as c_int);
            for off in [gl::CULL_FACE, gl::DEPTH_TEST, gl::STENCIL_TEST, gl::FRAMEBUFFER_SRGB] {
                gl::glDisable(off);
            }
            gl::glColorMask(1, 1, 1, 1);
            gl::glEnable(gl::BLEND);
            gl::glBlendEquation(gl::FUNC_ADD);
            gl::glBlendFunc(gl::ONE, gl::ONE_MINUS_SRC_ALPHA);

            gl::glUseProgram(self.kit.program);
            gl::glUniform2f(self.kit.size_place, w as f32, h as f32);
            gl::glActiveTexture(gl::TEXTURE0);
            gl::glBindTexture(gl::TEXTURE_2D, *texture);
            gl::glBindSampler(0, sampler);

            gl::glBindVertexArray(self.array);
            gl::glBindBuffer(gl::ARRAY_BUFFER, self.vertices);
            gl::glBufferData(gl::ARRAY_BUFFER, size_of_val(vertices) as isize, vertices.as_ptr().cast(), gl::STREAM_DRAW);
            gl::glBindBuffer(gl::ELEMENT_ARRAY_BUFFER, self.indices);
            gl::glBufferData(gl::ELEMENT_ARRAY_BUFFER, size_of_val(indices) as isize, indices.as_ptr().cast(), gl::STREAM_DRAW);
            let parts = [
                (2, gl::FLOAT, 0, offset_of!(Vertex, pos)),
                (2, gl::FLOAT, 0, offset_of!(Vertex, uv)),
                (4, gl::UNSIGNED_BYTE, 1, offset_of!(Vertex, color)),
            ];
            for (index, (count, kind, normalized, offset)) in parts.into_iter().enumerate() {
                let index = index as c_uint;
                gl::glEnableVertexAttribArray(index);
                gl::glVertexAttribPointer(index, count, kind, normalized, size_of::<Vertex>() as c_int, ptr::without_provenance(offset));
            }
            gl::glDrawElements(gl::TRIANGLES, indices.len() as c_int, gl::UNSIGNED_INT, ptr::null());
            // (mpv expects none)
            gl::glBindSampler(0, 0);
            gl::glBindVertexArray(0);
            gl::glBindBuffer(gl::ARRAY_BUFFER, 0);
            gl::glDisable(gl::SCISSOR_TEST);
            gl::glDisable(gl::BLEND);
        }
    }

    fn video_target(&self) -> VideoTarget {
        // (mpv works on the current context)
        self.enter();
        VideoTarget::OpenGl { framebuffer: self.framebuffer as c_int, size: (self.size.0 as c_int, self.size.1 as c_int) }
    }

    fn is_lost(&self) -> bool {
        // (macOS moves a context to another card by itself)
        false
    }

    fn present(&mut self) -> Result<(), GpuError> {
        let (Some(view), Some(main)) = (&self.view, MainThreadMarker::new()) else { return Ok(()) };
        self.enter();
        let screen = view.window().and_then(|window| window.screen()).map(|screen| Retained::as_ptr(&screen));
        if std::mem::take(&mut self.resized) || screen != self.screen {
            self.screen = screen;
            self.kit.context.update(main);
        }
        let (w, h) = (self.size.0 as c_int, self.size.1 as c_int);
        // SAFETY: the context is current.
        unsafe {
            gl::glDisable(gl::SCISSOR_TEST);
            gl::glDisable(gl::FRAMEBUFFER_SRGB);
            gl::glBindFramebuffer(gl::READ_FRAMEBUFFER, self.framebuffer);
            gl::glBindFramebuffer(gl::DRAW_FRAMEBUFFER, 0);
            gl::glBlitFramebuffer(0, 0, w, h, 0, 0, w, h, gl::COLOR_BUFFER_BIT, gl::NEAREST as c_uint);
        }
        self.kit.context.flush();
        Ok(())
    }

    fn read_back(&mut self) -> Result<Vec<u8>, GpuError> {
        self.enter();
        let (w, h) = self.size;
        let row = w as usize * 4;
        let mut upside_down = vec![0; row * h as usize];
        // SAFETY: the context is current, and the memory is as large as the framebuffer.
        unsafe {
            gl::glBindFramebuffer(gl::FRAMEBUFFER, self.framebuffer);
            gl::glBindBuffer(gl::PIXEL_PACK_BUFFER, 0);
            gl::glPixelStorei(gl::PACK_ALIGNMENT, 4);
            gl::glReadPixels(0, 0, w as c_int, h as c_int, gl::RGBA, gl::UNSIGNED_BYTE, upside_down.as_mut_ptr().cast());
        }
        Ok(upside_down.chunks_exact(row).rev().flatten().copied().collect())
    }
}
