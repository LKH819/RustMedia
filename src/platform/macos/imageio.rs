//! Images that macOS reads: HEIC, AVIF, camera files, and everything else that Preview opens.

use std::ffi::{c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

use image::metadata::Orientation;
use objc2::rc::autoreleasepool;

use crate::image::Picture;
use crate::image::decode::{self, Fixes};

type Ref = *const c_void;

// What the rest of the program calls has a pool around it: macOS' decoders leave objects behind for one, and the threads that
// call them have none and never end.

#[repr(C)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: Ref;
    static kCFBooleanFalse: Ref;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFRelease(object: Ref);
    fn CFURLCreateFromFileSystemRepresentation(allocator: Ref, path: *const u8, length: isize, is_folder: u8) -> Ref;
    fn CFDictionaryCreate(allocator: Ref, keys: *const Ref, values: *const Ref, count: isize, on_keys: *const c_void, on_values: *const c_void) -> Ref;
    fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
    fn CFNumberCreate(allocator: Ref, kind: isize, value: *const c_void) -> Ref;
    fn CFNumberGetValue(number: Ref, kind: isize, value: *mut c_void) -> u8;
    fn CFStringGetCString(text: Ref, into: *mut c_char, room: isize, encoding: u32) -> u8;
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    static kCGImageSourceShouldCache: Ref;
    static kCGImageSourceShouldCacheImmediately: Ref;
    static kCGImageSourceCreateThumbnailFromImageAlways: Ref;
    static kCGImageSourceThumbnailMaxPixelSize: Ref;
    static kCGImagePropertyPixelWidth: Ref;
    static kCGImagePropertyPixelHeight: Ref;
    static kCGImagePropertyOrientation: Ref;
    fn CGImageSourceCreateWithURL(url: Ref, options: Ref) -> Ref;
    fn CGImageSourceGetType(source: Ref) -> Ref;
    fn CGImageSourceGetPrimaryImageIndex(source: Ref) -> usize;
    fn CGImageSourceGetStatusAtIndex(source: Ref, index: usize) -> c_int;
    fn CGImageSourceCopyPropertiesAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
    fn CGImageSourceCreateImageAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
    fn CGImageSourceCreateThumbnailAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: Ref;
    fn CGColorSpaceCreateWithName(name: Ref) -> Ref;
    fn CGBitmapContextCreate(data: *mut c_void, w: usize, h: usize, bits: usize, stride: usize, space: Ref, info: u32) -> Ref;
    fn CGContextSetInterpolationQuality(context: Ref, quality: c_int);
    fn CGContextSetBlendMode(context: Ref, mode: c_int);
    fn CGContextDrawImage(context: Ref, place: Rect, image: Ref);
    fn CGImageGetAlphaInfo(image: Ref) -> u32;
}

/// `kCFNumberSInt64Type`.
const INT64: isize = 4;
/// `kCGImageStatusComplete`.
const COMPLETE: c_int = 0;

const NOT_AN_IMAGE: &str = "This is not an image that can be read, or it is damaged";

/// An object of macOS', released when it is dropped.
struct Owned(Ref);

impl Owned {
    /// Takes over what a function with Create or Copy in its name returned. `None` when that is nothing.
    fn new(object: Ref) -> Option<Owned> {
        // (not `then_some`: that makes one of nothing too, and drops it)
        if object.is_null() { None } else { Some(Owned(object)) }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: this holds the one reference that was handed over.
        unsafe { CFRelease(self.0) };
    }
}

fn number(value: i64) -> Option<Owned> {
    // SAFETY: the value is a live local of the type that is said.
    Owned::new(unsafe { CFNumberCreate(ptr::null(), INT64, (&raw const value).cast()) })
}

/// Options for ImageIO. The dictionary keeps what is in it alive.
fn options(pairs: &[(Ref, Ref)]) -> Option<Owned> {
    let (keys, values): (Vec<Ref>, Vec<Ref>) = pairs.iter().copied().unzip();
    // SAFETY: both lists are as long as is said and live through the call, and hold live objects.
    Owned::new(unsafe {
        let (on_keys, on_values) = (&raw const kCFTypeDictionaryKeyCallBacks, &raw const kCFTypeDictionaryValueCallBacks);
        CFDictionaryCreate(ptr::null(), keys.as_ptr(), values.as_ptr(), pairs.len() as isize, on_keys, on_values)
    })
}

/// An image opened by macOS' own decoders.
struct SystemImage {
    source: Owned,
    /// Which of the file's pictures is meant: a HEIC can hold several.
    index: usize,
    /// As stored.
    size: (u32, u32),
    orientation: Orientation,
}

impl SystemImage {
    fn open(path: &Path) -> Option<SystemImage> {
        let source = source(path)?;
        // SAFETY: the source is alive, and what a dictionary gives lives as long as it.
        unsafe {
            let index = CGImageSourceGetPrimaryImageIndex(source.0);
            let properties = Owned::new(CGImageSourceCopyPropertiesAtIndex(source.0, index, ptr::null()))?;
            let read = |key| {
                let (found, mut value) = (CFDictionaryGetValue(properties.0, key), 0i64);
                (!found.is_null() && CFNumberGetValue(found, INT64, (&raw mut value).cast()) != 0).then_some(value)
            };
            let side = |key| u32::try_from(read(key)?).ok();
            let size = (side(kCGImagePropertyPixelWidth)?, side(kCGImagePropertyPixelHeight)?);
            let orientation = read(kCGImagePropertyOrientation).and_then(|value| Orientation::from_exif(u8::try_from(value).ok()?));
            Some(SystemImage { source, index, size, orientation: orientation.unwrap_or(Orientation::NoTransforms) })
        }
    }

