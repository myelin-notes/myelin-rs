//! Pure UIKit → gpui conversions, kept free of objc2 so they unit-test on the host.

use std::{collections::HashMap, f32::consts::TAU};

use gpui::{Autocapitalize, Keystroke, Modifiers, TextInputAction, TouchId, TouchPhase};

/// `UITextAutocapitalizationType` raw value.
pub(crate) fn autocapitalization_type(autocapitalize: Autocapitalize) -> isize {
    match autocapitalize {
        Autocapitalize::None => 0,
        Autocapitalize::Words => 1,
        Autocapitalize::Sentences => 2,
        Autocapitalize::Characters => 3,
    }
}

/// `UIReturnKeyType` raw value. UIKit has no "previous" key, and "enter" is its default key.
pub(crate) fn return_key_type(action: TextInputAction) -> isize {
    match action {
        TextInputAction::Unspecified | TextInputAction::Enter | TextInputAction::Previous => 0,
        TextInputAction::Go => 1,
        TextInputAction::Next => 4,
        TextInputAction::Search => 6,
        TextInputAction::Send => 7,
        TextInputAction::Done => 9,
    }
}

/// `UITouch.azimuthAngle(in:)` is `-π..=π`; `PenSample.azimuth` is `0..2π`.
pub(crate) fn azimuth(radians: f64) -> f32 {
    let azimuth = radians.rem_euclid(std::f64::consts::TAU) as f32;
    // Tiny negative angles round up to exactly 2π.
    if azimuth >= TAU { 0.0 } else { azimuth }
}

/// `force / maximumPossibleForce` in `0..=1`; `None` when the hardware reports no force.
pub(crate) fn normalized_force(force: f64, maximum: f64) -> Option<f32> {
    (maximum > 0.0).then(|| (force / maximum).clamp(0.0, 1.0) as f32)
}

