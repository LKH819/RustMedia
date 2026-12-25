//! Pictures: reading them from files, and keeping them ready.

use std::time::Duration;

pub mod decode;
pub mod loader;

pub use decode::{decode, dimensions};
pub use loader::{DecodeFn, Loaded, Loader};

/// One picture of an animation, or the only one of a still image.
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// sRGB, with the colours multiplied by the opacity, as the drawing layer wants it.
    pub rgba: Vec<u8>,
    /// How long it shows. Zero for a still image.
    pub delay: Duration,
}

/// How much of the file a [`Picture`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    /// Made for a window's size, or only the first picture of an animation: there is more to read.
    Preview,
    /// Everything that will be shown.
    Full,
}

/// A decoded image file, upright.
#[derive(Clone, Debug)]
pub struct Picture {
    /// The image's own size, also when the frames are smaller.
    pub size: (u32, u32),
    pub detail: Detail,
    /// At least one.
    pub frames: Vec<Frame>,
}

impl Picture {
    /// The memory the frames take.
    pub fn bytes(&self) -> usize {
        self.frames.iter().map(|frame| frame.rgba.len()).sum()
    }
}
