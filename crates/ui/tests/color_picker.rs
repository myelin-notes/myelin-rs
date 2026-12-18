use ui::color_picker::{hsv_to_rgb, parse_hex, rgb_to_hsv, to_hex};

#[test]
fn rgb_survives_the_round_trip_through_hsv() {
    for (r, g, b) in (0..=255).step_by(15).flat_map(|r| {
        (0..=255)
            .step_by(17)
            .flat_map(move |g| (0..=255).step_by(51).map(move |b| (r, g, b)))
    }) {
        assert_eq!(hsv_to_rgb(rgb_to_hsv([r, g, b])), [r, g, b]);
    }
}

#[test]
fn hex_accepts_only_six_digits() {
    assert_eq!(parse_hex(" #0A1b2C "), Some([10, 27, 44]));
    assert_eq!(parse_hex("ff8000"), Some([255, 128, 0]));
    for bad in ["", "#fff", "+12345", "12345g", "#1234567"] {
        assert_eq!(parse_hex(bad), None, "{bad}");
    }
    assert_eq!(parse_hex(&to_hex([1, 2, 3])), Some([1, 2, 3]));
}
