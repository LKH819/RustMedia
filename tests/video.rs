//! mpv through [`Player`], silent. Needs scripts/fetch-mpv.ps1 to have run.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustmedia::video::{Command, Player, PlayerState};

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
