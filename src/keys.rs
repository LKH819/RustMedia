//! The shortcut keys: what each one can do, which ones the person chose, and how the file and the panel write them.

use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::actions::{Action, VOLUME_STEP};
use crate::media::MediaKind;

/// A key without what is held with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Code {
    /// What it types. A letter is a small one.
    Typed(char),
    /// One of [`NAMED`].
    Named(NamedKey),
}

/// The keys that type nothing and can be chosen, with their names. Esc always goes back, and
/// Backspace takes a key away, so neither is here.
const NAMED: [(NamedKey, &str); 25] = [
    (NamedKey::ArrowLeft, "Left"),
    (NamedKey::ArrowRight, "Right"),
    (NamedKey::ArrowUp, "Up"),
    (NamedKey::ArrowDown, "Down"),
    (NamedKey::Space, "Space"),
    (NamedKey::Enter, "Enter"),
    (NamedKey::Tab, "Tab"),
    (NamedKey::Insert, "Insert"),
    (NamedKey::Delete, "Delete"),
    (NamedKey::Home, "Home"),
    (NamedKey::End, "End"),
    (NamedKey::PageUp, "PageUp"),
    (NamedKey::PageDown, "PageDown"),
    (NamedKey::F1, "F1"),
    (NamedKey::F2, "F2"),
    (NamedKey::F3, "F3"),
    (NamedKey::F4, "F4"),
    (NamedKey::F5, "F5"),
    (NamedKey::F6, "F6"),
    (NamedKey::F7, "F7"),
    (NamedKey::F8, "F8"),
    (NamedKey::F9, "F9"),
    (NamedKey::F10, "F10"),
    (NamedKey::F11, "F11"),
    (NamedKey::F12, "F12"),
];

/// Characters that mean something else in the file, with their names there.
const SPELLED: [(char, &str); 3] = [('#', "Hash"), ('"', "Quote"), ('\'', "Apostrophe")];

/// The key that shortcuts are made with on this system, as the file and the panel write it.
pub const MAIN: &str = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };

/// Whether [`MAIN`] is held, and whether the key is that belongs to the system: the Windows key, or Ctrl on a Mac.
pub fn main_and_system(held: ModifiersState) -> (bool, bool) {
    let (ctrl, logo) = (held.control_key(), held.super_key());
    if cfg!(target_os = "macos") { (logo, ctrl) } else { (ctrl, logo) }
}

/// A key with what is held with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Combo {
    /// [`MAIN`].
    ctrl: bool,
    alt: bool,
    shift: bool,
    code: Code,
}

/// Whether Shift makes another letter of it, rather than another character altogether.
fn is_letter(typed: char) -> bool {
    typed.to_lowercase().ne(typed.to_uppercase())
}

/// A letter as it is on a key: the large one, if that leads back to the same letter.
fn on_key(typed: char) -> char {
    let mut large = typed.to_uppercase();
    large.next().filter(|large| large.to_lowercase().eq([typed])).unwrap_or(typed)
}

/// The name of one of [`NAMED`].
fn name_of(named: NamedKey) -> &'static str {
    NAMED.iter().find(|(other, _)| *other == named).map_or("", |(_, name)| name)
}

impl Combo {
    /// A key alone, for the defaults.
    const fn plain(code: Code) -> Combo {
        Combo { ctrl: false, alt: false, shift: false, code }
    }

    /// The one way to write what was pressed. `None` for what cannot be chosen.
    fn new(ctrl: bool, alt: bool, shift: bool, code: Code) -> Option<Combo> {
        let combo = Combo { ctrl, alt, shift, code };
        match code {
            Code::Typed(typed) if typed.is_whitespace() || typed.is_control() => None,
            Code::Typed(typed) if is_letter(typed) => {
                let mut small = typed.to_lowercase();
                let small = small.next().filter(|_| small.next().is_none()).unwrap_or(typed);
                Some(Combo { code: Code::Typed(small), ..combo })
            }
            // Where a keyboard needs Shift to type a character, Shift says nothing more. Many type [ and ] with AltGr, which
            // arrives as Ctrl and Alt together, or on a Mac with Option, which is Alt.
            Code::Typed(_) if cfg!(target_os = "macos") => Some(Combo { alt: false, shift: false, ..combo }),
            Code::Typed(_) => Some(Combo { ctrl: ctrl && !alt, alt: alt && !ctrl, shift: false, code }),
            // (these two are the system's: they close the window, and open its menu)
            Code::Named(NamedKey::F4 | NamedKey::Space) if alt => None,
            Code::Named(named) => NAMED.iter().any(|(other, _)| *other == named).then_some(combo),
        }
    }

