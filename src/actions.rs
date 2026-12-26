//! What a person can ask for, and the keys that ask for it.

use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::media::MediaKind;
use crate::settings::Settings;

/// Something to do. Keys, the mouse and the controls all end up here.
#[derive(Clone, Copy, Debug, PartialEq)]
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
    ChangeSettings(Settings),
    /// Opens the system's own page for it: a program may not make itself the default.
    ChooseDefaultApps,
}

/// One press of Shift + Left or Right, or one jump with the mouse, in seconds.
pub const SEEK_STEP: f64 = 5.0;
/// One press of Up or Down, or one notch of the wheel, of 100.
pub const VOLUME_STEP: f64 = 5.0;

/// What a key does while a file of this kind is shown.
pub fn action_for_key(key: &Key, modifiers: ModifiersState, kind: MediaKind) -> Option<Action> {
    let video = kind == MediaKind::Video;
    let shift = modifiers.shift_key();
    // Many keyboards type [ and ] with AltGr, which arrives as Ctrl and Alt together.
    let alt_gr = modifiers.control_key() && modifiers.alt_key();
    match key {
        Key::Character(typed) if video && (alt_gr || !(modifiers.control_key() || modifiers.alt_key())) => match typed.as_str() {
            "[" => return Some(Action::Slower),
            "]" => return Some(Action::Faster),
            _ => {}
        },
        _ => {}
    }
    if modifiers == ModifiersState::CONTROL && matches!(key, Key::Character(typed) if typed == ",") {
        return Some(Action::ToggleSettings);
    }
    if modifiers.control_key() || modifiers.alt_key() || modifiers.super_key() {
        return None;
    }
    match key {
        Key::Named(NamedKey::ArrowLeft) if shift => video.then_some(Action::SeekBy(-SEEK_STEP)),
        Key::Named(NamedKey::ArrowRight) if shift => video.then_some(Action::SeekBy(SEEK_STEP)),
        Key::Named(NamedKey::ArrowLeft) => Some(Action::Previous),
        Key::Named(NamedKey::ArrowRight) => Some(Action::Next),
        Key::Named(NamedKey::ArrowUp) if video => Some(Action::VolumeBy(VOLUME_STEP)),
        Key::Named(NamedKey::ArrowDown) if video => Some(Action::VolumeBy(-VOLUME_STEP)),
        Key::Named(NamedKey::ArrowUp) => Some(Action::Zoom { steps: 1.0, at: None }),
        Key::Named(NamedKey::ArrowDown) => Some(Action::Zoom { steps: -1.0, at: None }),
        Key::Named(NamedKey::Space) => video.then_some(Action::TogglePlay),
        Key::Named(NamedKey::Escape) => Some(Action::Back),
        Key::Character(typed) => match (typed.to_lowercase().as_str(), video) {
            ("f", _) => Some(Action::ToggleFullscreen),
            ("0", false) => Some(Action::Fit),
            ("1", false) => Some(Action::ActualSize),
            ("r", false) => Some(Action::Rotate(if shift { -1 } else { 1 })),
            ("a", true) => Some(Action::NextAudio),
            ("s", true) => Some(Action::NextSubtitle),
            ("m", true) => Some(Action::ToggleMute),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: ModifiersState = ModifiersState::empty();
    const SHIFT: ModifiersState = ModifiersState::SHIFT;

    /// What a key does on an image, and on a video.
    #[track_caller]
    fn check(key: Key, modifiers: ModifiersState, image: Option<Action>, video: Option<Action>) {
        assert_eq!(action_for_key(&key, modifiers, MediaKind::Image), image, "{key:?} on an image");
        assert_eq!(action_for_key(&key, modifiers, MediaKind::Video), video, "{key:?} on a video");
    }

    fn typed(text: &str) -> Key {
        Key::Character(text.into())
    }

    #[test]
    fn keys_do_what_the_design_says() {
        use Action::*;
        let named = Key::Named;
        let zoom = |steps| Some(Zoom { steps, at: None });
        check(named(NamedKey::Space), NONE, None, Some(TogglePlay));
        check(named(NamedKey::ArrowLeft), NONE, Some(Previous), Some(Previous));
        check(named(NamedKey::ArrowRight), NONE, Some(Next), Some(Next));
        check(named(NamedKey::ArrowLeft), SHIFT, None, Some(SeekBy(-5.0)));
        check(named(NamedKey::ArrowRight), SHIFT, None, Some(SeekBy(5.0)));
        check(named(NamedKey::ArrowUp), NONE, zoom(1.0), Some(VolumeBy(5.0)));
        check(named(NamedKey::ArrowDown), NONE, zoom(-1.0), Some(VolumeBy(-5.0)));
        check(typed("f"), NONE, Some(ToggleFullscreen), Some(ToggleFullscreen));
        check(typed("0"), NONE, Some(Fit), None);
        check(typed("1"), NONE, Some(ActualSize), None);
        check(typed("r"), NONE, Some(Rotate(1)), None);
        check(typed("R"), SHIFT, Some(Rotate(-1)), None);
        check(typed("["), NONE, None, Some(Slower));
        check(typed("]"), NONE, None, Some(Faster));
        check(typed("a"), NONE, None, Some(NextAudio));
        check(typed("s"), NONE, None, Some(NextSubtitle));
        check(typed("m"), NONE, None, Some(ToggleMute));
        check(named(NamedKey::Escape), NONE, Some(Back), Some(Back));
        check(typed(","), ModifiersState::CONTROL, Some(ToggleSettings), Some(ToggleSettings));
        check(typed(","), NONE, None, None);
    }

    #[test]
    fn other_programs_shortcuts_do_nothing() {
        check(typed("r"), ModifiersState::CONTROL, None, None);
        check(typed("f"), ModifiersState::ALT, None, None);
        check(typed("m"), ModifiersState::SUPER, None, None);
        // but AltGr + 8 is how a German keyboard types [
        check(typed("["), ModifiersState::CONTROL | ModifiersState::ALT, None, Some(Action::Slower));
    }
}
