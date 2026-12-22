use editor::{
    palette::Palette,
    session::{Phase, Session, Tool},
};
use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Document, ElementHandle},
    shape::Shape,
    stroke,
};

const ROSE: [u8; 3] = [200, 30, 90];

fn pointer(s: &mut Session, d: &mut Document, phase: Phase, pos: [f32; 2]) {
    s.pointer(d, 1, phase, pos, 0.5, false);
}

fn draw(s: &mut Session, d: &mut Document, y: f32) {
    pointer(s, d, Phase::Started, [10.0, y]);
    pointer(s, d, Phase::Moved, [60.0, y]);
    pointer(s, d, Phase::Ended, [90.0, y]);
}

fn colors_of(d: &Document) -> Vec<u8> {
    d.layers()
        .iter()
        .flat_map(|l| d.strokes(l.id, 0))
        .map(|s| stroke::unpack(s[0]).1)
        .collect()
}

fn select(s: &mut Session, d: &mut Document, at: [f32; 2]) {
    s.set_tool(Tool::Select);
    pointer(s, d, Phase::Started, at);
    pointer(s, d, Phase::Ended, at);
}

fn kind_color(d: &Document, id: BlockId) -> u8 {
    match d.find_block(id).unwrap().1.kind {
        BlockKind::Shape { color, .. }
        | BlockKind::Text { color, .. }
        | BlockKind::Latex { color, .. } => color as u8,
        _ => panic!(),
    }
}

#[test]
fn a_custom_pen_shows_live_persists_and_reloads() {
    let (mut d, mut s) = (Document::new(), Session::default());
    s.add_color(ROSE);
    pointer(&mut s, &mut d, Phase::Started, [10.0, 10.0]);
    let (index, rgb) = s.live_color().unwrap();
    let mut live = Palette::of(&d);
    live.preview(index, rgb);
    assert_eq!(live.rgb(index, [0; 3]), ROSE);
    assert!(d.colors().is_empty());
    pointer(&mut s, &mut d, Phase::Ended, [60.0, 10.0]);
    assert_eq!(colors_of(&d), [index]);

    s.set_tool(Tool::Highlighter);
    s.add_color(ROSE);
    draw(&mut s, &mut d, 40.0);
    assert_eq!(colors_of(&d), [index, index | stroke::HIGHLIGHT]);

    let reloaded = Document::load(&d.encode()).unwrap();
    assert_eq!(reloaded.colors(), [(index, [200, 30, 90, 255])]);
    let palette = Palette::of(&reloaded);
    assert_eq!(palette.resolve(index, [0; 3]), (ROSE, 1.0));
    assert_eq!(
        palette.resolve(index | stroke::HIGHLIGHT, [0; 3]),
        (ROSE, 0.3)
    );
}

#[test]
fn a_custom_colour_equal_to_a_preset_uses_the_preset() {
    let (mut d, mut s) = (Document::new(), Session::default());
    s.add_color(editor::palette::PRESETS[2]);
    draw(&mut s, &mut d, 10.0);
    assert_eq!(colors_of(&d), [3]);
    assert!(d.colors().is_empty());
}

#[test]
fn removing_a_swatch_leaves_drawn_ink_its_colour() {
    let (mut d, mut s) = (Document::new(), Session::default());
    s.add_color(ROSE);
    draw(&mut s, &mut d, 10.0);
    let index = colors_of(&d)[0];
    s.remove_color(editor::palette::SwatchTool::Pen, ROSE);
    draw(&mut s, &mut d, 40.0);
    assert_eq!(colors_of(&d), [index, 0]);
    assert_eq!(Palette::of(&d).rgb(index, [0; 3]), ROSE);
}

#[test]
fn text_boxes_and_formulas_take_a_custom_colour() {
    let kinds = [
        BlockKind::Text {
            text: "hi".into(),
            size: 24.0,
            color: 0,
        },
        BlockKind::Latex {
            src: "x^2".into(),
            color: 0,
        },
    ];
    for kind in kinds {
        let (mut d, mut s) = (Document::new(), Session::default());
        let layer = d.add_layer();
        let id = d
            .add_block(layer, [100.0, 100.0, 80.0, 40.0], kind)
            .unwrap();
        select(&mut s, &mut d, [140.0, 120.0]);
        assert_eq!(s.ink_color(&d), Some(0));
        s.set_ink_custom(&mut d, ROSE);
        let index = kind_color(&d, id);
        let reloaded = Document::load(&d.encode()).unwrap();
        assert_eq!(kind_color(&reloaded, id), index);
        assert_eq!(Palette::of(&reloaded).rgb(index, [0; 3]), ROSE);
        assert_eq!(s.ink_color(&d), Some(index));
    }
}

#[test]
fn thickness_restyles_unlocked_shapes_and_ink_in_one_step() {
    let (mut d, mut s) = (Document::new(), Session::default());
    d.enable_canvas_history();
    let layer = d.add_layer();
    let shape = BlockKind::Shape {
        shape: Shape::Rect,
        color: 0,
        size: 4.0,
        dashed: true,
        filled: false,
    };
    let id = d
        .add_block(layer, [100.0, 100.0, 80.0, 40.0], shape.clone())
        .unwrap();
    let locked = d
        .add_block(layer, [100.0, 200.0, 80.0, 40.0], shape.clone())
        .unwrap();
    d.set_locked(&ElementHandle::Block(locked), true);
    draw(&mut s, &mut d, 160.0);
    let ink = ElementHandle::Stroke { layer, index: 0 };
    let authored = d.ink_thickness(&ink).unwrap();
    d.canvas_undo_boundary();

    s.set_tool(Tool::Select);
    pointer(&mut s, &mut d, Phase::Started, [0.0, 0.0]);
    pointer(&mut s, &mut d, Phase::Moved, [300.0, 300.0]);
    pointer(&mut s, &mut d, Phase::Ended, [300.0, 300.0]);
    assert_eq!(s.thickness_ui(&d), Some(4.0));
    s.set_thickness(&mut d, 500.0);
    assert_eq!(s.thickness_ui(&d), Some(60.0));
    let kind = |d: &Document, id| d.find_block(id).unwrap().1.kind.clone();
    assert_eq!(kind(&d, locked), shape);
    assert_eq!(d.ink_thickness(&ink), Some(60.0));
    assert!(d.canvas_undo(false));
    assert_eq!(kind(&d, id), shape);
    assert_eq!(d.ink_thickness(&ink), Some(authored));
}