    /// What was pressed. `None` for a key that cannot be chosen, such as Shift alone.
    fn of(key: &Key, held: ModifiersState) -> Option<Combo> {
        let code = match key {
            Key::Named(named) => Code::Named(*named),
            Key::Character(typed) => {
                let mut typed = typed.chars();
                Code::Typed(typed.next().filter(|_| typed.next().is_none())?)
            }
            _ => return None,
        };
        let (main, system) = main_and_system(held);
        if system { None } else { Combo::new(main, held.alt_key(), held.shift_key(), code) }
    }

    /// From the file: R, Shift+R, Ctrl+Left.
    fn parse(text: &str) -> Option<Combo> {
        let mut rest = text;
        let mut held = |name: &str| {
            let after = rest.get(..name.len()).filter(|start| start.eq_ignore_ascii_case(name)).and_then(|_| rest[name.len()..].strip_prefix('+'));
            let after = after.filter(|after| !after.is_empty());
            rest = after.unwrap_or(rest);
            after.is_some()
        };
        let (ctrl, alt, shift) = (held(MAIN), held("Alt"), held("Shift"));
        let mut typed = rest.chars();
        let code = match (typed.next()?, typed.next()) {
            (typed, None) => Code::Typed(typed),
            _ => {
                let named = NAMED.iter().find(|(_, name)| name.eq_ignore_ascii_case(rest)).map(|(named, _)| Code::Named(*named));
                let spelled = SPELLED.iter().find(|(_, name)| name.eq_ignore_ascii_case(rest)).map(|(typed, _)| Code::Typed(*typed));
                named.or(spelled)?
            }
        };
        // (Shift+1 would never be pressed: that types another character)
        Combo::new(ctrl, alt, shift, code).filter(|combo| (combo.ctrl, combo.alt, combo.shift) == (ctrl, alt, shift))
    }

    /// The parts, with this between them.
    fn join(self, between: &str, name: String) -> String {
        let held = [(self.ctrl, MAIN), (self.alt, "Alt"), (self.shift, "Shift")];
        let held = held.into_iter().filter(|(held, _)| *held).map(|(_, name)| name.to_owned());
        held.chain([name]).collect::<Vec<_>>().join(between)
    }

    /// For the file.
    fn text(self) -> String {
        let name = match self.code {
            Code::Typed(typed) => SPELLED.iter().find(|(other, _)| *other == typed).map_or_else(|| on_key(typed).to_string(), |(_, name)| (*name).to_owned()),
            Code::Named(named) => name_of(named).to_owned(),
        };
        self.join("+", name)
    }

    /// For the panel.
    pub fn label(self) -> String {
        let name = match self.code {
            Code::Typed(typed) => on_key(typed).to_string(),
            Code::Named(named) => name_of(named).to_owned(),
        };
        self.join(" + ", name)
    }
}

/// How the file writes an action without a key.
const NONE: &str = "none";

/// From the file. `None` when it makes no sense.
pub fn parse(text: &str) -> Option<Option<Combo>> {
    if text.eq_ignore_ascii_case(NONE) { Some(None) } else { Combo::parse(text).map(Some) }
}

/// For the file.
pub fn text(combo: Option<Combo>) -> String {
    combo.map_or_else(|| NONE.to_owned(), Combo::text)
}

/// Which files a shortcut does something to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    All,
    Images,
    Videos,
}

impl On {
    /// The panel's heading.
    pub fn label(self) -> &'static str {
        match self {
            On::All => "Photos and videos",
            On::Images => "Photos",
            On::Videos => "Videos",
        }
    }

    fn counts_for(self, kind: MediaKind) -> bool {
        match self {
            On::All => true,
            On::Images => kind == MediaKind::Image,
            On::Videos => kind == MediaKind::Video,
        }
    }

    /// Whether a key can only do one of the two.
    fn meets(self, other: On) -> bool {
        self == other || self == On::All || other == On::All
    }
}

/// Something a key can do.
pub struct Shortcut {
    /// In the file.
    pub key: &'static str,
    /// In the panel.
    pub name: &'static str,
    pub on: On,
    action: Action,
    /// Its key at first.
    first: Combo,
}

const fn shortcut(on: On, key: &'static str, name: &'static str, action: Action, first: Combo) -> Shortcut {
    Shortcut { key, name, on, action, first }
}

const fn typed(typed: char) -> Combo {
    Combo::plain(Code::Typed(typed))
}

const fn named(named: NamedKey) -> Combo {
    Combo::plain(Code::Named(named))
}

const fn with_shift(combo: Combo) -> Combo {
    Combo { shift: true, ..combo }
}

