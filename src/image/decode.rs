//! From an image file to pixels: upright, in sRGB, and no larger than asked for.

use std::fs::File;
use std::io::{BufReader, Cursor, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use fast_image_resize::Resizer;
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::metadata::Orientation;
use image::{AnimationDecoder, DynamicImage, Frames, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage};
use moxcms::{ColorProfile, DataColorSpace, Layout, TransformExecutor, TransformOptions};

use super::{Detail, Frame, Picture};
use crate::platform;
use crate::view::fit_size;

/// Larger images are refused: a few bytes can claim any size, and 500 megapixels already take 2 GB.
const MOST_PIXELS: u64 = 500_000_000;
/// The largest side a graphics card takes as one texture.
const LARGEST_SIDE: u32 = 16_384;
/// An animation stops growing here, and plays what was read.
const MOST_ANIMATION_BYTES: usize = 512 << 20;
/// Shorter delays are mistakes in the file. Browsers show such frames for 100 ms, so the files are made for that.
const SHORTEST_DELAY: Duration = Duration::from_millis(20);
const USUAL_DELAY: Duration = Duration::from_millis(100);

/// Camera files. Most look like a TIFF inside, with a tiny picture first, so for these the extension has to say.
const RAW: &[&str] = &["arw", "cr2", "cr3", "dng", "nef", "nrw", "orf", "pef", "raf", "rw2", "srw"];

/// What to do to pixels as they are stored to get them as they are meant.
pub(crate) struct Fixes {
    pub orientation: Orientation,
    /// The embedded colour profile.
    pub profile: Option<Vec<u8>>,
}

type ToSrgb = Arc<dyn TransformExecutor<u8> + Send + Sync>;

/// Reads an image. `fit`: made to fit this box, and never enlarged. `None`: full size, up to 16,384 pixels a side.
///
/// Meant for a worker thread. A broken file gives an error, whatever its decoder does.
pub fn decode(path: &Path, fit: Option<(u32, u32)>) -> Result<Picture, String> {
    catch_unwind(AssertUnwindSafe(|| decode_any(path, fit))).unwrap_or_else(|_| Err("This image is damaged".into()))
}

/// The image's upright size, from the start of the file only.
pub fn dimensions(path: &Path) -> Option<(u32, u32)> {
    let read = || {
        let format = if is_raw(path) { None } else { common_format(&start_of(path).ok()?) };
        let Some(format) = format else { return platform::dimensions_with_system(path) };
        let mut decoder = ImageReader::with_format(BufReader::new(File::open(path).ok()?), format).into_decoder().ok()?;
        let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        Some(turned(decoder.dimensions(), orientation))
    };
    catch_unwind(AssertUnwindSafe(read)).ok().flatten()
}

fn decode_any(path: &Path, fit: Option<(u32, u32)>) -> Result<Picture, String> {
    let start = start_of(path).map_err(|e| e.to_string())?;
    if start.is_empty() {
        return Err("The file is empty".into());
    }
    if is_raw(path) {
        let system = platform::decode_with_system(path, fit);
        // Without a decoder for the camera, Windows may still take the file for a TIFF and find only its thumbnail.
        if system.is_ok() && !platform::opens_as_tiff(path) {
            return system;
        }
        let pixels = |picture: &Picture| u64::from(picture.size.0) * u64::from(picture.size.1);
        return match (system, embedded_preview(&std::fs::read(path).map_err(|e| e.to_string())?, fit)) {
            (Ok(system), Some(preview)) if pixels(&system) >= pixels(&preview) => Ok(system),
            (_, Some(preview)) => Ok(preview),
            (system, None) => system,
        };
    }
    let Some(format) = common_format(&start) else { return platform::decode_with_system(path, fit) };
    // Windows can decode a JPEG at a part of its size. A 24-megapixel one made for 1920 x 1080 takes it 63 ms, and 93 ms the
    // other way (medians of 9). Full size there is no such shortcut.
    if format == ImageFormat::Jpeg
        && fit.is_some()
        && let Ok(picture) = platform::decode_with_system(path, fit)
    {
        return Ok(picture);
    }
    decode_common(std::fs::read(path).map_err(|e| e.to_string())?, format, fit)
}

/// The first bytes, which say what the file is.
fn start_of(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut start = Vec::new();
    File::open(path)?.take(64).read_to_end(&mut start)?;
    Ok(start)
}

fn is_raw(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| RAW.contains(&e.to_ascii_lowercase().as_str()))
}

/// The format, if it is one that this program decodes itself. The content decides: files often have the wrong extension.
fn common_format(start: &[u8]) -> Option<ImageFormat> {
    use ImageFormat::{Bmp, Gif, Ico, Jpeg, Png, Tiff, WebP};
    image::guess_format(start).ok().filter(|format| matches!(format, Bmp | Gif | Ico | Jpeg | Png | Tiff | WebP))
}

