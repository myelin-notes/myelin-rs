use editor::session::{Handle, Phase, Session, Tool};
use myelin_core::{
    block::BlockKind,
    camera::Rect,
    doc::{Document, ElementHandle, LayerId},
    stroke::{simplify, unpack},
};
use web_time::Instant;

fn line(x: f32, y: f32, color: u8) -> Vec<[u32; 2]> {
    let mut pts: Vec<_> = (0..20).map(|i| [x + i as f32 * 5.0, y, 2.0]).collect();
    simplify(&mut pts, color)
}

fn text(s: &str) -> BlockKind {
    BlockKind::Text {
        text: s.into(),
        size: 24.0,
        color: 2,
    }
}

fn latex() -> BlockKind {
    BlockKind::Latex {
        src: "x^2".into(),
        color: 0,
    }
}

fn stroke_sel(layer: LayerId, index: u32) -> Option<ElementHandle> {
    Some(ElementHandle::Stroke { layer, index })
}

fn setup(tool: Tool) -> (Document, Session) {
    let mut s = Session::default();
    s.set_tool(tool);
    (Document::new(), s)
}

fn p(s: &mut Session, d: &mut Document, id: u64, phase: Phase, pos: [f32; 2]) {
    s.pointer(d, id, phase, pos, 0.5, false);
}

fn tap(s: &mut Session, d: &mut Document, pos: [f32; 2]) {
    p(s, d, 1, Phase::Started, pos);
    p(s, d, 1, Phase::Ended, pos);
}

fn drag(s: &mut Session, d: &mut Document, from: [f32; 2], to: [f32; 2]) {
    p(s, d, 1, Phase::Started, from);
    p(s, d, 1, Phase::Moved, to);
}

#[test]
fn pen_stroke_commits_in_world_space() {
    let (mut d, mut s) = setup(Tool::Pen);
    (s.camera.zoom, s.camera.offset) = (2.0, [10.0, 20.0]);
    p(&mut s, &mut d, 1, Phase::Started, [100.0, 50.0]);
    for pos in [[120.0, 80.0], [160.0, 60.0], [200.0, 120.0]] {
        p(&mut s, &mut d, 1, Phase::Moved, pos);
    }
    p(&mut s, &mut d, 2, Phase::Started, [900.0, 900.0]);
    p(&mut s, &mut d, 2, Phase::Moved, [950.0, 900.0]);
    p(&mut s, &mut d, 1, Phase::Ended, [220.0, 100.0]);

    let id = s.active_layer(&d).unwrap();
    assert_eq!(d.layers().len(), 1);
    let strokes = d.strokes(id, 0);
    assert_eq!(strokes.len(), 1);
    let pts: Vec<_> = strokes[0].iter().map(|w| unpack(*w)).collect();
    assert!(pts.len() >= 3);
    assert_eq!(pts[0].0[..2], [100.0 / 2.0 - 10.0, 50.0 / 2.0 - 20.0]);
    let last = pts.last().unwrap().0;
    assert_eq!(last[..2], [220.0 / 2.0 - 10.0, 100.0 / 2.0 - 20.0]);
    assert!(pts.iter().enumerate().all(|(i, p)| p.2 == (i > 0)));

    p(&mut s, &mut d, 3, Phase::Started, [0.0, 0.0]);
    p(&mut s, &mut d, 3, Phase::Moved, [10.0, 10.0]);
    p(&mut s, &mut d, 3, Phase::Cancelled, [10.0, 10.0]);
    assert_eq!(d.strokes(id, 0).len(), 1);
}

#[test]
fn live_points_follow_the_pen_and_clear_on_end() {
    let (mut d, mut s) = setup(Tool::Pen);
    p(&mut s, &mut d, 1, Phase::Started, [0.0, 0.0]);
    p(&mut s, &mut d, 1, Phase::Moved, [10.0, 0.0]);
    assert!(s.live_points().count() > 0);
    p(&mut s, &mut d, 1, Phase::Ended, [20.0, 0.0]);
    assert_eq!(s.live_points().count(), 0);
}