/// How many there are.
pub const COUNT: usize = 20;

/// All of them, in the panel's order.
pub const SHORTCUTS: [Shortcut; COUNT] = [
    shortcut(On::All, "key_previous_file", "Previous file", Action::Previous, named(NamedKey::ArrowLeft)),
    shortcut(On::All, "key_next_file", "Next file", Action::Next, named(NamedKey::ArrowRight)),
    shortcut(On::All, "key_rotate_right", "Rotate right", Action::Rotate(1), typed('r')),
    shortcut(On::All, "key_rotate_left", "Rotate left", Action::Rotate(-1), with_shift(typed('r'))),
    shortcut(On::All, "key_fullscreen", "Fullscreen", Action::ToggleFullscreen, typed('f')),
    shortcut(On::All, "key_settings", "Settings", Action::ToggleSettings, Combo { ctrl: true, ..typed(',') }),
    shortcut(On::Images, "key_zoom_in", "Zoom in", Action::Zoom { steps: 1.0, at: None }, named(NamedKey::ArrowUp)),
    shortcut(On::Images, "key_zoom_out", "Zoom out", Action::Zoom { steps: -1.0, at: None }, named(NamedKey::ArrowDown)),
    shortcut(On::Images, "key_fit", "Fit the window", Action::Fit, typed('0')),
    shortcut(On::Images, "key_actual_size", "Actual size", Action::ActualSize, typed('1')),
    shortcut(On::Videos, "key_play", "Play or pause", Action::TogglePlay, named(NamedKey::Space)),
    shortcut(On::Videos, "key_jump_back", "Jump back", Action::Jump(-1), with_shift(named(NamedKey::ArrowLeft))),
    shortcut(On::Videos, "key_jump_forward", "Jump forward", Action::Jump(1), with_shift(named(NamedKey::ArrowRight))),
    shortcut(On::Videos, "key_louder", "Louder", Action::VolumeBy(VOLUME_STEP), named(NamedKey::ArrowUp)),
    shortcut(On::Videos, "key_quieter", "Quieter", Action::VolumeBy(-VOLUME_STEP), named(NamedKey::ArrowDown)),
    shortcut(On::Videos, "key_mute", "Mute", Action::ToggleMute, typed('m')),
    shortcut(On::Videos, "key_slower", "Slower", Action::Slower, typed('[')),
    shortcut(On::Videos, "key_faster", "Faster", Action::Faster, typed(']')),
    shortcut(On::Videos, "key_next_audio", "Next audio track", Action::NextAudio, typed('a')),
    shortcut(On::Videos, "key_next_subtitle", "Next subtitle", Action::NextSubtitle, typed('s')),
];

/// The key of each of [`SHORTCUTS`], or none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keys(pub [Option<Combo>; COUNT]);

impl Default for Keys {
    fn default() -> Keys {
        Keys(SHORTCUTS.map(|shortcut| Some(shortcut.first)))
    }
}

impl Keys {
    /// What a key does while a file of this kind is shown.
    pub fn action(&self, key: &Key, held: ModifiersState, kind: MediaKind) -> Option<Action> {
        if *key == Key::Named(NamedKey::Escape) {
            // (nothing else can have it: there is always a way out)
            return (!(held.control_key() || held.alt_key() || held.super_key())).then_some(Action::Back);
        }
        let pressed = Combo::of(key, held)?;
        let mut all = SHORTCUTS.iter().zip(&self.0);
        all.find(|(shortcut, combo)| **combo == Some(pressed) && shortcut.on.counts_for(kind)).map(|(shortcut, _)| shortcut.action)
    }

    /// Gives the shortcut at this place in [`SHORTCUTS`] a key, or none. Whatever had the key for the same files loses it.
    pub fn set(&mut self, at: usize, combo: Option<Combo>) {
        for (other, theirs) in SHORTCUTS.iter().zip(&mut self.0) {
            if *theirs == combo && other.on.meets(SHORTCUTS[at].on) {
                *theirs = None;
            }
        }
        self.0[at] = combo;
    }
}

/// What a press means while the panel waits for a new key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caught {
    /// Nothing yet: Shift alone, say.
    Waiting,
    Cancelled,
    /// The new key, or none.
    Chosen(Option<Combo>),
}

