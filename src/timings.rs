//! `--timings`: how long each step of opening a file took.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// When the clock started, or `None` while timings are off.
static START: OnceLock<Option<Instant>> = OnceLock::new();

/// Turns the output on or off, once. The clock starts when the process was created, not now, so the time Windows
/// needed to load the program counts too.
pub fn init(enabled: bool) {
    let _ = START.set(enabled.then(|| {
        let now = Instant::now();
        now.checked_sub(crate::platform::process_age()).unwrap_or(now)
    }));
}

/// The time on the clock, or `None` while timings are off.
pub fn elapsed() -> Option<Duration> {
    START.get().copied().flatten().map(|start| start.elapsed())
}

/// Prints `name` with the time since the process started, when timings are on.
pub fn mark(name: &str) {
    if let Some(elapsed) = elapsed() {
        println!("{name}  {:.1} ms", elapsed.as_secs_f64() * 1000.0);
    }
}