#[test]
fn palm_rejection_then_pinch_zooms() {
    let (mut d, mut s) = setup(Tool::Pen);
    let now = Instant::now();
    p(&mut s, &mut d, 1, Phase::Started, [10.0, 10.0]);
    s.touch(&mut d, 1, Phase::Started, [100.0, 100.0], now);
    s.touch(&mut d, 2, Phase::Started, [200.0, 100.0], now);
    s.touch(&mut d, 1, Phase::Moved, [50.0, 100.0], now);
    s.touch(&mut d, 2, Phase::Moved, [250.0, 100.0], now);
    assert_eq!((s.camera.zoom, s.camera.offset), (1.0, [0.0; 2]));
    p(&mut s, &mut d, 1, Phase::Ended, [20.0, 20.0]);
    s.touch(&mut d, 1, Phase::Ended, [50.0, 100.0], now);
    s.touch(&mut d, 2, Phase::Ended, [250.0, 100.0], now);

    s.touch(&mut d, 1, Phase::Started, [100.0, 100.0], now);
    s.touch(&mut d, 2, Phase::Started, [200.0, 100.0], now);
    s.touch(&mut d, 1, Phase::Moved, [50.0, 100.0], now);
    s.touch(&mut d, 2, Phase::Moved, [250.0, 100.0], now);
    assert!(s.camera.zoom > 1.5);
}

#[test]
fn removing_active_layer_falls_back_to_top() {
    let (mut d, mut s) = setup(Tool::Pen);
    let (a, b) = (d.add_layer(), d.add_layer());
    s.set_active_layer(&d, a);
    assert_eq!(s.active_layer(&d), Some(a));
    d.remove_layer(a);
    assert_eq!(s.active_layer(&d), Some(b));
    p(&mut s, &mut d, 1, Phase::Started, [0.0, 0.0]);
    p(&mut s, &mut d, 1, Phase::Ended, [30.0, 30.0]);
    assert_eq!(d.strokes(b, 0).len(), 1);
}

#[test]
fn tap_selects_stroke_within_screen_tolerance() {
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    d.add_stroke(l, &line(0.0, 0.0, 1));
    tap(&mut s, &mut d, [50.0, 1.0]);
    assert_eq!(s.selected, stroke_sel(l, 0));
    // Radius 2 plus 6 px of slop at zoom 1; at zoom 2 the world tolerance halves.
    tap(&mut s, &mut d, [50.0, 7.9]);
    assert_eq!(s.selected, stroke_sel(l, 0));
    tap(&mut s, &mut d, [50.0, 8.5]);
    assert_eq!(s.selected, None);
    s.camera.zoom = 2.0;
    tap(&mut s, &mut d, [100.0, 11.0]);
    assert_eq!(s.selected, None);
    tap(&mut s, &mut d, [100.0, 9.0]);
    assert_eq!(s.selected, stroke_sel(l, 0));
}

#[test]
fn stroke_drag_is_transient_then_commits_and_reselects() {
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    let (first, second) = (line(0.0, 0.0, 4), line(0.0, 50.0, 5));
    d.add_stroke(l, &first);
    d.add_stroke(l, &second);

    drag(&mut s, &mut d, [50.0, 0.0], [70.0, 30.0]);
    let before = d.encode();
    let base = d
        .bounds(&ElementHandle::Stroke { layer: l, index: 0 })
        .unwrap();
    assert_eq!(
        s.stroke_drags(&d).first().map(|d| (d.index, d.rect)),
        Some((0, [base[0] + 20.0, base[1] + 30.0, base[2], base[3]]))
    );
    assert_eq!(d.encode(), before);
    p(&mut s, &mut d, 1, Phase::Ended, [70.0, 30.0]);

    assert!(s.stroke_drags(&d).is_empty());
    assert!(d.layers()[0].removed().is_empty());
    assert_eq!(s.selected, stroke_sel(l, 0));
    let b = d.layers()[0].stroke_bounds()[0];
    assert_eq!(
        s.selected_rect(&d).unwrap().1,
        [b[0], b[1], b[2] - b[0], b[3] - b[1]]
    );

    assert_eq!(d.stroke(l, 1).unwrap(), second);
    let moved = d.stroke(l, 0);
    drag(&mut s, &mut d, [70.0, 30.0], [900.0, 900.0]);
    p(&mut s, &mut d, 1, Phase::Cancelled, [900.0, 900.0]);
    assert_eq!(d.stroke(l, 0), moved);
}

#[test]
fn jitter_within_tap_slop_does_not_move_stroke() {
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    d.add_stroke(l, &line(0.0, 0.0, 1));
    d.add_stroke(l, &line(0.0, 50.0, 1));
    p(&mut s, &mut d, 1, Phase::Started, [50.0, 0.0]);
    p(&mut s, &mut d, 1, Phase::Moved, [53.0, 2.0]);
    p(&mut s, &mut d, 1, Phase::Ended, [53.0, 2.0]);
    assert!(d.layers()[0].removed().is_empty());
    assert_eq!(s.selected, stroke_sel(l, 0));
}