fn decode_common(bytes: Vec<u8>, format: ImageFormat, fit: Option<(u32, u32)>) -> Result<Picture, String> {
    let explain = |error: image::ImageError| error.to_string();
    // The size is checked before anything is reserved for the pixels. The decoders' own limit comes after it, made for that size.
    let reader = || {
        let mut reader = ImageReader::with_format(Cursor::new(&bytes[..]), format);
        reader.no_limits();
        reader
    };
    let mut decoder = reader().into_decoder().map_err(explain)?;
    let size = decoder.dimensions();
    check_size(size)?;
    if decoder.total_bytes() > MOST_PIXELS * 4 {
        return Err(format!("The image is too large: {} x {} pixels of {} bytes", size.0, size.1, decoder.color_type().bytes_per_pixel()));
    }
    // An animation's frame has a size of its own, which may be a lie even if the whole picture is small. The most that an honest
    // file needs is two pictures and a frame with 8 bytes a pixel, and some for the decoder.
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(u64::from(size.0) * u64::from(size.1) * 4 * 5 + (64 << 20));
    decoder.set_limits(limits.clone()).map_err(explain)?;
    let fixes = Fixes {
        orientation: decoder.orientation().unwrap_or(Orientation::NoTransforms),
        profile: decoder.icc_profile().ok().flatten(),
    };
    let data = Cursor::new(&bytes[..]);
    let frames = match format {
        ImageFormat::Gif => {
            let mut gif = GifDecoder::new(data).map_err(explain)?;
            gif.set_limits(limits).map_err(explain)?;
            Some(gif.into_frames())
        },
        ImageFormat::WebP => {
            let webp = WebPDecoder::new(data).map_err(explain)?;
            webp.has_animation().then(|| webp.into_frames())
        }
        ImageFormat::Png => {
            let png = PngDecoder::with_limits(data, limits).map_err(explain)?;
            if png.is_apng().map_err(explain)? { Some(png.apng().map_err(explain)?.into_frames()) } else { None }
        }
        _ => None,
    };
    match frames {
        Some(frames) => animation(frames, size, &fixes, fit),
        None => Ok(finish(DynamicImage::from_decoder(decoder).map_err(explain)?, size, &fixes, fit)),
    }
}

fn animation(frames: Frames, size: (u32, u32), fixes: &Fixes, fit: Option<(u32, u32)>) -> Result<Picture, String> {
    let to_srgb = to_srgb(fixes.profile.as_deref());
    let mut picture = Picture { size: turned(size, fixes.orientation), detail: Detail::Full, frames: Vec::new() };
    let mut bytes = 0;
    for frame in frames {
        let frame = match frame {
            Ok(frame) => frame,
            Err(error) if picture.frames.is_empty() => return Err(error.to_string()),
            Err(_) => break,
        };
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        let delay = Duration::from_micros(u64::from(numerator) * 1000 / u64::from(denominator.max(1)));
        let delay = if delay < SHORTEST_DELAY { USUAL_DELAY } else { delay };
        let image = DynamicImage::ImageRgba8(frame.into_buffer());
        let frame = finish_frame(image, size, fixes.orientation, to_srgb.as_ref(), fit, delay);
        bytes += frame.rgba.len();
        picture.frames.push(frame);
        if fit.is_some() {
            // The first frame is there soonest. The rest comes with the full picture.
            picture.detail = Detail::Preview;
            break;
        }
        if bytes >= MOST_ANIMATION_BYTES {
            break;
        }
    }
    if picture.frames.is_empty() { Err("There is no picture in this file".into()) } else { Ok(picture) }
}

/// The picture a camera put into its RAW file for its own screen: the largest JPEG in there that can be read.
fn embedded_preview(bytes: &[u8], fit: Option<(u32, u32)>) -> Option<Picture> {
    let mut found: Vec<(u64, usize)> = bytes
        .windows(3)
        .enumerate()
        .filter(|(_, start)| *start == [0xFF, 0xD8, 0xFF])
        .filter_map(|(at, _)| {
            let (w, h) = image::codecs::jpeg::JpegDecoder::new(Cursor::new(&bytes[at..])).ok()?.dimensions();
            Some((u64::from(w) * u64::from(h), at))
        })
        .collect();
    found.sort_by_key(|(pixels, _)| std::cmp::Reverse(*pixels));
    found.into_iter().find_map(|(_, at)| {
        let mut decoder = image::codecs::jpeg::JpegDecoder::new(Cursor::new(&bytes[at..])).ok()?;
        let size = decoder.dimensions();
        check_size(size).ok()?;
        // The preview's own note comes first; many have none, and then the camera file's counts.
        let own = decoder.exif_metadata().ok().flatten().and_then(|exif| Orientation::from_exif_chunk(&exif));
        let fixes = Fixes {
            orientation: own.or_else(|| Orientation::from_exif_chunk(bytes)).unwrap_or(Orientation::NoTransforms),
            profile: decoder.icc_profile().ok().flatten(),
        };
        Some(finish(DynamicImage::from_decoder(decoder).ok()?, size, &fixes, fit))
    })
}

