//! Reading image files.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use image::codecs::jpeg::JpegEncoder;
use image::{ImageEncoder, Rgb, RgbImage};
use moxcms::ColorProfile;
use rustmedia::image::{Detail, Picture, decode, dimensions};
use rustmedia::platform::decode_with_system;

fn media(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media").join(name)
}

/// Writes `bytes` as `name` in a new folder.
fn file(name: &str, bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    (dir, path)
}

fn pixel(picture: &Picture, x: u32, y: u32) -> [u8; 4] {
    let frame = &picture.frames[0];
    let at = ((y * frame.width + x) * 4) as usize;
    frame.rgba[at..at + 4].try_into().unwrap()
}

#[track_caller]
fn assert_near(found: [u8; 4], wanted: [u8; 3], most: u8) {
    let near = found.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= most) && found[3] == 255;
    assert!(near, "{found:?} is not {wanted:?} within {most}");
}

/// A JPEG that is red on its left half and blue on its right half, stored as 64x48.
fn jpeg(orientation: Option<u8>) -> Vec<u8> {
    let image = RgbImage::from_fn(64, 48, |x, _| if x < 32 { Rgb([255, 0, 0]) } else { Rgb([0, 0, 255]) });
    encode(&image, orientation, None)
}

fn encode(image: &RgbImage, orientation: Option<u8>, profile: Option<Vec<u8>>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 95);
    if let Some(profile) = profile {
        encoder.set_icc_profile(profile).unwrap();
    }
    if let Some(orientation) = orientation {
        // A TIFF header, then one entry: tag 0x0112, a 16-bit number.
        let exif = [b"MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".as_slice(), &[orientation, 0, 0, 0, 0, 0, 0]].concat();
        encoder.set_exif_metadata(exif).unwrap();
    }
    encoder.write_image(image, image.width(), image.height(), image::ExtendedColorType::Rgb8).unwrap();
    bytes
}

#[test]
fn common_formats_decode() {
    for name in ["photo.jpg", "photo.png", "photo.webp", "photo.bmp", "photo.tiff"] {
        let picture = decode(&media(name), None).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((picture.size, picture.detail, picture.frames.len()), ((64, 48), Detail::Full, 1), "{name}");
        assert_near(pixel(&picture, 32, 24), [0xC8, 0x64, 0x32], 6);
        assert_eq!(dimensions(&media(name)), Some((64, 48)), "{name}");
    }
}

/// Needs Microsoft's free AVIF decoder, which Windows 11 has. Without it the message has to say so.
#[test]
fn avif_decodes_with_the_system() {
    match decode(&media("photo.avif"), None) {
        Ok(picture) => {
            assert_eq!(picture.size, (64, 48));
            assert_near(pixel(&picture, 32, 24), [0xC8, 0x64, 0x32], 6);
        }
        Err(error) => assert!(error.contains("Microsoft Store"), "{error}"),
    }
}

#[test]
fn an_animation_has_all_its_frames() {
    let picture = decode(&media("anim.gif"), None).unwrap();
    let delays: Vec<Duration> = picture.frames.iter().map(|frame| frame.delay).collect();
    assert_eq!(delays, [Duration::from_millis(100); 3]);
    let first = decode(&media("anim.gif"), Some((1000, 1000))).unwrap();
    assert_eq!((first.frames.len(), first.detail), (1, Detail::Preview));
}

#[test]
fn a_photo_is_turned_upright() {
    let (_dir, path) = file("turned.jpg", &jpeg(Some(6)));
    assert_eq!(dimensions(&path), Some((48, 64)));
    for picture in [decode(&path, None), decode(&path, Some((24, 1000))), decode_with_system(&path, None)] {
        let picture = picture.unwrap();
        assert_eq!(picture.size, (48, 64));
        let frame = &picture.frames[0];
        assert_eq!(frame.width * 64, frame.height * 48);
        // A quarter turn clockwise brings the left side to the top.
        assert_near(pixel(&picture, frame.width / 2, frame.height / 8), [255, 0, 0], 6);
        assert_near(pixel(&picture, frame.width / 2, frame.height * 7 / 8), [0, 0, 255], 6);
    }
}

#[test]
fn an_embedded_colour_profile_is_used() {
    // What Display P3 calls (234, 51, 35) is the full red of sRGB.
    let image = RgbImage::from_pixel(64, 48, Rgb([234, 51, 35]));
    let (_dir, path) = file("p3.jpg", &encode(&image, None, Some(ColorProfile::new_display_p3().encode().unwrap())));
    for picture in [decode(&path, None), decode(&path, Some((32, 32))), decode_with_system(&path, None)] {
        assert_near(pixel(&picture.unwrap(), 10, 10), [255, 0, 0], 3);
    }
}

#[test]
fn a_preview_fits_its_box_and_is_never_enlarged() {
    for name in ["photo.jpg", "photo.png"] {
        let picture = decode(&media(name), Some((32, 32))).unwrap();
        assert_eq!((picture.frames[0].width, picture.frames[0].height), (32, 24));
        assert_eq!((picture.size, picture.detail), ((64, 48), Detail::Preview));
        assert_near(pixel(&picture, 16, 12), [0xC8, 0x64, 0x32], 6);
        let picture = decode(&media(name), Some((1000, 1000))).unwrap();
        assert_eq!((picture.frames[0].width, picture.detail), (64, Detail::Full));
    }
}