#[test]
fn delete_selected_removes_stroke_or_block() {
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    for i in 0..3 {
        d.add_stroke(l, &line(0.0, i as f32 * 100.0, 1));
    }
    tap(&mut s, &mut d, [50.0, 100.0]);
    s.delete_selected(&mut d);
    assert_eq!(s.selected, None);
    assert_eq!(
        (d.layers()[0].strokes(), d.layers()[0].removed()),
        (2, &[1][..])
    );

    let e = d
        .add_block(l, [500.0, 500.0, 50.0, 50.0], text("a"))
        .unwrap();
    tap(&mut s, &mut d, [510.0, 510.0]);
    assert_eq!(s.selected, Some(ElementHandle::Block(e)));
    s.delete_selected(&mut d);
    assert!(d.find_block(e).is_none());
}

#[test]
fn remote_update_invalidates_stroke_selection() {
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    d.add_stroke(l, &line(0.0, 0.0, 1));
    d.add_stroke(l, &line(0.0, 100.0, 1));
    let mut remote = Document::load(&d.encode()).unwrap();
    tap(&mut s, &mut d, [50.0, 100.0]);
    let update = d.encode();
    d.apply_snapshot(&update).unwrap();
    assert!(s.selected_rect(&d).is_some());
    remote.remove_stroke(l, 0);
    d.apply_snapshot(&remote.encode()).unwrap();
    assert!(s.selected_rect(&d).is_none());
}

#[test]
fn block_drag_is_transient_until_release() {
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    let id = d
        .add_block(l, [10.0, 10.0, 100.0, 50.0], text("a"))
        .unwrap();
    let before = d.encode();
    drag(&mut s, &mut d, [20.0, 20.0], [70.0, 45.0]);
    let e = d.find_block(id).unwrap().1;
    assert_eq!(e.rect, [10.0, 10.0, 100.0, 50.0]);
    assert_eq!(s.block_rect(e), [60.0, 35.0, 100.0, 50.0]);
    assert_eq!(d.encode(), before);
    p(&mut s, &mut d, 1, Phase::Ended, [70.0, 45.0]);
    assert_eq!(d.find_block(id).unwrap().1.rect, [60.0, 35.0, 100.0, 50.0]);

    drag(&mut s, &mut d, [70.0, 45.0], [500.0, 500.0]);
    p(&mut s, &mut d, 1, Phase::Cancelled, [500.0, 500.0]);
    assert_eq!(d.find_block(id).unwrap().1.rect, [60.0, 35.0, 100.0, 50.0]);
}

#[test]
fn resize_handle_scales_by_kind() {
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    let t = d.add_block(l, [0.0, 0.0, 100.0, 40.0], text("a")).unwrap();
    let x = d.add_block(l, [500.0, 0.0, 100.0, 40.0], latex()).unwrap();
    for (id, grab, to) in [
        (&t, [104.0, 44.0], [154.0, 44.0]),
        (&x, [604.0, 44.0], [704.0, 54.0]),
    ] {
        tap(&mut s, &mut d, [grab[0] - 20.0, grab[1] - 10.0]);
        assert_eq!(s.selected, Some(ElementHandle::Block(*id)));
        drag(&mut s, &mut d, grab, to);
        p(&mut s, &mut d, 1, Phase::Ended, to);
    }
    // A one-line box is compact: corners only, which keep its shape.
    assert_eq!(d.find_block(t).unwrap().1.rect, [0.0, 0.0, 150.0, 60.0]);
    let r = d.find_block(x).unwrap().1.rect;
    assert_eq!(r[2] / r[3], 100.0 / 40.0);
    assert_eq!(r[2], 200.0);
}

#[test]
fn stroke_handle_drag_scales_and_commits_once() {
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    d.add_stroke(l, &line(0.0, 0.0, 1));
    let id = d.stroke_id(l, 0).unwrap();
    d.add_stroke(l, &line(0.0, 50.0, 2));
    let h = ElementHandle::Stroke { layer: l, index: 0 };
    let [x, y, w, bh] = d.bounds(&h).unwrap();
    tap(&mut s, &mut d, [50.0, 0.0]);
    let corner = [x + w + 5.0, y + bh + 5.0];
    let to = [corner[0] + w, corner[1] + bh];
    drag(&mut s, &mut d, corner, to);
    let (base, rect) = s
        .stroke_drags(&d)
        .first()
        .map(|d| (d.base, d.rect))
        .unwrap();
    assert_eq!((base, rect[2] / base[2]), ([x, y, w, bh], 2.0));
    assert!(d.layers()[0].removed().is_empty());
    p(&mut s, &mut d, 1, Phase::Ended, to);

    assert!(d.layers()[0].removed().is_empty());
    assert_eq!(d.stroke_id(l, 0), Some(id));
    assert_eq!(s.selected, stroke_sel(l, 0));
    assert_eq!(d.bounds(&s.selected.clone().unwrap()), Some(rect));
}