/// Phase of the `index`th of `count` coalesced samples delivered with one UITouch event:
/// only the first sample of a begin and the last of an end/cancel carry that phase.
pub(crate) fn coalesced_phase(phase: TouchPhase, index: usize, count: usize) -> TouchPhase {
    match phase {
        TouchPhase::Started if index > 0 => TouchPhase::Moved,
        TouchPhase::Ended | TouchPhase::Cancelled if index + 1 < count => TouchPhase::Moved,
        phase => phase,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Contact {
    pub(crate) id: TouchId,
    /// A pen contact that started inside `pen::captures`: all of it goes to the pen stream.
    pub(crate) pen: bool,
}

/// Live contacts by UITouch identity, which UIKit keeps for a touch's whole lifetime.
#[derive(Default)]
pub(crate) struct Contacts {
    next: u64,
    active: HashMap<usize, Contact>,
}

impl Contacts {
    /// A new contact; ids are never reused, so gpui can't confuse an old touch with a new one.
    pub(crate) fn start(&mut self, touch: usize, pen: bool) -> Contact {
        let contact = Contact {
            id: TouchId(self.next),
            pen,
        };
        self.next += 1;
        self.active.insert(touch, contact);
        contact
    }

    pub(crate) fn get(&self, touch: usize) -> Option<Contact> {
        self.active.get(&touch).copied()
    }

    pub(crate) fn end(&mut self, touch: usize) {
        self.active.remove(&touch);
    }
}

// UIKeyModifierFlags.
pub(crate) const ALPHA_SHIFT: isize = 1 << 16;
const SHIFT: isize = 1 << 17;
const CONTROL: isize = 1 << 18;
const ALTERNATE: isize = 1 << 19;
const COMMAND: isize = 1 << 20;

pub(crate) fn modifiers(flags: isize) -> Modifiers {
    Modifiers {
        control: flags & CONTROL != 0,
        alt: flags & ALTERNATE != 0,
        shift: flags & SHIFT != 0,
        platform: flags & COMMAND != 0,
        function: false,
    }
}

/// The modifier flag a modifier key (UIKeyboardHIDUsage) drives, if it is one.
fn modifier_flag(hid: isize) -> Option<isize> {
    match hid {
        0xe0 | 0xe4 => Some(CONTROL),
        0xe1 | 0xe5 => Some(SHIFT),
        0xe2 | 0xe6 => Some(ALTERNATE),
        0xe3 | 0xe7 => Some(COMMAND),
        0x39 => Some(ALPHA_SHIFT),
        _ => None,
    }
}

/// `flags` after a modifier key press or release: UIKit's flags on a modifier key's own event
/// don't reliably include (on press) or exclude (on release) that key. Caps lock is a toggle,
/// so its flag is left as reported.
pub(crate) fn modifier_key_flags(hid: isize, down: bool, flags: isize) -> Option<isize> {
    let flag = modifier_flag(hid)?;
    Some(match flag {
        ALPHA_SHIFT => flags,
        flag if down => flags | flag,
        flag => flags & !flag,
    })
}

/// gpui keystroke for a non-modifier key, with gpui's macOS key names. `characters` and
/// `characters_ignoring_modifiers` are UIKey's.
pub(crate) fn keystroke(
    hid: isize,
    flags: isize,
    characters: &str,
    characters_ignoring_modifiers: &str,
) -> Keystroke {
    let mut modifiers = modifiers(flags);
    let typing = !modifiers.control && !modifiers.platform;
    let named = |key: &str, key_char: Option<&str>| (key.to_string(), key_char.map(Into::into));
    let (key, key_char) = match hid {
        0x28 | 0x58 => named("enter", Some("\n")),
        0x29 => named("escape", None),
        0x2a => named("backspace", None),
        0x2b => named("tab", Some("\t")),
        0x2c => named("space", Some(" ")),
        0x3a..=0x45 => named(&format!("f{}", hid - 0x3a + 1), None),
        0x68..=0x73 => named(&format!("f{}", hid - 0x68 + 13), None),
        0x49 => named("insert", None),
        0x4a => named("home", None),
        0x4b => named("pageup", None),
        0x4c => named("delete", None),
        0x4d => named("end", None),
        0x4e => named("pagedown", None),
        0x4f => named("right", None),
        0x50 => named("left", None),
        0x51 => named("down", None),
        0x52 => named("up", None),
        _ => {
            let unmodified = characters_ignoring_modifiers.to_lowercase();
            // As on macOS: shift-a stays "shift-a", but shift-1 becomes "!" with no shift.
            let key = if modifiers.shift
                && !unmodified.chars().all(|c| c.is_ascii_lowercase())
                && !characters.is_empty()
            {
                modifiers.shift = false;
                characters.to_string()
            } else {
                unmodified
            };
            (key, Some(characters.to_string()).filter(|c| !c.is_empty()))
        }
    };
    Keystroke {
        modifiers,
        key,
        key_char: key_char.filter(|_| typing),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    #[test]
    fn azimuth_is_normalized() {
        assert_eq!(azimuth(0.0), 0.0);
        assert!((azimuth(-std::f64::consts::FRAC_PI_2) - 1.5 * PI).abs() < 1e-6);
        assert!((azimuth(std::f64::consts::PI) - PI).abs() < 1e-6);
        assert!((azimuth(-std::f64::consts::PI) - PI).abs() < 1e-6);
        let tiny = azimuth(-1e-17);
        assert!((0.0..TAU).contains(&tiny), "{tiny}");
    }

    #[test]
    fn force_is_clamped() {
        assert_eq!(normalized_force(2.0, 4.0), Some(0.5));
        assert_eq!(normalized_force(5.0, 4.0), Some(1.0));
        assert_eq!(normalized_force(-1.0, 4.0), Some(0.0));
        assert_eq!(normalized_force(1.0, 0.0), None);
    }

    #[test]
    fn coalesced_phases() {
        use TouchPhase::*;
        let phases = |phase, count| -> Vec<_> {
            (0..count)
                .map(|i| coalesced_phase(phase, i, count))
                .collect()
        };
        assert_eq!(phases(Started, 3), [Started, Moved, Moved]);
        assert_eq!(phases(Moved, 2), [Moved, Moved]);
        assert_eq!(phases(Ended, 3), [Moved, Moved, Ended]);
        assert_eq!(phases(Cancelled, 1), [Cancelled]);
    }

    #[test]
    fn pen_routing_is_decided_at_contact_start() {
        use gpui::{Bounds, point, px, size};
        crate::pen::set_capture_region(Some(Bounds::new(
            point(px(0.), px(0.)),
            size(px(100.), px(100.)),
        )));
        let inside = point(px(50.), px(50.));
        let outside = point(px(150.), px(50.));
        let routes = |pencil: bool, at| pencil && crate::pen::captures(at);
        assert!(routes(true, inside));
        assert!(!routes(true, outside));
        assert!(!routes(false, inside));

        let mut contacts = Contacts::default();
        let pen = contacts.start(1, routes(true, inside));
        crate::pen::set_capture_region(None);
        // Later phases look the contact up, whatever the region or position is by then.
        assert_eq!(contacts.get(1), Some(pen));
        assert!(pen.pen);
        let finger = contacts.start(2, false);
        contacts.end(1);
        assert_eq!(contacts.get(1), None);
        let again = contacts.start(1, false);
        assert!(pen.id != finger.id && again.id != pen.id && again.id != finger.id);
    }

    #[test]
    fn keystrokes() {
        let key = |hid, flags, chars: &str, ignoring: &str| {
            let k = keystroke(hid, flags, chars, ignoring);
            (k.key, k.modifiers, k.key_char)
        };
        let expect = |key: &str, flags, key_char: Option<&str>| {
            (
                key.to_string(),
                modifiers(flags),
                key_char.map(String::from),
            )
        };
        // HID 0x04 is "a", 0x16 "s", 0x1e "1".
        assert_eq!(key(0x04, 0, "a", "a"), expect("a", 0, Some("a")));
        assert_eq!(key(0x04, COMMAND, "a", "a"), expect("a", COMMAND, None));
        assert_eq!(key(0x04, SHIFT, "A", "a"), expect("a", SHIFT, Some("A")));
        assert_eq!(key(0x04, SHIFT, "A", "A"), expect("a", SHIFT, Some("A")));
        assert_eq!(key(0x1e, SHIFT, "!", "1"), expect("!", 0, Some("!")));
        assert_eq!(key(0x04, CONTROL, "\u{1}", "a"), expect("a", CONTROL, None));
        assert_eq!(
            key(0x16, ALTERNATE, "ß", "s"),
            expect("s", ALTERNATE, Some("ß"))
        );
        assert_eq!(key(0x28, 0, "\r", "\r"), expect("enter", 0, Some("\n")));
        assert_eq!(key(0x2c, 0, " ", " "), expect("space", 0, Some(" ")));
        assert_eq!(key(0x2a, 0, "\u{8}", "\u{8}"), expect("backspace", 0, None));
        assert_eq!(key(0x50, 0, "", ""), expect("left", 0, None));
        assert_eq!(key(0x3b, 0, "", ""), expect("f2", 0, None));
    }

    #[test]
    fn text_input_traits() {
        // UIKit raw values: .sentences = 2, .allCharacters = 3, .done = 9, .search = 6.
        assert_eq!(autocapitalization_type(Autocapitalize::Sentences), 2);
        assert_eq!(autocapitalization_type(Autocapitalize::Characters), 3);
        assert_eq!(return_key_type(TextInputAction::Done), 9);
        assert_eq!(return_key_type(TextInputAction::Search), 6);
        assert_eq!(return_key_type(TextInputAction::Unspecified), 0);
    }

    #[test]
    fn modifier_keys() {
        // Left command down, then up while UIKit still reports it.
        assert_eq!(modifier_key_flags(0xe3, true, 0), Some(COMMAND));
        assert_eq!(modifier_key_flags(0xe3, false, COMMAND), Some(0));
        assert_eq!(
            modifier_key_flags(0xe5, true, COMMAND),
            Some(COMMAND | SHIFT)
        );
        assert_eq!(
            modifier_key_flags(0x39, true, ALPHA_SHIFT),
            Some(ALPHA_SHIFT)
        );
        assert_eq!(modifier_key_flags(0x04, true, 0), None);
        assert!(modifiers(COMMAND | SHIFT).platform);
    }
}
