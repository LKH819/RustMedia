//! The drawing layer: textures, textured triangles, and a surface for mpv to draw a video into.
//!
//! It is small on purpose. Each system has its own version, and everything above it is shared.

#[cfg(windows)]
use std::ffi::c_void;
use std::fmt;

#[cfg(windows)]
pub mod d3d11;
#[cfg(target_os = "macos")]
pub mod opengl;

#[cfg(windows)]
use d3d11::Kit;
#[cfg(target_os = "macos")]
use opengl::Kit;

/// A texture made by [`Gpu::create_texture`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextureId(pub u32);

/// A corner of a triangle. The layout is egui's own, so its meshes are drawn as they are.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    /// Position in pixels from the window's top left corner.
    pub pos: [f32; 2],
    /// Position in the texture, 0 to 1.
    pub uv: [f32; 2],
    /// Premultiplied colour the texture is multiplied by.
    pub color: [u8; 4],
}

/// The part of the window a draw is limited to, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// How a texture looks when it is enlarged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    /// Smooth.
    Linear,
    /// Sharp square pixels.
    Nearest,
}

/// What went wrong in the drawing layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GpuError {
    /// The graphics card was reset, removed or updated. Everything has to be made again.
    DeviceLost,
    /// Anything else, in words.
    Other(String),
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GpuError::DeviceLost => f.write_str("the graphics device was lost"),
            GpuError::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for GpuError {}

/// Where mpv draws a video: the frame being drawn now. What it holds is valid until that frame is presented.
#[derive(Clone, Copy, Debug)]
pub enum VideoTarget {
    /// An `ID3D11Device*` and an `ID3D11Texture2D*` made on it.
    #[cfg(windows)]
    D3d11 { device: *mut c_void, texture: *mut c_void },
    /// A framebuffer of the context that is current, and its size in pixels.
    #[cfg(target_os = "macos")]
    OpenGl { framebuffer: i32, size: (i32, i32) },
}

/// A window's drawing surface. One frame is `begin_frame`, any number of draws, then `present`.
pub trait Gpu {
    /// The longest side a texture can have.
    fn max_texture_side(&self) -> u32;

    /// Makes a texture from premultiplied RGBA pixels. `mipmaps` keeps it smooth when drawn much smaller than it is.
    fn create_texture(&mut self, w: u32, h: u32, rgba: &[u8], mipmaps: bool) -> Result<TextureId, GpuError>;

    /// Replaces a rectangle of a texture made without mipmaps.
    fn update_texture(&mut self, id: TextureId, x: u32, y: u32, w: u32, h: u32, rgba: &[u8]) -> Result<(), GpuError>;

    /// Frees a texture. An unknown id is ignored.
    fn destroy_texture(&mut self, id: TextureId);

    /// Follows the window's new size, in pixels.
    fn resize(&mut self, w: u32, h: u32) -> Result<(), GpuError>;

    /// Starts a frame filled with one colour.
    fn begin_frame(&mut self, clear: [f32; 4]) -> Result<(), GpuError>;

    /// Draws triangles, three indices each. An unknown texture draws nothing.
    fn draw(&mut self, tex: TextureId, vertices: &[Vertex], indices: &[u32], clip: Option<ClipRect>, filter: Filter);

    /// The surface of the frame being drawn, for mpv.
    fn video_target(&self) -> VideoTarget;

    /// Whether the graphics card was reset or removed. An error elsewhere may only be a result of it.
    fn is_lost(&self) -> bool;

    /// Shows the frame, waiting for the screen's refresh.
    fn present(&mut self) -> Result<(), GpuError>;

    /// The RGBA pixels of the frame being drawn. Slow: for tests.
    fn read_back(&mut self) -> Result<Vec<u8>, GpuError>;
}

/// Checks that `rgba` holds `w` by `h` pixels. The graphics API reads exactly that many, whatever the slice's length.
fn check_size(w: u32, h: u32, rgba: &[u8]) -> Result<(), GpuError> {
    let wanted = w as usize * h as usize * 4;
    if w == 0 || h == 0 || rgba.len() != wanted {
        return Err(GpuError::Other(format!("a {w}x{h} texture needs {wanted} bytes, not {}", rgba.len())));
    }
    Ok(())
}

/// The graphics device, on its way.
pub struct Prepared(std::thread::JoinHandle<Result<Kit, GpuError>>);

/// Starts making the graphics device on another thread. It takes longer than anything else at the start, and needs no window.
pub fn prepare() -> Prepared {
    Prepared(std::thread::spawn(Kit::new))
}

/// The drawing surface of a window, `w` by `h` pixels, once its device is ready.
pub fn create(prepared: Prepared, window: raw_window_handle::RawWindowHandle, w: u32, h: u32) -> Result<Box<dyn Gpu>, GpuError> {
    let Ok(kit) = prepared.0.join() else { return Err(GpuError::Other("the graphics device could not be made".into())) };
    match window {
        #[cfg(windows)]
        raw_window_handle::RawWindowHandle::Win32(handle) => Ok(Box::new(d3d11::D3d11Gpu::new(kit?, handle.hwnd.get(), w, h)?)),
        #[cfg(target_os = "macos")]
        raw_window_handle::RawWindowHandle::AppKit(handle) => Ok(Box::new(opengl::OpenGlGpu::new(kit?, handle.ns_view, w, h)?)),
        _ => Err(GpuError::Other("this kind of window is not supported".into())),
    }
}