/// Refuses sizes that would use up the memory.
pub(crate) fn check_size((width, height): (u32, u32)) -> Result<(), String> {
    match u64::from(width) * u64::from(height) {
        0 => Err("The image has no size".into()),
        pixels if pixels > MOST_PIXELS => Err(format!("The image is too large: {width} x {height} pixels")),
        _ => Ok(()),
    }
}

/// `size` after turning.
pub(crate) fn turned((width, height): (u32, u32), orientation: Orientation) -> (u32, u32) {
    use Orientation::{Rotate90, Rotate90FlipH, Rotate270, Rotate270FlipH};
    let sideways = matches!(orientation, Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH);
    if sideways { (height, width) } else { (width, height) }
}

/// The size to give the pixels of an image stored as `size`, before they are turned.
pub(crate) fn target_size(size: (u32, u32), orientation: Orientation, fit: Option<(u32, u32)>) -> (u32, u32) {
    let (w, h) = fit.unwrap_or((LARGEST_SIDE, LARGEST_SIDE));
    let room = (w.clamp(1, LARGEST_SIDE), h.clamp(1, LARGEST_SIDE));
    // (a box is turned like an image is, and turning it back is the same swap of sides)
    fit_size(size, turned(room, orientation))
}

/// Makes a still picture of pixels as they are stored. `size` is the whole image's, of which `image` may be a smaller copy.
pub(crate) fn finish(image: DynamicImage, size: (u32, u32), fixes: &Fixes, fit: Option<(u32, u32)>) -> Picture {
    let to_srgb = to_srgb(fixes.profile.as_deref());
    let frame = finish_frame(image, size, fixes.orientation, to_srgb.as_ref(), fit, Duration::ZERO);
    let whole = target_size(size, fixes.orientation, fit) == target_size(size, fixes.orientation, None);
    let detail = if whole { Detail::Full } else { Detail::Preview };
    Picture { size: turned(size, fixes.orientation), detail, frames: vec![frame] }
}

fn finish_frame(
    mut image: DynamicImage,
    size: (u32, u32),
    orientation: Orientation,
    to_srgb: Option<&ToSrgb>,
    fit: Option<(u32, u32)>,
    delay: Duration,
) -> Frame {
    // Smaller first: everything after it then has less to do.
    let (width, height) = target_size(size, orientation, fit);
    if (image.width(), image.height()) != (width, height) {
        let mut smaller = DynamicImage::new(width, height, image.color());
        // (it fails only for kinds of pixels it does not know, and `image`'s own resizing knows all of its kinds)
        image = match Resizer::new().resize(&image, &mut smaller, None) {
            Ok(()) => smaller,
            Err(_) => image.resize_exact(width, height, image::imageops::FilterType::Triangle),
        };
    }
    let opaque = !image.color().has_alpha();
    let mut pixels = image.into_rgba8();
    if let Some(to_srgb) = to_srgb {
        convert(&mut pixels, &**to_srgb);
    }
    if !opaque {
        premultiply(&mut pixels);
    }
    let mut image = DynamicImage::ImageRgba8(pixels);
    image.apply_orientation(orientation);
    Frame { width: image.width(), height: image.height(), rgba: image.into_bytes(), delay }
}

/// The conversion from an embedded profile. `None` without one, or with one that does not describe RGB: those colours are
/// taken as sRGB.
fn to_srgb(profile: Option<&[u8]>) -> Option<ToSrgb> {
    let profile = ColorProfile::new_from_slice(profile?).ok()?;
    if profile.color_space != DataColorSpace::Rgb {
        return None;
    }
    let srgb = ColorProfile::new_srgb();
    profile.create_transform_8bit(Layout::Rgba, &srgb, Layout::Rgba, TransformOptions::default()).ok().map(|t| t as ToSrgb)
}

fn convert(pixels: &mut RgbaImage, to_srgb: &(dyn TransformExecutor<u8> + Send + Sync)) {
    let stride = pixels.width() as usize * 4;
    let mut row = vec![0; stride];
    for line in pixels.chunks_exact_mut(stride) {
        // (it cannot write where it reads)
        row.copy_from_slice(line);
        if to_srgb.transform(&row, line).is_err() {
            line.copy_from_slice(&row);
        }
    }
}

fn premultiply(pixels: &mut RgbaImage) {
    for pixel in pixels.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        if alpha != 255 {
            for channel in &mut pixel.0[..3] {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
    }
}