#[test]
fn stroke_resize_stops_where_radius_would_clip() {
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    d.add_stroke(l, &line(0.0, 0.0, 1));
    let h = ElementHandle::Stroke { layer: l, index: 0 };
    let [x, y, w, bh] = d.bounds(&h).unwrap();
    tap(&mut s, &mut d, [50.0, 0.0]);
    let corner = [x + w + 5.0, y + bh + 5.0];
    let to = [corner[0] + w * 100.0, corner[1] + bh * 100.0];
    drag(&mut s, &mut d, corner, to);
    p(&mut s, &mut d, 1, Phase::Ended, to);

    let h = s.selected.clone().unwrap();
    let r = d.bounds(&h).unwrap();
    let scale = r[2] / w;
    assert!(scale > 30.0 && scale < 32.0, "{scale}");
    let r_max = d
        .stroke(l, 0)
        .unwrap()
        .iter()
        .map(|p| unpack(*p).0[2])
        .fold(0.0, f32::max);
    assert!(
        (r_max - 2.0 * scale).abs() < 0.1,
        "radius clipped: {r_max} vs {}",
        2.0 * scale
    );
}

fn blocks(d: &Document) -> Vec<myelin_core::block::Block> {
    d.layers()
        .iter()
        .flat_map(|l| d.blocks(l.id).to_vec())
        .collect()
}

#[test]
fn the_text_tool_adds_one_box_by_click_or_drag_and_hands_over_to_select() {
    let boxes = [
        ([103.0, 100.0], [100.0, 100.0, 200.0, 80.0]),
        ([50.0, 300.0], [50.0, 100.0, 50.0, 200.0]),
        ([110.0, 90.0], [100.0, 90.0, 40.0, 24.0 * 1.3]),
    ];
    for (to, rect) in boxes {
        let (mut d, mut s) = setup(Tool::Text);
        p(&mut s, &mut d, 1, Phase::Started, [100.0, 100.0]);
        p(&mut s, &mut d, 1, Phase::Moved, to);
        p(&mut s, &mut d, 1, Phase::Ended, to);
        let made = blocks(&d);
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].rect, rect);
        assert_eq!((s.tool, s.editing()), (Tool::Select, Some(made[0].id)));
        assert_eq!(s.selected, Some(ElementHandle::Block(made[0].id)));
    }
}

#[test]
fn the_text_tool_edits_the_box_it_clicks_and_stays() {
    let (mut d, mut s) = setup(Tool::Text);
    let l = d.add_layer();
    let id = d.add_block(l, [0.0, 0.0, 100.0, 40.0], text("hi")).unwrap();
    tap(&mut s, &mut d, [50.0, 20.0]);
    assert_eq!((s.tool, s.editing()), (Tool::Text, Some(id)));
    tap(&mut s, &mut d, [500.0, 500.0]);
    assert_eq!((blocks(&d).len(), s.editing()), (1, None));
}

#[test]
fn a_formula_or_page_is_placed_once_even_over_another() {
    for tool in [Tool::Latex, Tool::Page] {
        let (mut d, mut s) = setup(Tool::Highlighter);
        let l = d.add_layer();
        let page = BlockKind::Page(myelin_core::block::Page::custom());
        d.add_block(l, [0.0, 0.0, 680.0, 880.0], page).unwrap();
        s.set_tool(tool);
        drag(&mut s, &mut d, [100.0, 100.0], [300.0, 300.0]);
        p(&mut s, &mut d, 1, Phase::Ended, [300.0, 300.0]);
        let made = blocks(&d);
        assert_eq!(made.len(), 2);
        assert_eq!(made[1].rect[..2], [100.0, 100.0]);
        assert_eq!(s.selected, Some(ElementHandle::Block(made[1].id)));
        assert_eq!(s.tool, Tool::Select);
        assert_eq!(s.editing().is_some(), tool == Tool::Latex);
        s.switch_previous();
        assert_eq!(
            s.tool,
            Tool::Highlighter,
            "a placement is not a tool to go back to"
        );

        s.set_tool(tool);
        s.cancel_placement();
        assert_eq!(s.tool, Tool::Highlighter);
    }
}

