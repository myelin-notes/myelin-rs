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
    let routes = crate::touch::route;
    assert_eq!(routes(true, inside), Route::Pen);
    assert_eq!(routes(true, outside), Route::Gpui);
    // No touch region: fingers stay with gpui.
    assert_eq!(routes(false, inside), Route::Gpui);
    crate::touch::set_capture_region(Some(Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)))));
    assert_eq!(routes(false, inside), Route::Touch);
    assert_eq!(routes(false, outside), Route::Gpui);
    crate::touch::set_capture_region(None);

    let mut contacts = Contacts::default();
    let pen = contacts.start(1, Route::Pen);
    crate::pen::set_capture_region(None);
    // Later phases look the contact up, whatever the region or position is by then.
    assert_eq!(contacts.get(1), Some(pen));
    assert_eq!(pen.route, Route::Pen);
    let finger = contacts.start(2, Route::Gpui);
    contacts.end(1);
    assert_eq!(contacts.get(1), None);
    let again = contacts.start(1, Route::Gpui);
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
