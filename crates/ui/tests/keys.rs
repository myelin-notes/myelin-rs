use std::time::{Duration, Instant};

use gpui::SharedString;
use ui::{controls::slider_key, menu_step, radio_step};

#[test]
fn radio_groups_wrap_at_both_ends() {
    assert_eq!(radio_step("right", 2, 3), Some(0));
    assert_eq!(radio_step("left", 0, 3), Some(2));
    assert_eq!(radio_step("down", 0, 3), Some(1));
    assert_eq!(
        (radio_step("home", 2, 3), radio_step("end", 0, 3)),
        (Some(0), Some(2))
    );
    assert_eq!(radio_step("a", 0, 3), None);
}

#[test]
fn menus_type_ahead_within_a_second() {
    let labels: Vec<SharedString> =
        ["Alpha", "Beta", "Bravo", "Charlie"].map(Into::into).into();
    let t0 = Instant::now();
    let mut buf = None;
    let mut step = |key: &str, cur, at: u64| {
        menu_step(
            key,
            Some(key),
            cur,
            &labels,
            &mut buf,
            t0 + Duration::from_millis(at),
        )
    };
    assert_eq!(step("b", Some(0), 0), Some(1));
    // A repeated letter cycles.
    assert_eq!(step("b", Some(1), 100), Some(2));
    // A longer prefix searches from the current item, so it can move on or stay.
    assert_eq!(step("b", Some(2), 2000), Some(1));
    assert_eq!(step("r", Some(1), 2100), Some(2));
    // After a pause the buffer starts over.
    assert_eq!(step("c", Some(2), 5000), Some(3));
    assert_eq!(
        menu_step("down", None, Some(3), &labels, &mut None, t0),
        Some(0)
    );
    assert_eq!(menu_step("up", None, None, &labels, &mut None, t0), Some(3));
}

#[test]
fn slider_keys_step_page_and_clamp() {
    assert_eq!(slider_key("right", 5., 0., 10., 1.), Some(6.));
    assert_eq!(slider_key("down", 0.5, 0., 10., 1.), Some(0.));
    assert_eq!(slider_key("pageup", 5., 0., 100., 1.), Some(15.));
    assert_eq!(slider_key("pagedown", 5., 0., 100., 1.), Some(0.));
    assert_eq!(
        (
            slider_key("home", 5., 2., 9., 1.),
            slider_key("end", 5., 2., 9., 1.)
        ),
        (Some(2.), Some(9.))
    );
    assert_eq!(slider_key("right", 0., 0., 1., 0.), Some(0.01));
    assert_eq!(slider_key("x", 0., 0., 1., 0.), None);
}