#[test]
fn a_finger_tap_places_but_a_pan_does_not() {
    let (mut d, mut s) = setup(Tool::Page);
    let now = Instant::now();
    s.touch(&mut d, 1, Phase::Started, [100.0, 100.0], now);
    s.touch(&mut d, 1, Phase::Moved, [200.0, 100.0], now);
    s.touch(&mut d, 1, Phase::Ended, [200.0, 100.0], now);
    assert!(blocks(&d).is_empty());
    s.touch(&mut d, 1, Phase::Started, [100.0, 100.0], now);
    s.touch(&mut d, 1, Phase::Ended, [100.0, 100.0], now);
    assert_eq!((blocks(&d).len(), s.tool), (1, Tool::Select));
}

#[test]
fn picking_a_tool_keeps_the_stroke_and_drops_the_selection_and_edit() {
    let (mut d, mut s) = setup(Tool::Pen);
    drag(&mut s, &mut d, [0.0, 300.0], [80.0, 340.0]);
    s.pick_tool(&mut d, Tool::Select);
    assert!(s.live_pen().is_none());
    assert_eq!(d.layers()[0].strokes(), 1);

    let l = d.layers()[0].id;
    let id = d.add_block(l, [0.0, 0.0, 100.0, 40.0], text("hi")).unwrap();
    tap(&mut s, &mut d, [50.0, 20.0]);
    s.pick_tool(&mut d, Tool::Text);
    assert_eq!(s.selected, Some(ElementHandle::Block(id)), "to be restyled");
    s.set_editing(&mut d, Some(id));
    s.pick_tool(&mut d, Tool::Pen);
    assert_eq!((s.selected.clone(), s.editing()), (None, None));
}

#[test]
fn select_all_takes_what_is_unlocked() {
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    d.add_stroke(l, &line(0.0, 0.0, 1));
    let ids: Vec<_> = (0..3)
        .map(|i| {
            let rect = [i as f32 * 500.0, 100.0, 50.0, 20.0];
            d.add_block(l, rect, text("hi")).unwrap()
        })
        .collect();
    d.set_locked(&ElementHandle::Block(ids[1]), true);
    s.select_all(&mut d);
    s.delete_selected(&mut d);
    assert_eq!(d.layers()[0].strokes(), 0);
    assert_eq!(
        blocks(&d).iter().map(|b| b.id).collect::<Vec<_>>(),
        [ids[1]]
    );
}

#[test]
fn ending_or_switching_edit_removes_only_empty_blocks() {
    for (tool, empty, full) in [
        (Tool::Text, text("  "), text("hi")),
        (
            Tool::Latex,
            BlockKind::Latex {
                src: " ".into(),
                color: 0,
            },
            latex(),
        ),
    ] {
        let (mut d, mut s) = setup(tool);
        let l = d.add_layer();
        let a = d.add_block(l, [0.0, 0.0, 50.0, 20.0], empty).unwrap();
        let b = d.add_block(l, [0.0, 100.0, 50.0, 20.0], full).unwrap();
        s.set_editing(&mut d, Some(a));
        s.set_editing(&mut d, Some(a));
        assert_eq!(d.blocks(l).len(), 2);
        s.set_editing(&mut d, Some(b));
        assert_eq!(d.blocks(l).iter().map(|e| e.id).collect::<Vec<_>>(), [b]);
        s.set_editing(&mut d, None);
        assert_eq!(d.blocks(l).len(), 1);
    }
}

#[test]
fn a_press_away_from_the_open_box_only_ends_the_edit() {
    let (mut d, mut s) = setup(Tool::Text);
    tap(&mut s, &mut d, [100.0, 100.0]);
    tap(&mut s, &mut d, [500.0, 500.0]);
    assert!(blocks(&d).is_empty(), "an empty box goes");
    assert_eq!((s.selected.clone(), s.editing()), (None, None));

    let l = d.layers()[0].id;
    let id = d.add_block(l, [0.0, 0.0, 100.0, 40.0], text("hi")).unwrap();
    s.edit_at(&mut d, [50.0, 20.0]);
    assert_eq!(s.editing(), Some(id));
    tap(&mut s, &mut d, [500.0, 500.0]);
    assert_eq!(
        (s.selected.clone(), s.editing()),
        (Some(ElementHandle::Block(id)), None)
    );
    tap(&mut s, &mut d, [500.0, 500.0]);
    assert_eq!(s.selected, None);
}

fn page_kind(d: &Document, id: myelin_core::block::BlockId) -> myelin_core::block::Page {
    match &d.find_block(id).unwrap().1.kind {
        BlockKind::Page(p) => p.clone(),
        k => panic!("{k:?}"),
    }
}

