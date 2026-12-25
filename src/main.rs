//! The program: reads the arguments and starts the app.
#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use rustmedia::app::{self, Options};

/// Reads the command line. An unknown option is an error, so a mistyped one is not opened as a file.
fn options(args: impl Iterator<Item = std::ffi::OsString>) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--timings") => options.timings = true,
            Some("--exit-after-first-frame") => options.exit_after_first_frame = true,
            Some("--mute") => options.mute = true,
            Some("--exit-after") => {
                let seconds = args.next().and_then(|s| s.to_str()?.parse().ok()).filter(|s: &f64| (0.0..1e6).contains(s));
                options.exit_after = Some(Duration::from_secs_f64(seconds.ok_or("--exit-after needs a number of seconds")?));
            }
            Some("--then") => options.then = Some(args.next().map(PathBuf::from).ok_or("--then needs a file")?),
            Some(other) if other.starts_with("--") => return Err(format!("unknown option {other}")),
            _ => options.file = Some(PathBuf::from(arg)),
        }
    }
    Ok(options)
}

fn main() -> ExitCode {
    let result = options(std::env::args_os().skip(1)).and_then(|options| {
        if options.timings {
            rustmedia::platform::attach_console();
        }
        rustmedia::timings::init(options.timings);
        app::run(options)
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            rustmedia::platform::attach_console();
            eprintln!("rustmedia: {message}");
            ExitCode::FAILURE
        }
    }
}
