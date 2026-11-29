use ui::components::menu::next_enabled;

#[test]
fn arrows_skip_disabled_and_wrap() {
    let e = [false, true, false, true, true];
    assert_eq!(next_enabled(&e, None, 1), Some(1));
    assert_eq!(next_enabled(&e, None, -1), Some(4));
    assert_eq!(next_enabled(&e, Some(1), 1), Some(3));
    assert_eq!(next_enabled(&e, Some(4), 1), Some(1));
    assert_eq!(next_enabled(&e, Some(1), -1), Some(4));
    assert_eq!(next_enabled(&[false, false], Some(0), 1), None);
    assert_eq!(next_enabled(&[], None, 1), None);
}