#[test]
fn empty_page_frames_survive_ending_the_edit() {
    let (mut d, mut s) = setup(Tool::Page);
    tap(&mut s, &mut d, [100.0, 100.0]);
    s.set_editing(&mut d, None);
    let l = d.layers()[0].id;
    assert_eq!(d.blocks(l).len(), 1);
    assert_eq!(d.blocks(l)[0].rect, [100.0, 100.0, 680.0, 880.0]);
}

#[test]
fn tapping_a_page_frame_hands_the_tapped_point_to_its_editor_once() {
    let (mut d, mut s) = setup(Tool::Page);
    tap(&mut s, &mut d, [100.0, 100.0]);
    s.set_editing(&mut d, None);
    s.take_edit_at();
    tap(&mut s, &mut d, [300.0, 220.0]);
    assert_eq!(
        (s.editing().is_some(), s.take_edit_at(), s.take_edit_at()),
        (true, Some([300.0, 220.0]), None)
    );
}

#[test]
fn selection_toolbar_steps_aside_only_while_a_page_is_edited() {
    for tool in [Tool::Text, Tool::Page] {
        let (mut d, mut s) = setup(tool);
        tap(&mut s, &mut d, [100.0, 100.0]);
        s.edit_at(&mut d, [110.0, 110.0]);
        assert_eq!(
            s.toolbar_rect(&d).is_some(),
            tool == Tool::Text,
            "{tool:?} while editing"
        );
    }
    let (mut d, mut s) = setup(Tool::Page);
    tap(&mut s, &mut d, [100.0, 100.0]);
    s.set_editing(&mut d, None);
    assert!(
        s.toolbar_rect(&d).is_some(),
        "a selected page outside its edit"
    );
}

#[test]
fn page_frames_resize_only_when_not_a_vertical_preset() {
    use myelin_core::block::{Layout, Page, Preset};
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    let drag = |s: &mut Session, d: &mut Document| {
        p(s, d, 1, Phase::Started, [100.0, 100.0]);
        p(s, d, 1, Phase::Moved, [150.0, 130.0]);
        p(s, d, 1, Phase::Ended, [150.0, 130.0]);
    };
    let a4 = |layout| Page {
        layout,
        ..Page::preset(Preset::A4)
    };
    let fixed = d
        .add_block(
            l,
            [0.0, 0.0, 100.0, 100.0],
            BlockKind::Page(a4(Layout::Vertical)),
        )
        .unwrap();
    // Select the frame, then grab its bottom-right corner.
    tap(&mut s, &mut d, [50.0, 50.0]);
    drag(&mut s, &mut d);
    // The corner drag moves the frame instead of resizing it.
    assert_eq!(
        d.find_block(fixed).unwrap().1.rect,
        [50.0, 30.0, 100.0, 100.0]
    );

    let strip = d
        .add_block(
            l,
            [200.0, 0.0, 300.0, 100.0],
            BlockKind::Page(a4(Layout::Continuous)),
        )
        .unwrap();
    tap(&mut s, &mut d, [250.0, 50.0]);
    p(&mut s, &mut d, 1, Phase::Started, [504.0, 50.0]);
    p(&mut s, &mut d, 1, Phase::Moved, [554.0, 110.0]);
    p(&mut s, &mut d, 1, Phase::Ended, [554.0, 110.0]);
    assert_eq!(
        d.find_block(strip).unwrap().1.rect,
        [200.0, 0.0, 350.0, 100.0]
    );
    assert_eq!(page_kind(&d, strip).preset, None);
}

#[test]
fn opposite_edge_stays_put_whichever_handle_is_dragged() {
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    let t = d
        .add_block(l, [100.0, 100.0, 100.0, 60.0], text("a"))
        .unwrap();
    let x = d
        .add_block(l, [500.0, 500.0, 100.0, 40.0], latex())
        .unwrap();
    let rect = |d: &Document, id| d.find_block(id).unwrap().1.rect;

    // Text stretches from its left side; the right edge stays at 200 and the width stops at the minimum.
    tap(&mut s, &mut d, [150.0, 130.0]);
    assert!(s.handles(&d).contains(&Handle::Left) && s.handles(&d).len() == 8);
    drag(&mut s, &mut d, [96.0, 130.0], [56.0, 130.0]);
    p(&mut s, &mut d, 1, Phase::Ended, [56.0, 130.0]);
    assert_eq!(rect(&d, t), [60.0, 100.0, 140.0, 60.0]);
    tap(&mut s, &mut d, [150.0, 130.0]);
    drag(&mut s, &mut d, [56.0, 130.0], [900.0, 130.0]);
    p(&mut s, &mut d, 1, Phase::Ended, [900.0, 130.0]);
    let r = rect(&d, t);
    assert_eq!((r[0] + r[2], r[2]), (200.0, 8.0));

    // A top-left corner drag keeps the bottom-right corner and the aspect ratio.
    tap(&mut s, &mut d, [550.0, 520.0]);
    assert_eq!(s.handles(&d).len(), 4);
    drag(&mut s, &mut d, [496.0, 496.0], [396.0, 456.0]);
    p(&mut s, &mut d, 1, Phase::Ended, [396.0, 456.0]);
    assert_eq!(rect(&d, x), [400.0, 460.0, 200.0, 80.0]);
}

