//! mpv through [`Player`], silent. Needs scripts/fetch-mpv.ps1 to have run.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustmedia::gpu::{Filter, Gpu, TextureId};
use rustmedia::video::{Command, Player, PlayerState};
use rustmedia::view::View;

fn media(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media").join(name)
}

fn headless() -> Player {
    Player::load_for_tests(true, Arc::new(|| {}))
}

/// Waits for the state to become what a test needs.
fn wait_for(player: &Player, what: &str, done: impl Fn(&PlayerState) -> bool) -> PlayerState {
    let start = Instant::now();
    loop {
        let state = player.state();
        if done(&state) {
            return state;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no {what} after 10 s: {state:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn opened(state: &PlayerState) -> bool {
    state.error.is_some() || (state.size.is_some() && state.duration > 0.0 && state.playing)
}

#[test]
fn a_clip_reports_its_length_and_size() {
    let player = headless();
    player.send(Command::Open(media("clip.mp4")));
    let state = wait_for(&player, "clip", opened);
    assert_eq!(state.error, None);
    assert!((state.duration - 2.0).abs() < 0.1, "{}", state.duration);
    assert_eq!(state.size, Some((320, 180)));
}

#[test]
fn a_turned_clip_reports_the_size_it_is_shown_at() {
    let player = headless();
    player.send(Command::Open(media("turned.mp4")));
    let state = wait_for(&player, "clip", opened);
    assert_eq!(state.size, Some((180, 320)));
}

#[test]
fn tracks_are_listed_by_title() {
    let player = headless();
    player.send(Command::Open(media("tracks.mkv")));
    let state = wait_for(&player, "tracks", |s| opened(s) && !s.audio.is_empty());
    let titles: Vec<&str> = state.audio.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["English", "Commentary"]);
    assert_eq!(state.subtitles.len(), 1);
    assert_eq!(state.audio.iter().filter(|t| t.selected).count(), 1);
}

#[test]
fn a_clip_without_sound_opens() {
    let player = headless();
    player.send(Command::Open(media("silent.webm")));
    let state = wait_for(&player, "clip", opened);
    assert_eq!((state.error, state.audio.len()), (None, 0));
}

#[test]
fn a_name_in_any_language_opens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("影片 é 🎬.mp4");
    std::fs::copy(media("clip.mp4"), &path).unwrap();
    let player = headless();
    player.send(Command::Open(path));
    assert_eq!(wait_for(&player, "clip", opened).error, None);
}

#[test]
fn a_broken_file_is_an_error_and_the_next_one_still_opens() {
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("bad.mp4");
    std::fs::write(&bad, "this is not a video").unwrap();
    let player = headless();
    player.send(Command::Open(bad.clone()));
    wait_for(&player, "error", |s| s.error.is_some());
    player.send(Command::Open(media("clip.mp4")));
    let state = wait_for(&player, "clip", |s| s.size.is_some() && s.playing);
    assert_eq!(state.error, None);
    // the other way round and at once: the error is the last file's, never the one before it
    player.send(Command::Open(bad));
    player.send(Command::Open(media("clip.mp4")));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(player.state().error, None);
}

#[test]
fn pause_seek_volume_and_speed_follow_commands() {
    let player = headless();
    player.send(Command::Open(media("clip.mp4")));
    wait_for(&player, "clip", opened);
    player.send(Command::TogglePlay);
    wait_for(&player, "pause", |s| !s.playing);
    player.send(Command::SeekTo { seconds: 1.0, exact: true });
    wait_for(&player, "seek", |s| (s.position - 1.0).abs() < 0.05);
    player.send(Command::SetVolume(40.0));
    player.send(Command::SetMute(true));
    player.send(Command::SetSpeed(1.5));
    wait_for(&player, "settings", |s| s.volume == 40.0 && s.muted && s.speed == 1.5);
}

#[test]
fn the_end_is_reported_and_play_starts_again() {
    let player = headless();
    player.send(Command::Open(media("clip.mp4")));
    wait_for(&player, "clip", opened);
    wait_for(&player, "end", |s| s.ended && !s.playing);
    player.send(Command::TogglePlay);
    wait_for(&player, "restart", |s| !s.ended && s.playing && s.position < 1.0);
}

/// Draws the clip's newest frame, with a half transparent white square in the corner when `overlay`, and reads it back.
fn draw(gpu: &mut dyn Gpu, player: &mut Player, white: TextureId, overlay: bool) -> Vec<u8> {
    gpu.begin_frame([0.0, 0.0, 0.0, 1.0]).unwrap();
    player.render(&gpu.video_target()).unwrap();
    if overlay {
        let (vertices, indices) = common::quad(0.0, 0.0, 40.0, 40.0, [128; 4]);
        gpu.draw(white, &vertices, &indices, None, Filter::Linear);
    }
    let pixels = gpu.read_back().unwrap();
    gpu.present().unwrap();
    player.swapped();
    pixels
}

/// The first draw after a build may take seconds, while the driver compiles mpv's shaders. The short clip is over by then.
fn play_again_at_the_end(player: &Player) {
    if player.state().ended {
        player.send(Command::TogglePlay);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn video_is_drawn_with_an_overlay_on_top() {
    let window = common::HiddenWindow::new(320, 180);
    let mut gpu = window.gpu();
    let white = gpu.create_texture(1, 1, &[255; 4], false).unwrap();
    let mut player = Player::load_for_tests(false, Arc::new(|| {}));
    player.send(Command::Open(media("clip.mp4")));
    let start = Instant::now();
    while !player.ready() {
        assert!(start.elapsed() < Duration::from_secs(10), "mpv did not load: {:?}", player.state().error);
        std::thread::sleep(Duration::from_millis(1));
    }
    player.attach(&gpu.video_target()).unwrap();
    let next_frame = |player: &Player| {
        let start = Instant::now();
        while !player.frame_ready() {
            assert!(start.elapsed() < Duration::from_secs(10), "no frame: {:?}", player.state());
            play_again_at_the_end(player);
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    next_frame(&player);
    let first = draw(&mut gpu, &mut player, white, false);
    let centre = common::pixel(&first, 320, 160, 90);
    assert!(centre[..3].iter().any(|&c| c > 30), "the centre is black: {centre:?}");
    // (the same frame again, unless a new one came: the overlay is much stronger than the difference)
    let covered = draw(&mut gpu, &mut player, white, true);
    let sum = |pixels: &[u8]| (0..40).flat_map(|y| (0..40).map(move |x| (x, y))).map(|(x, y)| common::pixel(pixels, 320, x, y)[..3].iter().map(|&c| u64::from(c)).sum::<u64>()).sum::<u64>();
    assert!(sum(&covered) > sum(&first) + 40 * 40 * 3 * 30, "no overlay: {} then {}", sum(&first), sum(&covered));

    std::thread::sleep(Duration::from_millis(500));
    next_frame(&player);
    let later = draw(&mut gpu, &mut player, white, false);
    let changed = first.iter().zip(&later).filter(|(a, b)| a.abs_diff(**b) > 20).count();
    assert!(changed > 1000, "the picture does not move: {changed}");

    // the window changes size while the video plays, and the surface goes before the player does
    gpu.resize(640, 360).unwrap();
    draw(&mut gpu, &mut player, white, true);
    player.detach();
}

#[test]
fn a_second_file_like_the_first_reports_everything_again() {
    let player = headless();
    player.send(Command::Open(media("clip.mp4")));
    let first = wait_for(&player, "first clip", opened);
    player.send(Command::Open(media("clip.mp4")));
    wait_for(&player, "closing", |s| s.size.is_none());
    let second = wait_for(&player, "second clip", opened);
    assert_eq!((second.size, second.duration, second.audio), (first.size, first.duration, first.audio));
}

/// Opening and closing must neither hang nor crash, also when the player goes in the middle of a video.
#[test]
fn twenty_players_open_and_close_on_one_device() {
    let window = common::HiddenWindow::new(320, 180);
    let mut gpu = window.gpu();
    let white = gpu.create_texture(1, 1, &[255; 4], false).unwrap();
    for round in 0..20 {
        let mut player = Player::load_for_tests(false, Arc::new(|| {}));
        player.send(Command::Open(media("clip.mp4")));
        let start = Instant::now();
        let mut frames = 0;
        while frames < 3 {
            assert!(start.elapsed() < Duration::from_secs(10), "round {round}: {:?}", player.state());
            if player.ready() && !player.attached() {
                player.attach(&gpu.video_target()).unwrap();
            }
            if player.frame_ready() {
                draw(&mut gpu, &mut player, white, true);
                frames += 1;
            }
            play_again_at_the_end(&player);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[test]
fn a_video_goes_on_after_the_graphics_device_was_replaced() {
    let window = common::HiddenWindow::new(320, 180);
    let mut gpu = window.gpu();
    let mut player = Player::load_for_tests(false, Arc::new(|| {}));
    player.send(Command::Open(media("clip.mp4")));
    let draw_until = |gpu: &mut rustmedia::gpu::d3d11::D3d11Gpu, player: &mut Player, what: &str, done: &dyn Fn(&PlayerState) -> bool| {
        let start = Instant::now();
        let white = gpu.create_texture(1, 1, &[255; 4], false).unwrap();
        while !done(&player.state()) {
            assert!(start.elapsed() < Duration::from_secs(10), "no {what}: {:?}", player.state());
            if player.ready() && !player.attached() {
                player.attach(&gpu.video_target()).unwrap();
            }
            if player.frame_ready() {
                draw(gpu, player, white, true);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    draw_until(&mut gpu, &mut player, "first second", &|s| s.size.is_some() && s.position > 0.8);
    player.detach();
    drop(gpu);
    let window = common::HiddenWindow::new(320, 180);
    let mut gpu = window.gpu();
    draw_until(&mut gpu, &mut player, "restart", &|s| s.size.is_none());
    draw_until(&mut gpu, &mut player, "rest", &|s| s.size.is_some() && (s.playing || s.ended));
    assert!(player.state().position > 0.7, "it started over at {}", player.state().position);
}

#[test]
fn a_video_that_was_left_before_mpv_was_ready_does_not_play() {
    let window = common::HiddenWindow::new(320, 180);
    let gpu = window.gpu();
    let mut player = Player::load_for_tests(false, Arc::new(|| {}));
    player.send(Command::Open(media("clip.mp4")));
    player.send(Command::Stop);
    let start = Instant::now();
    while !player.ready() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(1));
    }
    player.attach(&gpu.video_target()).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let state = player.state();
    assert!(state.path.is_none() && !state.playing, "{state:?}");
}

#[test]
fn a_video_is_zoomed_and_moved_and_the_next_one_is_whole_again() {
    let window = common::HiddenWindow::new(320, 180);
    let mut gpu = window.gpu();
    let mut player = Player::load_for_tests(false, Arc::new(|| {}));
    let white = gpu.create_texture(1, 1, &[255; 4], false).unwrap();
    // Draws until the picture is as it should be. Also while paused: mpv has to draw it anew by itself.
    let mut until = |player: &mut Player, what: &str, done: &dyn Fn(&[u8]) -> bool| {
        let start = Instant::now();
        loop {
            assert!(start.elapsed() < Duration::from_secs(10), "no {what}: {:?}", player.state());
            if player.ready() && !player.attached() {
                player.attach(&gpu.video_target()).unwrap();
            }
            if player.frame_ready() {
                let pixels = draw(&mut gpu, player, white, true);
                if done(&pixels) {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    // The clip has colour bars: red at the left, cyan at the right.
    let red = |p: [u8; 4]| p[0] > 150 && p[1] < 100 && p[2] < 100;
    let cyan = |p: [u8; 4]| p[0] < 100 && p[1] > 150 && p[2] > 150;
    // (away from what moves over them)
    let at = |pixels: &[u8], x, y| common::pixel(pixels, 320, x, y);
    let whole = |pixels: &[u8]| red(at(pixels, 10, 170)) && cyan(at(pixels, 310, 10));
    player.send(Command::Open(media("clip.mp4")));
    until(&mut player, "whole picture", &whole);
    player.send(Command::TogglePlay);
    let start = Instant::now();
    while player.state().playing {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(1));
    }
    // Eight times as large, first its lower left corner, then its upper right one: one bar fills the window.
    let edge = 0.5 - 0.5 / 8.0;
    player.send(Command::SetZoom(3.0, edge, -edge));
    until(&mut player, "red alone", &|pixels| [60, 160, 315].into_iter().all(|x| red(at(pixels, x, 90))));
    player.send(Command::SetZoom(3.0, -edge, edge));
    until(&mut player, "cyan alone", &|pixels| [60, 160, 315].into_iter().all(|x| cyan(at(pixels, x, 90))));
    player.send(Command::Open(media("clip.mp4")));
    until(&mut player, "whole picture again", &whole);

    // Turned while paused, the red bar is at the top and the cyan one at the bottom, with black beside the picture.
    player.send(Command::TogglePlay);
    let mut view = View::filling((320, 180), (320, 180));
    view.rotate(1);
    let black = |p: [u8; 4]| p[..3].iter().all(|&c| c < 30);
    let turned = |pixels: &[u8]| red(at(pixels, 115, 5)) && cyan(at(pixels, 205, 174)) && black(at(pixels, 20, 90)) && black(at(pixels, 300, 90));
    player.send(Command::SetTurns(view.turns()));
    until(&mut player, "turned picture", &turned);
    // Eight times as large, and dragged as far as it goes: the picture has to follow the mouse on both axes.
    while view.scale() < 0.5625 * 8.0 {
        view.zoom(1.0, (160.0, 90.0));
    }
    let mut drag = |player: &mut Player, what: &str, by: f32, done: &dyn Fn(&[u8]) -> bool| {
        view.pan(by, by);
        let (zoom, x, y) = view.for_mpv();
        player.send(Command::SetZoom(zoom, x, y));
        until(player, what, done);
    };
    drag(&mut player, "its upper left corner", 9999.0, &|pixels| [5, 50, 100].into_iter().all(|x| red(at(pixels, x, 90))));
    drag(&mut player, "its lower right corner", -9999.0, &|pixels| [220, 270, 315].into_iter().all(|x| cyan(at(pixels, x, 90))));
    player.send(Command::Open(media("clip.mp4")));
    until(&mut player, "upright picture", &whole);
}