/// See [`Caught`].
pub fn caught(key: &Key, held: ModifiersState) -> Caught {
    match key {
        Key::Named(NamedKey::Escape) => Caught::Cancelled,
        Key::Named(NamedKey::Backspace) => Caught::Chosen(None),
        _ => Combo::of(key, held).map_or(Caught::Waiting, |combo| Caught::Chosen(Some(combo))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO: ModifiersState = ModifiersState::empty();
    const SHIFT: ModifiersState = ModifiersState::SHIFT;
    /// [`MAIN`], and the key that is the system's.
    const CTRL: ModifiersState = if cfg!(target_os = "macos") { ModifiersState::SUPER } else { ModifiersState::CONTROL };
    const SYSTEM: ModifiersState = if cfg!(target_os = "macos") { ModifiersState::CONTROL } else { ModifiersState::SUPER };
    const ALT: ModifiersState = ModifiersState::ALT;

    fn typed(text: &str) -> Key {
        Key::Character(text.into())
    }

    fn at(key: &str) -> usize {
        SHORTCUTS.iter().position(|shortcut| shortcut.key == key).unwrap()
    }

    /// What a key does at first, on an image and on a video.
    #[track_caller]
    fn check(key: Key, held: ModifiersState, image: Option<Action>, video: Option<Action>) {
        assert_eq!(Keys::default().action(&key, held, MediaKind::Image), image, "{key:?} on an image");
        assert_eq!(Keys::default().action(&key, held, MediaKind::Video), video, "{key:?} on a video");
    }

    #[test]
    fn keys_do_what_the_design_says() {
        use Action::*;
        let named = Key::Named;
        let zoom = |steps| Some(Zoom { steps, at: None });
        check(named(NamedKey::Space), NO, None, Some(TogglePlay));
        check(named(NamedKey::ArrowLeft), NO, Some(Previous), Some(Previous));
        check(named(NamedKey::ArrowRight), NO, Some(Next), Some(Next));
        check(named(NamedKey::ArrowLeft), SHIFT, None, Some(Jump(-1)));
        check(named(NamedKey::ArrowRight), SHIFT, None, Some(Jump(1)));
        check(named(NamedKey::ArrowUp), NO, zoom(1.0), Some(VolumeBy(5.0)));
        check(named(NamedKey::ArrowDown), NO, zoom(-1.0), Some(VolumeBy(-5.0)));
        check(typed("f"), NO, Some(ToggleFullscreen), Some(ToggleFullscreen));
        check(typed("0"), NO, Some(Fit), None);
        check(typed("1"), NO, Some(ActualSize), None);
        check(typed("r"), NO, Some(Rotate(1)), Some(Rotate(1)));
        check(typed("R"), SHIFT, Some(Rotate(-1)), Some(Rotate(-1)));
        check(typed("["), NO, None, Some(Slower));
        check(typed("]"), NO, None, Some(Faster));
        check(typed("a"), NO, None, Some(NextAudio));
        check(typed("s"), NO, None, Some(NextSubtitle));
        check(typed("m"), NO, None, Some(ToggleMute));
        check(named(NamedKey::Escape), NO, Some(Back), Some(Back));
        check(typed(","), CTRL, Some(ToggleSettings), Some(ToggleSettings));
        check(typed(","), NO, None, None);
    }

    #[test]
    fn other_programs_shortcuts_do_nothing_and_keyboards_differ() {
        check(typed("r"), CTRL, None, None);
        check(typed("f"), ALT, None, None);
        check(typed("m"), SYSTEM, None, None);
        check(typed(","), SYSTEM, None, None);
        // AltGr + 8 is how a German keyboard types [, or on a Mac Option + 5, and a French one needs Shift for digits.
        let alt_gr = if cfg!(target_os = "macos") { ALT } else { CTRL | ALT };
        check(typed("["), alt_gr, None, Some(Action::Slower));
        check(typed("]"), alt_gr, None, Some(Action::Faster));
        check(typed("["), CTRL, None, None);
        check(typed("0"), SHIFT, Some(Action::Fit), None);
        // Caps Lock makes a large letter without Shift.
        check(typed("R"), NO, Some(Action::Rotate(1)), Some(Action::Rotate(1)));
    }

    #[test]
    fn a_chosen_key_works_and_is_taken_from_where_it_was() {
        let choose = |key: Key, held| match caught(&key, held) {
            Caught::Chosen(combo) => combo,
            other => panic!("{key:?}: {other:?}"),
        };
        let mut keys = Keys::default();
        // F was for fullscreen, on every file.
        keys.set(at("key_play"), choose(typed("f"), NO));
        assert_eq!(keys.action(&typed("f"), NO, MediaKind::Video), Some(Action::TogglePlay));
        assert_eq!(keys.action(&typed("f"), NO, MediaKind::Image), None);
        assert_eq!(keys.0[at("key_fullscreen")], None);
        assert_eq!(keys.action(&Key::Named(NamedKey::Space), NO, MediaKind::Video), None);
        // A photo's key and a video's can be the same, but one for both is taken from both.
        keys.set(at("key_fit"), choose(typed("f"), NO));
        assert_eq!(keys.action(&typed("f"), NO, MediaKind::Image), Some(Action::Fit));
        assert_eq!(keys.action(&typed("f"), NO, MediaKind::Video), Some(Action::TogglePlay));
        keys.set(at("key_next_file"), choose(typed("F"), NO));
        assert_eq!([keys.0[at("key_fit")], keys.0[at("key_play")]], [None, None]);
        assert_eq!(keys.action(&typed("f"), NO, MediaKind::Image), Some(Action::Next));
        // Choosing the key it has changes nothing, and taking one away touches no other.
        let before = keys;
        keys.set(at("key_next_file"), choose(typed("f"), NO));
        assert_eq!(keys, before);
        keys.set(at("key_mute"), choose(Key::Named(NamedKey::Backspace), NO));
        assert_eq!((keys.0[at("key_mute")], keys.0[at("key_louder")]), (None, before.0[at("key_louder")]));
    }

    #[test]
    fn some_keys_cannot_be_chosen() {
        assert_eq!(caught(&Key::Named(NamedKey::Escape), NO), Caught::Cancelled);
        for (key, held) in [
            (Key::Named(NamedKey::Shift), SHIFT),
            (Key::Named(NamedKey::Control), CTRL),
            (Key::Named(NamedKey::F4), ALT),
            (Key::Named(NamedKey::Space), ALT),
            (typed("r"), SYSTEM),
            (Key::Dead(Some('^')), NO),
        ] {
            assert_eq!(caught(&key, held), Caught::Waiting, "{key:?}");
        }
    }

    #[test]
    fn the_file_and_the_panel_write_keys_as_people_do() {
        const MAC: bool = cfg!(target_os = "macos");
        let pressed = |key: &Key, held| Combo::of(key, held).unwrap();
        for (key, held, file, panel) in [
            (typed("R"), SHIFT, "Shift+R", "Shift + R"),
            (typed(","), CTRL, "Ctrl+,", "Ctrl + ,"),
            (typed("+"), CTRL, "Ctrl++", "Ctrl + +"),
            (typed("+"), NO, "+", "+"),
            (typed("="), NO, "=", "="),
            (typed("#"), NO, "Hash", "#"),
            (typed("\""), SHIFT, "Quote", "\""),
            // (with Option a Mac types another character, so there it says nothing more)
            (typed("'"), ALT, if MAC { "Apostrophe" } else { "Alt+Apostrophe" }, if MAC { "'" } else { "Alt + '" }),
            (typed("f"), ALT, "Alt+F", "Alt + F"),
            (typed("é"), NO, "É", "É"),
            (typed("ß"), NO, "ß", "ß"),
            (Key::Named(NamedKey::ArrowLeft), CTRL | ALT | SHIFT, "Ctrl+Alt+Shift+Left", "Ctrl + Alt + Shift + Left"),
            (Key::Named(NamedKey::PageDown), NO, "PageDown", "PageDown"),
        ] {
            let combo = pressed(&key, held);
            let (file, panel) = (file.replace("Ctrl", MAIN), panel.replace("Ctrl", MAIN));
            assert_eq!((combo.text(), combo.label()), (file.clone(), panel));
            assert_eq!(parse(&file), Some(Some(combo)), "{file}");
        }
        assert_eq!((parse("NONE"), text(None).as_str()), (Some(None), "none"));
        assert_eq!(parse(&format!("{}+shift+left", MAIN.to_lowercase())), Some(Some(pressed(&Key::Named(NamedKey::ArrowLeft), CTRL | SHIFT))));
        for wrong in ["", " ", "Ctrl+", "Shift+1", "Ctrl+Alt+[", "Alt+F4", "Escape", "Backspace", "Hyper+R", "RR", "é+", "日本"] {
            assert_eq!(parse(&wrong.replace("Ctrl", MAIN)), None, "{wrong:?}");
        }
    }

    #[test]
    fn no_two_shortcuts_start_with_the_same_key_or_name() {
        for (at, one) in SHORTCUTS.iter().enumerate() {
            for other in &SHORTCUTS[at + 1..] {
                assert!(one.first != other.first || !one.on.meets(other.on), "{} and {}", one.key, other.key);
                assert_ne!(one.key, other.key);
            }
        }
        // (the panel writes a heading where this changes)
        assert!(SHORTCUTS.windows(2).filter(|two| two[0].on != two[1].on).count() == 2);
    }
}