#[test]
fn handles_follow_the_selection() {
    use myelin_core::block::{Layout, Page, Preset};
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    assert!(s.handles(&d).is_empty());
    let fixed = d
        .add_block(
            l,
            [0.0, 0.0, 100.0, 100.0],
            BlockKind::Page(Page {
                layout: Layout::Vertical,
                ..Page::preset(Preset::A4)
            }),
        )
        .unwrap();
    tap(&mut s, &mut d, [50.0, 50.0]);
    assert_eq!(s.selected, Some(ElementHandle::Block(fixed)));
    assert!(s.handles(&d).is_empty());
    d.add_stroke(l, &line(300.0, 300.0, 1));
    tap(&mut s, &mut d, [350.0, 300.0]);
    assert_eq!(s.handles(&d).len(), 4);
}

#[test]
fn fit_content_frames_everything_and_respects_the_zoom_lock() {
    let (mut d, mut s) = setup(Tool::Select);
    s.view = Rect::sized([800.0, 600.0]);
    s.fit_content(&d);
    assert_eq!((s.camera.zoom, s.camera.offset), (1.0, [0.0, 0.0]));

    let l = d.add_layer();
    d.add_block(l, [1000.0, 2000.0, 1000.0, 500.0], latex())
        .unwrap();
    d.add_block(l, [-1000.0, 0.0, 10.0, 10.0], latex()).unwrap();
    s.fit_content(&d);
    // 3000 x 2500 world units into 704 x 504 px.
    let z = 504.0 / 2500.0;
    assert!((s.camera.zoom - z).abs() < 1e-5, "{}", s.camera.zoom);
    let centre = s.camera.screen_to_world([400.0, 300.0]);
    assert!(
        (centre[0] - 500.0).abs() < 1e-2 && (centre[1] - 1250.0).abs() < 1e-2,
        "{centre:?}"
    );

    s.zoom_locked = true;
    s.scroll([0.0, 120.0], [400.0, 300.0], true);
    s.pinch([400.0, 300.0], 0.5);
    assert!((s.camera.zoom - z).abs() < 1e-5);
}

fn order(d: &Document) -> Vec<LayerId> {
    d.layers().iter().map(|l| l.id).collect()
}

#[test]
fn new_layer_becomes_active() {
    let (mut d, mut s) = setup(Tool::Pen);
    let a = d.add_layer();
    s.set_active_layer(&d, a);
    let b = s.add_layer(&mut d);
    assert_eq!(s.active_layer(&d), Some(b));
}

#[test]
fn deleting_the_active_layer_leaves_a_valid_one() {
    let (mut d, mut s) = setup(Tool::Pen);
    let a = d.add_layer();
    let b = s.add_layer(&mut d);
    d.remove_layer(b);
    assert_eq!(s.active_layer(&d), Some(a));
}

#[test]
fn shifting_layers_swaps_neighbours_and_stops_at_the_ends() {
    let mut d = Document::new();
    let (a, b, c) = (d.add_layer(), d.add_layer(), d.add_layer());
    d.shift_layer(c, 1);
    d.shift_layer(a, -1);
    assert_eq!(order(&d), [a, b, c]);
    d.shift_layer(b, 1);
    assert_eq!(order(&d), [a, c, b]);
    d.shift_layer(b, -1);
    assert_eq!(order(&d), [a, b, c]);
}

#[test]
fn toggle_visible_flips_and_restores() {
    let mut d = Document::new();
    let a = d.add_layer();
    d.toggle_visible(a);
    assert!(!d.layers()[0].visible);
    d.toggle_visible(a);
    assert!(d.layers()[0].visible);
}

