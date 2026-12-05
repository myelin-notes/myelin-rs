use editor::session::{CustomColor, Phase, Session};
use myelin_core::{doc::Document, stroke::unpack};

fn draw(s: &mut Session, d: &mut Document, pressure: impl Fn(usize) -> f32) -> Vec<[u32; 2]> {
    let at = |i: usize| [10.0 + i as f32 * 4.0, 50.0 + (i as f32 * 0.7).sin() * 12.0];
    s.pointer(d, 1, Phase::Started, at(0), pressure(0), false);
    for i in 1..60 {
        s.pointer(d, 1, Phase::Moved, at(i), pressure(i), false);
    }
    s.pointer(d, 1, Phase::Ended, at(60), pressure(60), false);
    let layer = s.active_layer(d).unwrap();
    d.strokes(layer, 0).pop().unwrap()
}

#[test]
fn dashed_stroke_breaks_into_dashes() {
    let (mut d, mut s) = (Document::new(), Session::default());
    s.pen.dashed = true;
    let breaks = draw(&mut s, &mut d, |_| 0.5).iter().filter(|w| !unpack(**w).2).count();
    assert!(breaks > 2, "{breaks} dashes");
    let solid = draw(&mut Session::default(), &mut Document::new(), |_| 0.5).iter().filter(|w| !unpack(**w).2).count();
    assert_eq!(solid, 1);
}

#[test]
fn stroke_commits_with_pen_colour() {
    let (mut d, mut s) = (Document::new(), Session::default());
    s.pen.color = s.add_color([10, 200, 30]).unwrap();
    let pts = draw(&mut s, &mut d, |_| 0.5);
    assert!(pts.iter().all(|w| unpack(*w).1 == s.pen.color));
    s.pen.dashed = true;
    s.pen.color = 3;
    assert!(draw(&mut s, &mut d, |_| 0.5).iter().all(|w| unpack(*w).1 == 3));
}

#[test]
fn pressure_off_ignores_input_pressure() {
    let radii = |on: bool| {
        let mut s = Session::default();
        s.pen.pressure = on;
        let pts = draw(&mut s, &mut Document::new(), |i| 0.1 + 0.8 * (i % 7) as f32 / 7.0);
        pts.iter().map(|w| unpack(*w).0[2]).collect::<Vec<_>>()
    };
    let off = radii(false);
    assert!(off.windows(2).all(|w| (w[0] - w[1]).abs() < 1e-2), "{off:?}");
    let on = radii(true);
    assert!(on.iter().any(|r| (r - on[0]).abs() > 0.05));
}

#[test]
fn stabilization_smooths_the_path() {
    let path = |n: u8| {
        let mut s = Session::default();
        s.pen.stabilization = n;
        draw(&mut s, &mut Document::new(), |_| 0.5).iter().map(|w| unpack(*w).0[1]).collect::<Vec<_>>()
    };
    let (raw, smooth) = (path(0), path(10));
    let span = |v: &[f32]| v.iter().fold(f32::MIN, |a, b| a.max(*b)) - v.iter().fold(f32::MAX, |a, b| a.min(*b));
    assert!(span(&smooth) < span(&raw));
}

#[test]
fn add_dedupes_visible_and_fills_up() {
    let mut s = Session::default();
    assert_eq!(s.add_color([1, 2, 3]), Some(9));
    assert_eq!(s.add_color([1, 2, 3]), Some(9));
    assert_eq!(s.add_color([4, 5, 6]), Some(10));
    for i in 0..245 {
        assert!(s.add_color([200, 0, i as u8]).is_some());
    }
    assert_eq!(s.custom_colors().len(), 247);
    assert_eq!(s.add_color([9, 9, 9]), None);
}

#[test]
fn remove_hides_but_keeps_slot_allocated() {
    let mut s = Session::default();
    let a = s.add_color([1, 2, 3]).unwrap();
    s.remove_color(a);
    assert_eq!(s.custom_colors(), [CustomColor { index: a, rgb: [1, 2, 3], hidden: true }]);
    assert_eq!(s.add_color([1, 2, 3]), Some(a + 1));
    s.reset();
    assert_eq!(s.custom_colors().len(), 2);
}
