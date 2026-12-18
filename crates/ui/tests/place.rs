use ui::place_beside;

#[test]
fn bar_sits_above_then_flips_below_and_stays_inside() {
    let area = [0., 0., 400., 300.];
    assert_eq!(
        place_beside([100., 100., 100., 50.], area, [80., 30.], 12., 10.),
        [110., 60.]
    );
    assert_eq!(
        place_beside([100., 20., 100., 50.], area, [80., 30.], 12., 10.),
        [110., 80.],
        "no room above"
    );
    assert_eq!(
        place_beside([-50., 280., 40., 50.], area, [80., 30.], 12., 10.),
        [12., 240.],
        "clamped into the area"
    );
    assert_eq!(
        place_beside(
            [0., 100., 10., 10.],
            [0., 0., 50., 300.],
            [80., 30.],
            12.,
            10.
        ),
        [12., 60.],
        "wider than the area"
    );
}
