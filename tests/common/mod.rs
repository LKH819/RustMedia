//! Shared by the tests that need a window.
#![allow(dead_code)]

#[cfg(target_os = "macos")]
pub use rustmedia::gpu::opengl::OpenGlGpu as Device;

#[cfg(windows)]
pub use rustmedia::gpu::d3d11::D3d11Gpu as Device;
#[cfg(windows)]
use windows::Win32::Foundation::HWND;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP};
#[cfg(windows)]
use windows::core::w;

/// A window that is never shown.
#[cfg(windows)]
pub struct HiddenWindow {
    hwnd: HWND,
    pub w: u32,
    pub h: u32,
}

#[cfg(windows)]
impl HiddenWindow {
    pub fn new(w: u32, h: u32) -> HiddenWindow {
        // SAFETY: "Static" is a window class every process has; no pointer outlives the call.
        let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("Static"), None, WS_POPUP, 0, 0, w as i32, h as i32, None, None, None, None) };
        HiddenWindow { hwnd: hwnd.unwrap(), w, h }
    }

    pub fn gpu(&self) -> Device {
        Device::new(rustmedia::gpu::d3d11::Kit::new().unwrap(), self.hwnd.0 as isize, self.w, self.h).unwrap()
    }
}

#[cfg(windows)]
impl Drop for HiddenWindow {
    fn drop(&mut self) {
        // SAFETY: the window was made by this thread.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

/// Stands for a window: on a Mac only the main thread can make one, and tests run on others. The drawing is the same.
#[cfg(target_os = "macos")]
pub struct HiddenWindow {
    pub w: u32,
    pub h: u32,
}

#[cfg(target_os = "macos")]
impl HiddenWindow {
    pub fn new(w: u32, h: u32) -> HiddenWindow {
        HiddenWindow { w, h }
    }

    pub fn gpu(&self) -> Device {
        Device::without_window(rustmedia::gpu::opengl::Kit::new().unwrap(), self.w, self.h).unwrap()
    }
}

/// The pixel at (`x`, `y`) of an image `w` pixels wide.
pub fn pixel(rgba: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * w + x) * 4) as usize;
    rgba[at..at + 4].try_into().unwrap()
}

/// Two triangles covering a rectangle.
pub fn quad(x: f32, y: f32, w: f32, h: f32, color: [u8; 4]) -> ([rustmedia::gpu::Vertex; 4], [u32; 6]) {
    let v = |px, py, u, v| rustmedia::gpu::Vertex { pos: [px, py], uv: [u, v], color };
    ([v(x, y, 0.0, 0.0), v(x + w, y, 1.0, 0.0), v(x + w, y + h, 1.0, 1.0), v(x, y + h, 0.0, 1.0)], [0, 1, 2, 0, 2, 3])
}