#[test]
fn transparent_colours_are_multiplied() {
    let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 100, 0, 128]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let (_dir, path) = file("glass.png", bytes.get_ref());
    assert_eq!(pixel(&decode(&path, None).unwrap(), 1, 1), [100, 50, 0, 128]);
}

#[test]
fn the_name_does_not_matter() {
    let photo = std::fs::read(media("photo.jpg")).unwrap();
    let (_dir, path) = file("photo.png", &photo);
    assert_eq!(decode(&path, None).unwrap().size, (64, 48));
    let (_dir, path) = file("照片 é 📷.jpg", &photo);
    assert_eq!(decode(&path, None).unwrap().size, (64, 48));
    assert_eq!(decode_with_system(&path, None).unwrap().size, (64, 48));
}

#[test]
fn a_camera_file_without_a_decoder_shows_its_preview() {
    let small = encode(&RgbImage::from_pixel(16, 12, Rgb([0, 255, 0])), None, None);
    // Its header says it is turned; the previews in it do not.
    let header = b"MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0".to_vec();
    let (_dir, path) = file("camera.nef", &[header, small, vec![7; 999], jpeg(None), vec![7; 99]].concat());
    let picture = decode(&path, None).unwrap();
    assert_eq!(picture.size, (48, 64));
    assert_near(pixel(&picture, 24, 8), [255, 0, 0], 6);
}

#[test]
fn broken_files_are_errors() {
    let png = std::fs::read(media("photo.png")).unwrap();
    let mut seed = 1u32;
    let noise: Vec<u8> = (0..4096)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        })
        .collect();
    for (name, bytes) in [("empty.jpg", &[][..]), ("half.png", &png[..png.len() / 2]), ("noise.jpg", &noise[..]), ("noise.nef", &noise[..])] {
        let (_dir, path) = file(name, bytes);
        for fit in [None, Some((100, 100))] {
            let error = decode(&path, fit).expect_err(name);
            assert!(!error.trim().is_empty(), "{name}");
        }
        let _ = dimensions(&path);
    }
    assert!(decode(Path::new("no such file.jpg"), None).is_err());
}

#[test]
fn a_camera_file_shows_its_large_preview_and_not_the_thumbnail_windows_finds() {
    let mut tiff = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(32, 24, image::Rgb([0, 0, 255])).write_to(&mut tiff, image::ImageFormat::Tiff).unwrap();
    for name in ["camera.nef", "camera.dng", "camera.cr2"] {
        let (_dir, path) = file(name, &[tiff.get_ref().clone(), jpeg(None), vec![7; 99]].concat());
        assert_eq!(decode(&path, None).unwrap().size, (64, 48), "{name}");
    }
    // Without a larger one, the small picture is better than none.
    let (_dir, path) = file("small.nef", tiff.get_ref());
    assert_eq!(decode(&path, None).unwrap().size, (32, 24));
}

#[test]
fn a_small_animation_with_an_enormous_frame_is_refused() {
    let side = 23_000u16.to_le_bytes();
    let mut gif = b"GIF89a\x0A\0\x0A\0\x80\0\0\0\0\0\xFF\xFF\xFF\x2C\0\0\0\0".to_vec();
    gif.extend([side, side].concat());
    gif.extend(b"\0\x02\x02\x4C\x01\0\x3B");
    let (_dir, path) = file("bomb.gif", &gif);
    let start = Instant::now();
    let error = decode(&path, None).unwrap_err();
    assert!(start.elapsed() < Duration::from_millis(100), "it took {:?}: {error}", start.elapsed());
    assert!(error.to_lowercase().contains("limit") || error.contains("too large"), "{error}");
}

#[test]
fn many_bytes_per_pixel_count_too() {
    let (_dir, path) = file("deep.png", &empty_png(22_000, 16));
    let error = decode(&path, None).unwrap_err();
    assert!(error.contains("too large"), "{error}");
}

/// A square RGBA PNG's header with its checksum, and nothing behind it.
fn empty_png(side: u32, bits: u8) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0DIHDR".to_vec();
    png.extend(side.to_be_bytes());
    png.extend(side.to_be_bytes());
    png.extend([bits, 6, 0, 0, 0]);
    let crc = png[12..].iter().fold(!0u32, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 })
    });
    png.extend((!crc).to_be_bytes());
    png.extend(b"\0\0\0\x04IDAT\0\0\0\0\0\0\0\0");
    png
}

#[test]
fn an_enormous_claim_is_refused_at_once() {
    let (_dir, path) = file("bomb.png", &empty_png(60_000, 8));
    let start = Instant::now();
    let error = decode(&path, None).unwrap_err();
    assert!(start.elapsed() < Duration::from_millis(100));
    assert!(error.contains("60000 x 60000"), "{error}");
}
