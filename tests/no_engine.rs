//! Without mpv. A program of its own, because it changes the environment.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustmedia::actions::Action;
use rustmedia::session::{Session, Shown};
use rustmedia::video::Player;

#[test]
fn a_missing_engine_is_said_and_images_still_work() {
    // SAFETY: this is the only test here, and no other thread runs yet.
    unsafe { std::env::set_var("RUSTMEDIA_MPV", "no such engine.dll") };
    let dir = tempfile::tempdir().unwrap();
    let media = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media");
    for (file, name) in [("clip.mp4", "1.mp4"), ("photo.jpg", "2.jpg"), ("clip.mp4", "3.mp4")] {
        std::fs::copy(media.join(file), dir.path().join(name)).unwrap();
    }
    let mut session = Session::new((800, 600), Arc::new(rustmedia::image::decode), Box::new(Player::load), Arc::new(|| {}));
    let wait_for = |session: &mut Session, what: &str, done: &dyn Fn(&Shown) -> bool| {
        let start = Instant::now();
        while !(done(session.shown()) && session.position().is_some()) {
            assert!(start.elapsed() < Duration::from_secs(5), "no {what}");
            session.update(Instant::now());
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let missing = |shown: &Shown| matches!(shown, Shown::Error(reason) if reason.contains("video engine is missing"));
    session.open(&dir.path().join("1.mp4"), Instant::now());
    wait_for(&mut session, "message", &missing);
    session.act(Action::Next, Instant::now());
    wait_for(&mut session, "image", &|shown| matches!(shown, Shown::Image(_)));
    session.act(Action::Next, Instant::now());
    wait_for(&mut session, "message for the second video", &missing);
}