    /// The pixels as stored, in sRGB and made `width` x `height`, as RGBA.
    fn pixels(&self, (width, height): (u32, u32)) -> Option<Vec<u8>> {
        // SAFETY: every object is alive while it is used, and the context's memory is as large as is said and outlives it.
        unsafe {
            let image = if (width, height) == self.size {
                let wanted = options(&[(kCGImageSourceShouldCache, kCFBooleanFalse)])?;
                CGImageSourceCreateImageAtIndex(self.source.0, self.index, wanted.0)
            } else {
                // A smaller copy: a JPEG is then decoded at a half, a quarter or an eighth of its size.
                let side = number(width.max(height).into())?;
                let wanted = options(&[
                    (kCGImageSourceCreateThumbnailFromImageAlways, kCFBooleanTrue),
                    (kCGImageSourceShouldCacheImmediately, kCFBooleanTrue),
                    (kCGImageSourceThumbnailMaxPixelSize, side.0),
                ])?;
                CGImageSourceCreateThumbnailAtIndex(self.source.0, self.index, wanted.0)
            };
            let image = Owned::new(image)?;
            // (of a file that is cut off, macOS gives as much as there is)
            if CGImageSourceGetStatusAtIndex(self.source.0, self.index) != COMPLETE {
                return None;
            }
            // (none, or bytes that mean nothing)
            let opaque = matches!(CGImageGetAlphaInfo(image.0), 0 | 5 | 6);

            const PREMULTIPLIED_LAST: u32 = 1;
            const BIG_ENDIAN: u32 = 4 << 12;
            const HIGH: c_int = 3;
            const COPY: c_int = 17;
            let space = Owned::new(CGColorSpaceCreateWithName(kCGColorSpaceSRGB))?;
            let stride = width as usize * 4;
            let mut pixels = vec![0; stride * height as usize];
            let (w, h) = (width as usize, height as usize);
            let context = Owned::new(CGBitmapContextCreate(pixels.as_mut_ptr().cast(), w, h, 8, stride, space.0, PREMULTIPLIED_LAST | BIG_ENDIAN))?;
            CGContextSetInterpolationQuality(context.0, HIGH);
            CGContextSetBlendMode(context.0, COPY);
            CGContextDrawImage(context.0, Rect { x: 0.0, y: 0.0, w: width.into(), h: height.into() }, image.0);
            drop(context);
            if !opaque {
                unmultiply(&mut pixels);
            }
            Some(pixels)
        }
    }
}

/// Opens a file for reading images. Looks at its start only.
fn source(path: &Path) -> Option<Owned> {
    let path = path.as_os_str().as_bytes();
    // SAFETY: the path lives through the call and is as long as is said, and the objects are alive.
    unsafe {
        let url = Owned::new(CFURLCreateFromFileSystemRepresentation(ptr::null(), path.as_ptr(), path.len() as isize, 0))?;
        let wanted = options(&[(kCGImageSourceShouldCache, kCFBooleanFalse)])?;
        Owned::new(CGImageSourceCreateWithURL(url.0, wanted.0))
    }
}

/// Takes the transparency out of the colours again: [`decode::finish`] puts it in.
fn unmultiply(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
}

/// Reads an image with macOS' own decoders: HEIC, AVIF, camera files, and everything else macOS knows. `fit` as in
/// [`crate::image::decode()`].
pub fn decode_with_system(path: &Path, fit: Option<(u32, u32)>) -> Result<Picture, String> {
    autoreleasepool(|_| {
        let image = SystemImage::open(path).ok_or(NOT_AN_IMAGE)?;
        decode::check_size(image.size)?;
        let (width, height) = decode::target_size(image.size, image.orientation, fit);
        let pixels = image.pixels((width, height)).ok_or(NOT_AN_IMAGE)?;
        let pixels = image::RgbaImage::from_raw(width, height, pixels).ok_or("The image has an unexpected size")?;
        // (the colours are in sRGB by now)
        let fixes = Fixes { orientation: image.orientation, profile: None };
        Ok(decode::finish(pixels.into(), image.size, &fixes, fit))
    })
}

/// Whether macOS reads this file as an ordinary TIFF.
pub fn opens_as_tiff(path: &Path) -> bool {
    const UTF8: u32 = 0x0800_0100;
    autoreleasepool(|_| {
        let Some(source) = source(path) else { return false };
        let mut name = [0u8; 64];
        // SAFETY: the source is alive and keeps its type's name, and the text is written into a live local of the size that is said.
        let read = unsafe {
            let kind = CGImageSourceGetType(source.0);
            !kind.is_null() && CFStringGetCString(kind, name.as_mut_ptr().cast(), name.len() as isize, UTF8) != 0
        };
        read && name.starts_with(b"public.tiff\0")
    })
}

/// The upright size, from the start of the file.
pub fn dimensions_with_system(path: &Path) -> Option<(u32, u32)> {
    autoreleasepool(|_| {
        let image = SystemImage::open(path)?;
        Some(decode::turned(image.size, image.orientation))
    })
}
