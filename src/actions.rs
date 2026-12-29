//! What a person can ask for.

use crate::settings::{Category, Settings};

/// Something to do. Keys, the mouse and the controls all end up here.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // (only a few exist at a time, and copying them is simple)
pub enum Action {
    Previous,
    Next,
    /// In when positive. `at` is the place in the window that stays where it is, the middle when `None`.
    Zoom { steps: f32, at: Option<(f32, f32)> },
    Fit,
    ActualSize,
    /// The whole picture, or its actual size with the place `at` staying where it is.
    ToggleFit { at: (f32, f32) },
    /// Clockwise quarter turns.
    Rotate(i32),
    TogglePlay,
    /// 1 is forward and -1 back, by as many seconds as the settings say. The window makes a [`Action::SeekBy`] of it.
    Jump(i32),
    /// Seconds, backwards when negative.
    SeekBy(f64),
    /// Not `exact` is quicker, for while the timeline is dragged.
    SeekTo { seconds: f64, exact: bool },
    /// Of 100, quieter when negative.
    VolumeBy(f64),
    ToggleMute,
    Slower,
    Faster,
    NextAudio,
    NextSubtitle,
    SelectAudio(i64),
    SelectSubtitle(Option<i64>),
    ToggleFullscreen,
    /// Leaves fullscreen, or closes the window.
    Back,
    Minimize,
    ToggleMaximize,
    Close,
    /// Opens or closes the settings panel.
    ToggleSettings,
    /// Another tab of it.
    ShowCategory(Category),
    /// The next key that is pressed is for the shortcut at this place in [`crate::keys::SHORTCUTS`]. With `None` it is a key like any other.
    CatchKey(Option<usize>),
    ChangeSettings(Settings),
    /// Opens the system's own page for it: a program may not make itself the default.
    ChooseDefaultApps,
    CheckForUpdates,
}

/// One press of a key, or one notch of the wheel, of 100.
pub const VOLUME_STEP: f64 = 5.0;
