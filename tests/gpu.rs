//! The drawing layer, on a real device and a hidden window.

mod common;

use common::{HiddenWindow, pixel, quad};
use rustmedia::gpu::{ClipRect, Filter, Gpu};

fn near(actual: [u8; 4], expected: [u8; 3]) {
    let close = actual.iter().zip(expected).all(|(a, e)| a.abs_diff(e) <= 2);
    assert!(close, "{actual:?} is not about {expected:?}");
}

#[test]
fn textures_blend_over_each_other() {
    let window = HiddenWindow::new(64, 64);
    let mut gpu = window.gpu();
    let red = gpu.create_texture(2, 2, &[255, 0, 0, 255].repeat(4), false).unwrap();
    let white = gpu.create_texture(1, 1, &[255; 4], false).unwrap();
    gpu.begin_frame([0.0, 0.0, 0.0, 1.0]).unwrap();
    let (v, i) = quad(0.0, 0.0, 32.0, 64.0, [255; 4]);
    gpu.draw(red, &v, &i, None, Filter::Linear);
    // half transparent white: premultiplied, so every channel is 128
    let (v, i) = quad(0.0, 0.0, 64.0, 64.0, [128; 4]);
    gpu.draw(white, &v, &i, None, Filter::Linear);
    let pixels = gpu.read_back().unwrap();
    near(pixel(&pixels, 64, 16, 32), [255, 128, 128]);
    near(pixel(&pixels, 64, 48, 32), [128, 128, 128]);
    gpu.present().unwrap();
}

#[test]
fn a_clip_limits_drawing_and_a_resize_keeps_textures() {
    let window = HiddenWindow::new(64, 64);
    let mut gpu = window.gpu();
    let texture = gpu.create_texture(4, 4, &[0; 64], false).unwrap();
    gpu.update_texture(texture, 0, 0, 4, 4, &[255; 64]).unwrap();
    gpu.resize(100, 50).unwrap();
    gpu.begin_frame([0.0, 0.0, 0.0, 1.0]).unwrap();
    let (v, i) = quad(0.0, 0.0, 100.0, 50.0, [255; 4]);
    gpu.draw(texture, &v, &i, Some(ClipRect { x: 10, y: 10, w: 20, h: 20 }), Filter::Nearest);
    let pixels = gpu.read_back().unwrap();
    assert_eq!(pixels.len(), 100 * 50 * 4);
    near(pixel(&pixels, 100, 15, 15), [255, 255, 255]);
    near(pixel(&pixels, 100, 35, 15), [0, 0, 0]);
}

#[test]
fn a_mipmapped_texture_drawn_small_is_its_average() {
    let window = HiddenWindow::new(16, 16);
    let mut gpu = window.gpu();
    // black and white columns: without mipmaps a small copy would be one or the other
    let stripes: Vec<u8> = (0..256 * 256).flat_map(|i| if i % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] }).collect();
    let texture = gpu.create_texture(256, 256, &stripes, true).unwrap();
    gpu.begin_frame([0.0, 0.0, 0.0, 1.0]).unwrap();
    let (v, i) = quad(0.0, 0.0, 16.0, 16.0, [255; 4]);
    gpu.draw(texture, &v, &i, None, Filter::Linear);
    let pixels = gpu.read_back().unwrap();
    near(pixel(&pixels, 16, 8, 8), [128, 128, 128]);
}

#[test]
fn a_texture_with_too_few_bytes_is_refused() {
    let window = HiddenWindow::new(16, 16);
    let mut gpu = window.gpu();
    assert!(gpu.create_texture(10, 10, &[0; 100], false).is_err());
    assert!(gpu.create_texture(0, 10, &[], false).is_err());
}