#[test]
fn select_tool_enters_edit_on_double_click_or_a_still_click_on_the_selected_box() {
    let (mut d, mut s) = setup(Tool::Select);
    let l = d.add_layer();
    let page = d
        .add_block(
            l,
            [0.0, 0.0, 680.0, 880.0],
            BlockKind::Page(myelin_core::block::Page::custom()),
        )
        .unwrap();
    let t = d
        .add_block(l, [100.0, 100.0, 240.0, 32.0], text("hi"))
        .unwrap();

    tap(&mut s, &mut d, [110.0, 110.0]);
    assert_eq!(
        (s.selected.clone(), s.editing()),
        (Some(ElementHandle::Block(t)), None),
        "first click only selects"
    );
    p(&mut s, &mut d, 1, Phase::Started, [110.0, 110.0]);
    p(&mut s, &mut d, 1, Phase::Moved, [150.0, 110.0]);
    p(&mut s, &mut d, 1, Phase::Ended, [150.0, 110.0]);
    assert_eq!(s.editing(), None, "dragging the selected box moves it");
    tap(&mut s, &mut d, [150.0, 110.0]);
    assert_eq!(s.editing(), Some(t));

    tap(&mut s, &mut d, [400.0, 600.0]);
    assert_eq!(s.editing(), None, "clicking away ends the edit");
    s.edit_at(&mut d, [400.0, 600.0]);
    assert_eq!(
        (s.selected.clone(), s.editing(), s.take_edit_at()),
        (
            Some(ElementHandle::Block(page)),
            Some(page),
            Some([400.0, 600.0])
        )
    );
}

#[test]
fn only_a_still_double_press_on_empty_canvas_asks_for_the_insert_menu() {
    let at = [300.0, 300.0];
    let press_twice = |d: &mut Document, s: &mut Session| {
        tap(s, d, at);
        p(s, d, 1, Phase::Started, at);
        s.edit_at(d, at);
    };
    let (mut d, mut s) = setup(Tool::Select);
    press_twice(&mut d, &mut s);
    assert_eq!(s.take_insert_at(), None, "not before the release");
    p(&mut s, &mut d, 1, Phase::Ended, at);
    assert_eq!((s.take_insert_at(), s.take_insert_at()), (Some(at), None));

    press_twice(&mut d, &mut s);
    p(&mut s, &mut d, 1, Phase::Moved, [400.0, 400.0]);
    p(&mut s, &mut d, 1, Phase::Ended, [400.0, 400.0]);
    assert_eq!(s.take_insert_at(), None, "a drag sweeps instead");

    let now = Instant::now();
    for _ in 0..2 {
        s.touch(&mut d, 1, Phase::Started, at, now);
        s.touch(&mut d, 1, Phase::Ended, at, now);
    }
    assert_eq!(s.take_insert_at(), Some(at), "two finger taps");

    s.view = Rect::sized([600.0, 600.0]);
    s.toggle_ruler();
    press_twice(&mut d, &mut s);
    p(&mut s, &mut d, 1, Phase::Ended, at);
    assert_eq!(s.take_insert_at(), None, "the ruler lies there");

    let (mut d, mut s) = setup(Tool::Pen);
    drag(&mut s, &mut d, [200.0, 300.0], [400.0, 300.0]);
    p(&mut s, &mut d, 1, Phase::Ended, [400.0, 300.0]);
    s.edit_at(&mut d, [300.0, 500.0]);
    assert_eq!(s.take_insert_at(), None, "only the select tool");
    s.set_tool(Tool::Select);
    press_twice(&mut d, &mut s);
    p(&mut s, &mut d, 1, Phase::Ended, at);
    assert_eq!(s.take_insert_at(), None, "ink lies there");
}

#[test]
fn a_canvas_takes_only_the_contacts_that_start_in_its_area() {
    let mut s = Session::default();
    s.view = Rect {
        min: [100.0, 0.0],
        max: [200.0, 100.0],
    };
    let pen = (false, 7);
    assert!(!s.admits(pen, Phase::Started, [50.0, 50.0]));
    assert!(!s.admits(pen, Phase::Moved, [150.0, 50.0]));
    assert!(!s.admits(pen, Phase::Ended, [150.0, 50.0]));

    assert!(s.admits(pen, Phase::Started, [150.0, 50.0]));
    // A finger with the same number is another contact.
    assert!(!s.admits((true, 7), Phase::Moved, [150.0, 50.0]));
    assert!(s.admits(pen, Phase::Moved, [20.0, 50.0]));
    assert!(s.admits(pen, Phase::Ended, [20.0, 50.0]));
    assert!(!s.admits(pen, Phase::Moved, [150.0, 50.0]));
    assert!(!s.admits(pen, Phase::Started, [250.0, 50.0]));
    assert!(!s.admits(pen, Phase::Moved, [150.0, 50.0]));
}
