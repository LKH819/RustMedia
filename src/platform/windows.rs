//! Windows' side of [`crate::platform`].

use std::time::Duration;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

/// How long ago this process was created. Zero if Windows does not say.
pub fn process_age() -> Duration {
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // SAFETY: the pointers are to live locals, and the handle is this process's own pseudo handle.
    unsafe {
        if GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user).is_err() {
            return Duration::ZERO;
        }
        // (FILETIME counts 100 ns steps)
        Duration::from_nanos(ticks(GetSystemTimePreciseAsFileTime()).saturating_sub(ticks(created)) * 100)
    }
}

/// Sends what the program prints to the terminal it was started from, if there was one. A windowed program has no output
/// of its own; output that was redirected to a file or a pipe stays there.
pub fn attach_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: no pointers. It fails when there is no terminal, which is fine.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}
