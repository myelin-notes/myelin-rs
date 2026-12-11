use editor::session::{EraserMode, Phase, Session, Tool, scrub};
use myelin_core::{doc::Document, stroke::{pack_stroke, unpack}};
use web_time::Instant;

fn line(y: f32) -> Vec<[u32; 2]> {
    pack_stroke(&[[0.0, y, 1.0], [100.0, y, 1.0]], 0)
}

fn drag(s: &mut Session, d: &mut Document, from: [f32; 2], to: [f32; 2]) {
    s.pointer(d, 1, Phase::Started, from, 0.5, false);
    s.pointer(d, 1, Phase::Moved, to, 0.5, false);
    s.pointer(d, 1, Phase::Ended, to, 0.5, false);
    s.tick(d, Instant::now());
}

#[test]
fn scrub_grows_when_fast_caps_and_decays_when_slow() {
    let mut boost = 1.0;
    for _ in 0..4 {
        boost = scrub(boost, 200.0, 20.0);
    }
    assert!(boost > 1.5 && boost < 3.0, "{boost}");
    assert_eq!(scrub(boost, 5000.0, 1.0), 3.0);
    assert_eq!(scrub(1.0, 0.5, 100.0), 1.0);
    let slow = scrub(3.0, 1.0, 250.0);
    assert!((slow - (1.0 + 2.0 * (-1.0f32).exp())).abs() < 1e-5, "{slow}");
}

#[test]
fn erases_across_visible_layers_and_skips_hidden() {
    let (mut d, mut s) = (Document::new(), Session::default());
    let (a, b, hidden) = (d.add_layer(), d.add_layer(), d.add_layer());
    d.add_stroke(a, &line(50.0));
    d.add_stroke(b, &line(52.0));
    d.add_stroke(b, &line(300.0));
    d.add_stroke(hidden, &line(50.0));
    d.set_visible(hidden, false);
    s.set_tool(Tool::Eraser);
    drag(&mut s, &mut d, [50.0, 50.0], [60.0, 50.0]);
    assert_eq!((d.layers()[0].strokes(), d.layers()[1].strokes(), d.layers()[2].strokes()), (0, 1, 1));
}

#[test]
fn precise_cuts_the_stroke_at_the_circle() {
    let (mut d, mut s) = (Document::new(), Session::default());
    let layer = d.add_layer();
    d.add_stroke(layer, &line(50.0));
    s.set_tool(Tool::Eraser);
    s.eraser.mode = EraserMode::Precise;
    s.eraser.radius = 10.0;
    s.eraser.grow = false;
    drag(&mut s, &mut d, [50.0, 50.0], [50.0, 50.0]);
    let strokes = d.strokes(layer, 0);
    assert_eq!(strokes.len(), 2);
    let x = |l0: &Vec<[u32; 2]>, i: usize| unpack(l0[i]).0[0];
    let (mut first, mut second) = (strokes[0].clone(), strokes[1].clone());
    if x(&first, 0) > x(&second, 0) {
        std::mem::swap(&mut first, &mut second);
    }
    assert!((x(&first, first.len() - 1) - 38.9).abs() < 0.2 && (x(&second, 0) - 61.1).abs() < 0.2);
    assert!(strokes.iter().all(|l0| !unpack(l0[0]).2));
}

#[test]
fn hardware_eraser_waits_for_the_lift_and_is_not_the_previous_tool() {
    let (mut d, mut s) = (Document::new(), Session::default());
    s.set_tool(Tool::Highlighter);
    s.set_tool(Tool::Pen);
    let at = Instant::now();
    s.pen_input(&mut d, 1, Phase::Started, false, [10.0, 10.0], 0.5, false, at);
    s.pen_input(&mut d, 1, Phase::Moved, true, [20.0, 10.0], 0.5, false, at);
    assert_eq!(s.tool, Tool::Pen);
    s.pen_input(&mut d, 1, Phase::Ended, true, [30.0, 10.0], 0.5, false, at);
    assert_eq!((s.tool, s.selected_tool()), (Tool::Eraser, Tool::Pen));
    s.pen_input(&mut d, 2, Phase::Started, false, [10.0, 10.0], 0.5, false, at);
    assert_eq!(s.tool, Tool::Pen);
    s.pen_input(&mut d, 2, Phase::Ended, false, [10.0, 10.0], 0.5, false, at);
    s.switch_previous();
    assert_eq!(s.selected_tool(), Tool::Highlighter);
}
