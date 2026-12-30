use editor::{
    ruler::{PX_PER_CM, Part, Ruler},
    session::{Phase, Session},
};
use myelin_core::{camera::Rect, doc::Document, stroke::unpack};

// show() over a 1000×500 view: 16 cm long, 2 cm wide, centred at (500, 250).
const HALF: f32 = 8.0 * PX_PER_CM;
const HALF_WIDTH: f32 = PX_PER_CM;

fn shown() -> Ruler {
    let mut r = Ruler::default();
    r.show(Rect::sized([1000.0, 500.0]));
    r
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

#[test]
fn resizes_from_one_end_without_moving_the_other() {
    let mut r = shown();
    let (start, end) = (500.0 - HALF, 500.0 + HALF);

    assert!(r.begin_drag([end - 2.0, 250.0], 1.0));
    r.drag_to([end - 102.0, 250.0]);
    r.end_drag();
    assert_eq!(r.hit([start + 2.0, 250.0], 1.0), Some(Part::Start));
    assert_eq!(r.hit([end - 102.0, 250.0], 1.0), Some(Part::End));
    assert_eq!(r.hit([end - 2.0, 250.0], 1.0), None);

    // Can't be shrunk past its minimum, or flipped by dragging past the far end.
    r.begin_drag([end - 102.0, 250.0], 1.0);
    r.drag_to([start - 500.0, 250.0]);
    assert_eq!(r.hit([start + 2.0, 250.0], 1.0), Some(Part::Start));
    assert_eq!(
        r.hit([start + 3.0 * PX_PER_CM, 250.0], 1.0),
        Some(Part::End)
    );
}

#[test]
fn snaps_a_near_quarter_turn_and_carries_its_edges() {
    let mut r = shown();
    let knob = [500.0 + HALF - HALF_WIDTH, 250.0];
    assert_eq!(r.hit(knob, 1.0), Some(Part::Rotate));
    r.begin_drag(knob, 1.0);
    r.drag_to([505.0, 550.0]);
    r.end_drag();
    assert_eq!(r.degrees(), 90);

    // Turned clockwise, the top edge now faces +x.
    assert_eq!(
        r.edge_at([500.0 + HALF_WIDTH + 5.0, 300.0], 1.0),
        Some(-1.0)
    );
    let p = r.project([530.0, 320.0], -1.0, 4.0);
    assert!(
        close(p[0], 500.0 + HALF_WIDTH + 4.0) && close(p[1], 320.0),
        "{p:?}"
    );
}

#[test]
fn pen_stroke_along_an_edge_lies_flat_against_it() {
    let (mut d, mut s) = (Document::new(), Session::default());
    s.view = Rect::sized([1000.0, 500.0]);
    s.toggle_ruler();
    let edge = 250.0 + HALF_WIDTH + s.pen.size / 2.0;
    // Starts just below the bottom edge and wobbles; every point should land on the edge line.
    let at = |i: usize| {
        [
            300.0 + i as f32 * 6.0,
            250.0 + HALF_WIDTH + 8.0 + (i as f32 * 0.9).sin() * 6.0,
        ]
    };
    s.pointer(&mut d, 1, Phase::Started, at(0), 0.5, false);
    for i in 1..50 {
        s.pointer(&mut d, 1, Phase::Moved, at(i), 0.5, false);
    }
    s.pointer(&mut d, 1, Phase::Ended, at(50), 0.5, false);
    let stroke = d.strokes(s.active_layer(&d).unwrap(), 0).pop().unwrap();
    assert!(stroke.iter().all(|w| (unpack(*w).0[1] - edge).abs() < 0.5));

    // A stroke that starts on the body drags the ruler instead of drawing.
    let before = d.strokes(s.active_layer(&d).unwrap(), 0).len();
    s.pointer(&mut d, 2, Phase::Started, [400.0, 250.0], 0.5, false);
    s.pointer(&mut d, 2, Phase::Moved, [400.0, 300.0], 0.5, false);
    s.pointer(&mut d, 2, Phase::Ended, [400.0, 300.0], 0.5, false);
    assert_eq!(d.strokes(s.active_layer(&d).unwrap(), 0).len(), before);
    assert!(close(s.ruler.center[1], 300.0));
}
