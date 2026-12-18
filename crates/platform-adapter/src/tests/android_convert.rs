use super::*;
use std::f32::consts::PI;

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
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
    let pen = contacts.start(0, Route::Pen);
    let finger = contacts.start(1, Route::Touch);
    contacts.end(0);
    assert_eq!(contacts.get(0), None);
    assert_eq!(contacts.get(1), Some(finger));
    let again = contacts.start(0, Route::Gpui); // Android reuses pointer id 0
    assert!(pen.id != again.id && finger.id != again.id);
    assert!(pen.route == Route::Pen && again.route == Route::Gpui);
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
