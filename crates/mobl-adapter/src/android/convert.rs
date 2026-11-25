//! Pure Android `MotionEvent` / `KeyEvent` → gpui conversions, kept free of JNI so they unit-test on the host.

use std::{
    collections::HashMap,
    f32::consts::{FRAC_PI_2, TAU},
};

use gpui::{
    Autocapitalize, Capslock, HapticFeedbackStyle, Keystroke, Modifiers, MouseButton,
    TextInputAction, TextInputConfiguration, ThermalState, TouchId, TouchPhase, WindowAppearance,
};

/// `Configuration.uiMode`: the `UI_MODE_NIGHT_MASK` bits, `UI_MODE_NIGHT_YES` = 0x20.
pub(crate) fn appearance(ui_mode: i32) -> WindowAppearance {
    if ui_mode & 0x30 == 0x20 {
        WindowAppearance::Dark
    } else {
        WindowAppearance::Light
    }
}

/// `PowerManager.THERMAL_STATUS_*`: NONE 0, LIGHT 1, MODERATE 2, SEVERE 3, CRITICAL 4 and up.
pub(crate) fn thermal(status: i32) -> ThermalState {
    match status {
        ..=1 => ThermalState::Nominal,
        2 => ThermalState::Fair,
        3 => ThermalState::Serious,
        _ => ThermalState::Critical,
    }
}

pub(crate) fn haptic(style: HapticFeedbackStyle) -> &'static str {
    match style {
        HapticFeedbackStyle::Generic => "generic",
        HapticFeedbackStyle::Alignment => "alignment",
        HapticFeedbackStyle::LevelChange => "levelChange",
    }
}

/// Pointer phases as `MoblBridge.TOUCH_*` sends them.
pub(crate) fn phase(phase: i32) -> Option<TouchPhase> {
    Some(match phase {
        0 => TouchPhase::Started,
        1 => TouchPhase::Moved,
        2 => TouchPhase::Ended,
        3 => TouchPhase::Cancelled,
        _ => return None,
    })
}

// MotionEvent.TOOL_TYPE_STYLUS and TOOL_TYPE_ERASER.
const TOOL_STYLUS: i32 = 2;
pub(crate) const TOOL_ERASER: i32 = 4;

pub(crate) fn is_stylus(tool: i32) -> bool {
    tool == TOOL_STYLUS || tool == TOOL_ERASER
}

pub(crate) fn pressure(pressure: f32) -> f32 {
    pressure.clamp(0.0, 1.0)
}

/// `AXIS_TILT` is the angle from the screen's perpendicular (0 = upright, π/2 = flat);
/// `PenSample.altitude` is the angle from the screen (0 = flat).
pub(crate) fn altitude(tilt: f32) -> f32 {
    (FRAC_PI_2 - tilt).clamp(0.0, FRAC_PI_2)
}

