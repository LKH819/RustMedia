//! The title bar and controls, drawn on a real device and a hidden window.

mod common;

use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;

use common::{HiddenWindow, pixel};
use rustmedia::actions::Action;
use rustmedia::gpu::Gpu;
use rustmedia::overlay::Overlay;
use rustmedia::settings::{Category, Settings};
use rustmedia::ui::{Panel, UiModel};
use rustmedia::video::{PlayerState, Track};

const SIZE: (u32, u32) = (800, 600);

fn draw(overlay: &mut Overlay, gpu: &mut dyn Gpu, model: &UiModel) -> Vec<Action> {
    gpu.begin_frame([1.0, 1.0, 1.0, 1.0]).unwrap();
    overlay.draw(gpu, SIZE, model).unwrap().0
}

fn model<'a>(name: &'a str, video: Option<&'a PlayerState>, opacity: f32) -> UiModel<'a> {
    UiModel { name, position: Some((1, 2)), image: None, video, turnable: true, jump: 5, error: None, settings: None, can_be_default: false, fullscreen: false, opacity }
}

#[test]
fn a_menu_opens_and_escape_closes_it() {
    let window = HiddenWindow::new(SIZE.0, SIZE.1);
    let mut gpu = window.gpu();
    let mut overlay = Overlay::new(Arc::new(|| {}));
    let track = Track { id: 1, title: "English".into(), selected: true };
    let video = PlayerState { duration: 60.0, subtitles: vec![track], ..PlayerState::default() };
    let shown = model("film.mkv", Some(&video), 1.0);
    draw(&mut overlay, &mut gpu, &shown);
    draw(&mut overlay, &mut gpu, &shown);
    let pixels = gpu.read_back().unwrap();
    assert!(pixel(&pixels, SIZE.0, 400, 18)[0] < 128, "there is a title bar");
    assert!(pixel(&pixels, SIZE.0, 400, 300)[0] > 250, "the middle is free");
    let at = |x, y| overlay.is_at(x, y);
    // (the title bar moves the window, so only its buttons count)
    assert_eq!([at(400.0, 590.0), at(30.0, 564.0), at(780.0, 18.0), at(400.0, 550.0), at(400.0, 18.0)], [true, true, true, false, false]);

    // The wheel changes the volume on the speaker and the percentage, down to the window's edge.
    let volume: Vec<i32> = (0..800).filter(|x| overlay.is_volume_at(*x as f32, 599.0)).collect();
    assert_eq!((volume.len(), volume[78] - volume[0]), (79, 78), "{volume:?}");
    assert!(volume[0] > 400 && !overlay.is_volume_at(volume[0] as f32, 550.0));

    // The list of subtitles is somewhere in the upper part of the settings.
    let panel = Panel { settings: Settings::default(), error: None, category: Category::Playback, catching: None, can_check: false, update: None };
    let shown = UiModel { settings: Some(panel), ..shown };
    draw(&mut overlay, &mut gpu, &shown);
    let opened = (80..200).step_by(10).any(|y| {
        overlay.pointer_moved(700.0, y as f32);
        for pressed in [true, false] {
            overlay.button(700.0, y as f32, pressed);
            draw(&mut overlay, &mut gpu, &shown);
        }
        overlay.menu_open()
    });
    assert!(opened);
    draw(&mut overlay, &mut gpu, &shown);
    assert!(overlay.menu_open(), "it stays open");
    overlay.close_menus();
    assert!(!overlay.menu_open(), "a second Escape has to close the window");
    draw(&mut overlay, &mut gpu, &shown);
    assert!(!overlay.menu_open());

    draw(&mut overlay, &mut gpu, &model("photo.jpg", None, 1.0));
    assert!(!(0..800).any(|x| overlay.is_volume_at(x as f32, 580.0)), "a photo has no volume");
    draw(&mut overlay, &mut gpu, &model("film.mkv", Some(&video), 0.0));
    assert!(!overlay.menu_open());
    assert!(pixel(&gpu.read_back().unwrap(), SIZE.0, 400, 18)[0] > 250, "nothing is left of it");
}

#[test]
fn a_chinese_name_gets_its_font() {
    let window = HiddenWindow::new(SIZE.0, SIZE.1);
    let mut gpu = window.gpu();
    let (sender, woken) = channel();
    let mut overlay = Overlay::new(Arc::new(move || sender.send(()).unwrap()));
    let shown = model("照片的名字.jpg", None, 1.0);
    draw(&mut overlay, &mut gpu, &shown);
    let boxes = gpu.read_back().unwrap();
    woken.recv_timeout(Duration::from_secs(10)).expect("the font is read");
    draw(&mut overlay, &mut gpu, &shown);
    draw(&mut overlay, &mut gpu, &shown);
    assert!(gpu.read_back().unwrap() != boxes);
    assert!(woken.recv_timeout(Duration::from_millis(200)).is_err(), "it is read once");
}