/// `AXIS_ORIENTATION` is in `-π..=π`, 0 = pointing up the screen, positive clockwise.
/// UIKit's `azimuthAngle(in:)` (and `PenSample.azimuth`) is 0 = +x, clockwise with y down, `0..2π`.
/// Both are clockwise on screen and Android's 0 (up) is UIKit's 3π/2, so azimuth = orientation - π/2.
/// Assumes both mean the same physical direction; check with a real stylus.
pub(crate) fn azimuth(orientation: f32) -> f32 {
    let azimuth = (orientation - FRAC_PI_2).rem_euclid(TAU);
    // Tiny negative angles round up to exactly 2π.
    if azimuth >= TAU { 0.0 } else { azimuth }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Contact {
    pub(crate) id: TouchId,
    /// A stylus contact that started inside `pen::captures`: all of it goes to the pen stream.
    pub(crate) pen: bool,
}

/// Live contacts by Android pointer id, which Android reuses once a pointer lifts.
#[derive(Default)]
pub(crate) struct Contacts {
    next: u64,
    active: HashMap<i32, Contact>,
}

impl Contacts {
    /// A new contact; `TouchId`s are never reused, so gpui can't confuse an old touch with a new one.
    pub(crate) fn start(&mut self, pointer: i32, pen: bool) -> Contact {
        let contact = Contact {
            id: TouchId(self.next),
            pen,
        };
        self.next += 1;
        self.active.insert(pointer, contact);
        contact
    }

    pub(crate) fn get(&self, pointer: i32) -> Option<Contact> {
        self.active.get(&pointer).copied()
    }

    pub(crate) fn end(&mut self, pointer: i32) {
        self.active.remove(&pointer);
    }
}

pub(crate) fn mouse_button(button_state: i32) -> MouseButton {
    // MotionEvent.BUTTON_SECONDARY = 2, BUTTON_TERTIARY = 4.
    if button_state & 2 != 0 {
        MouseButton::Right
    } else if button_state & 4 != 0 {
        MouseButton::Middle
    } else {
        MouseButton::Left
    }
}

// KeyEvent.META_*_ON (the either-side aggregates).
const META_SHIFT: i32 = 0x1;
const META_ALT: i32 = 0x2;
const META_CTRL: i32 = 0x1000;
const META_META: i32 = 0x10000;
const META_CAPS_LOCK: i32 = 0x100000;

pub(crate) fn modifiers(meta: i32) -> Modifiers {
    Modifiers {
        control: meta & META_CTRL != 0,
        alt: meta & META_ALT != 0,
        shift: meta & META_SHIFT != 0,
        platform: meta & META_META != 0,
        function: false,
    }
}

pub(crate) fn capslock(meta: i32) -> Capslock {
    Capslock {
        on: meta & META_CAPS_LOCK != 0,
    }
}

/// Shift, alt, ctrl, meta and caps lock keys (KeyEvent.KEYCODE_*): they only change modifiers.
pub(crate) fn is_modifier_key(code: i32) -> bool {
    matches!(code, 57 | 58 | 59 | 60 | 113 | 114 | 115 | 117 | 118)
}

/// gpui keystroke for a non-modifier key, with gpui's macOS key names. `chars` is
/// `getUnicodeChar(metaState)` and `base` is `getUnicodeChar(0)`; 0 means no character.
/// `None` for keys gpui has no use for (volume, media, ...), which belong to the system.
pub(crate) fn keystroke(code: i32, meta: i32, chars: u32, base: u32) -> Option<Keystroke> {
    let mut modifiers = modifiers(meta);
    let typing = !modifiers.control && !modifiers.platform;
    let named = |key: &str, key_char: Option<&str>| (key.to_string(), key_char.map(Into::into));
    let (key, key_char) = match code {
        66 | 160 => named("enter", Some("\n")),
        111 => named("escape", None),
        67 => named("backspace", None),
        61 => named("tab", Some("\t")),
        62 => named("space", Some(" ")),
        131..=142 => named(&format!("f{}", code - 130), None),
        124 => named("insert", None),
        122 => named("home", None),
        92 => named("pageup", None),
        112 => named("delete", None),
        123 => named("end", None),
        93 => named("pagedown", None),
        22 => named("right", None),
        21 => named("left", None),
        20 => named("down", None),
        19 => named("up", None),
        _ => {
            let chars = char::from_u32(chars).filter(|c| !c.is_control());
            let unmodified = char::from_u32(base)
                .filter(|c| !c.is_control())?
                .to_lowercase()
                .to_string();
            // As on macOS: shift-a stays "shift-a", but shift-1 becomes "!" with no shift.
            let key = match chars {
                Some(chars)
                    if modifiers.shift && !unmodified.chars().all(|c| c.is_ascii_lowercase()) =>
                {
                    modifiers.shift = false;
                    chars.to_string()
                }
                _ => unmodified,
            };
            (key, chars.map(String::from))
        }
    };
    Some(Keystroke {
        modifiers,
        key,
        key_char: key_char.filter(|_| typing),
    })
}

/// `EditorInfo.inputType`: always `TYPE_CLASS_TEXT`, plus flags from the configuration.
pub(crate) fn input_type(config: &TextInputConfiguration) -> i32 {
    const CLASS_TEXT: i32 = 0x1;
    const CAP_CHARACTERS: i32 = 0x1000;
    const CAP_WORDS: i32 = 0x2000;
    const CAP_SENTENCES: i32 = 0x4000;
    const AUTO_CORRECT: i32 = 0x8000;
    const MULTI_LINE: i32 = 0x2_0000;
    const NO_SUGGESTIONS: i32 = 0x8_0000;
    let mut flags = CLASS_TEXT
        | match config.autocapitalize {
            Autocapitalize::None => 0,
            Autocapitalize::Words => CAP_WORDS,
            Autocapitalize::Sentences => CAP_SENTENCES,
            Autocapitalize::Characters => CAP_CHARACTERS,
        };
    if config.autocorrect {
        flags |= AUTO_CORRECT;
    }
    if !config.suggestions {
        flags |= NO_SUGGESTIONS;
    }
    // Android shows an Enter key only for multi-line fields, and `Enter` asks for one.
    if config.input_action == TextInputAction::Enter {
        flags |= MULTI_LINE;
    }
    flags
}

/// `EditorInfo.imeOptions`: the action key, and never the fullscreen extract UI (gpui draws the field).
pub(crate) fn ime_options(config: &TextInputConfiguration) -> i32 {
    const NO_EXTRACT_UI: i32 = 0x1000_0000;
    const NO_FULLSCREEN: i32 = 0x0200_0000;
    NO_EXTRACT_UI
        | NO_FULLSCREEN
        | match config.input_action {
            TextInputAction::Unspecified => 0,
            TextInputAction::Enter => 1, // IME_ACTION_NONE
            TextInputAction::Go => 2,
            TextInputAction::Search => 3,
            TextInputAction::Send => 4,
            TextInputAction::Next => 5,
            TextInputAction::Done => 6,
            TextInputAction::Previous => 7,
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn system_state() {
        assert_eq!(appearance(0x21), WindowAppearance::Dark);
        assert_eq!(appearance(0x11), WindowAppearance::Light);
        assert_eq!(appearance(0x01), WindowAppearance::Light);
        assert_eq!(thermal(0), ThermalState::Nominal);
        assert_eq!(thermal(2), ThermalState::Fair);
        assert_eq!(thermal(6), ThermalState::Critical);
    }

    #[test]
    fn haptic_names() {
        assert_eq!(haptic(HapticFeedbackStyle::Generic), "generic");
        assert_eq!(haptic(HapticFeedbackStyle::LevelChange), "levelChange");
    }

    #[test]
    fn text_input_configuration() {
        let off = TextInputConfiguration::default();
        assert_eq!(input_type(&off), 0x1 | 0x8_0000);
        assert_eq!(ime_options(&off), 0x1200_0000);
        let on = TextInputConfiguration {
            autocorrect: true,
            autocapitalize: Autocapitalize::Sentences,
            suggestions: true,
            input_action: TextInputAction::Search,
        };
        assert_eq!(input_type(&on), 0x1 | 0x4000 | 0x8000);
        assert_eq!(ime_options(&on), 0x1200_0000 | 3);
        let enter = TextInputConfiguration {
            input_action: TextInputAction::Enter,
            ..on
        };
        assert_eq!(input_type(&enter) & 0x2_0000, 0x2_0000);
    }

    #[test]
    fn pressure_and_altitude() {
        assert_eq!(pressure(1.4), 1.0);
        assert_eq!(pressure(-0.1), 0.0);
        assert_eq!(pressure(0.25), 0.25);
        assert!(near(altitude(0.0), FRAC_PI_2));
        assert!(near(altitude(FRAC_PI_2), 0.0));
        assert!(near(altitude(0.3), FRAC_PI_2 - 0.3));
    }

    #[test]
    fn azimuth_maps_android_orientation_to_uikit() {
        assert!(near(azimuth(FRAC_PI_2), 0.0)); // right = +x
        assert!(near(azimuth(0.0), 1.5 * PI)); // up
        assert!(near(azimuth(PI), FRAC_PI_2)); // down = +y
        assert!(near(azimuth(-PI), FRAC_PI_2));
        assert!(near(azimuth(-FRAC_PI_2), PI)); // left
        let tiny = azimuth(FRAC_PI_2 - 1e-9);
        assert!((0.0..TAU).contains(&tiny), "{tiny}");
    }

    #[test]
    fn contacts_never_reuse_ids() {
        let mut contacts = Contacts::default();
        let pen = contacts.start(0, true);
        let finger = contacts.start(1, false);
        contacts.end(0);
        assert_eq!(contacts.get(0), None);
        assert_eq!(contacts.get(1), Some(finger));
        let again = contacts.start(0, false); // Android reuses pointer id 0
        assert!(pen.id != again.id && finger.id != again.id);
        assert!(pen.pen && !again.pen);
    }

    #[test]
    fn keystrokes() {
        let key = |code, meta, chars: char, base: char| {
            keystroke(code, meta, chars as u32, base as u32)
                .map(|k| (k.key, k.modifiers, k.key_char))
        };
        let expect = |key: &str, meta, key_char: Option<&str>| {
            Some((key.to_string(), modifiers(meta), key_char.map(String::from)))
        };
        // KEYCODE_A = 29, KEYCODE_1 = 8, KEYCODE_S = 47.
        assert_eq!(key(29, 0, 'a', 'a'), expect("a", 0, Some("a")));
        assert_eq!(key(29, META_CTRL, '\0', 'a'), expect("a", META_CTRL, None));
        assert_eq!(key(29, META_META, 'a', 'a'), expect("a", META_META, None));
        assert_eq!(
            key(29, META_SHIFT, 'A', 'a'),
            expect("a", META_SHIFT, Some("A"))
        );
        assert_eq!(key(8, META_SHIFT, '!', '1'), expect("!", 0, Some("!")));
        assert_eq!(
            key(47, META_ALT, 'ß', 's'),
            expect("s", META_ALT, Some("ß"))
        );
        assert_eq!(key(66, 0, '\n', '\n'), expect("enter", 0, Some("\n")));
        assert_eq!(key(62, 0, ' ', ' '), expect("space", 0, Some(" ")));
        assert_eq!(key(67, 0, '\0', '\0'), expect("backspace", 0, None));
        assert_eq!(key(21, 0, '\0', '\0'), expect("left", 0, None));
        assert_eq!(key(132, 0, '\0', '\0'), expect("f2", 0, None));
        assert_eq!(key(24, 0, '\0', '\0'), None); // KEYCODE_VOLUME_UP
    }

    #[test]
    fn modifier_state() {
        let m = modifiers(META_CTRL | META_META);
        assert!(m.control && m.platform && !m.shift && !m.alt);
        assert!(capslock(META_CAPS_LOCK).on && !capslock(META_SHIFT).on);
        assert!(is_modifier_key(113) && !is_modifier_key(29));
    }

    #[test]
    fn buttons_and_phases() {
        assert_eq!(mouse_button(1), MouseButton::Left);
        assert_eq!(mouse_button(2), MouseButton::Right);
        assert_eq!(mouse_button(4), MouseButton::Middle);
        assert_eq!(phase(2), Some(TouchPhase::Ended));
        assert_eq!(phase(9), None);
        assert!(is_stylus(TOOL_ERASER) && is_stylus(TOOL_STYLUS) && !is_stylus(1));
    }
}
