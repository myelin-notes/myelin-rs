//! Multi-element edits that run in one pass give what one-at-a-time editing would.

use myelin_core::{
    block::{BlockKind, Page},
    doc::{Document, ElementHandle, LayerId},
    node::{Kind, NodeData},
    stroke,
};

fn line(y: f32) -> Vec<[u32; 2]> {
    stroke::pack_stroke(&[[0., y, 1.], [100., y, 1.]], 1)
}

fn shown(d: &Document, layer: LayerId) -> (Vec<[f32; 4]>, Vec<Vec<[u32; 2]>>) {
    let l = d.layers().iter().find(|l| l.id == layer).unwrap();
    (l.stroke_bounds().to_vec(), d.strokes(layer, 0))
}

#[test]
fn many_cuts_reproject_like_a_reload_across_block_markers() {
    let mut d = Document::new();
    let layer = d.add_layer();
    for i in 0..30 {
        d.add_stroke(layer, &line((i * 10) as f32));
        // Markers make array positions run ahead of stroke slots.
        if i % 7 == 3 {
            let kind = BlockKind::Latex {
                src: "x".into(),
                color: 1,
            };
            d.add_block(layer, [500., 0., 5., 5.], kind).unwrap();
        }
    }
    d.enable_canvas_history();
    d.canvas_undo_boundary();
    let cut = |d: &mut Document, x: f32, rows: &[u32]| {
        let circles: Vec<_> = rows.iter().map(|&i| ([x, (i * 10) as f32], 3.)).collect();
        d.cut_strokes(layer, &circles);
    };
    cut(&mut d, 30., &[2, 11]);
    let rows: Vec<_> = (0..30).step_by(2).chain([11]).collect();
    cut(&mut d, 70., &rows);
    assert_eq!(d.layers()[0].strokes(), 30 + 2 + 16);
    let reloaded = Document::load(&d.encode()).unwrap();
    assert_eq!(shown(&d, layer), shown(&reloaded, layer));
}

#[test]
fn attaching_scattered_strokes_and_deleting_their_page_keeps_the_rest_in_place() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let page = d
        .add_block(layer, [0., 0., 400., 600.], BlockKind::Page(Page::custom()))
        .unwrap();
    d.insert_node(page, 0, NodeData::plain(Kind::Para, "text"))
        .unwrap();
    for i in 0..12 {
        d.add_stroke(layer, &line((i * 10) as f32));
    }
    for index in [9, 5, 4, 0] {
        d.anchor(
            &ElementHandle::Stroke { layer, index },
            page,
            0,
            [0., 0.],
            false,
        )
        .unwrap();
    }
    // A reload parks all four at once.
    let mut reloaded = Document::load(&d.encode()).unwrap();
    assert_eq!(shown(&d, layer), shown(&reloaded, layer));
    assert_eq!(reloaded.layers()[0].strokes(), 8);
    reloaded.enable_canvas_history();
    reloaded.canvas_undo_boundary();
    let spare = reloaded
        .add_block(
            layer,
            [500., 0., 400., 600.],
            BlockKind::Page(Page::custom()),
        )
        .unwrap();
    reloaded.canvas_undo_boundary();
    reloaded.remove_blocks(&[page, spare, page]);
    assert!(reloaded.blocks(layer).is_empty());
    assert!(reloaded.canvas_undo(false));
    assert_eq!(reloaded.blocks(layer).len(), 2);
    let again = Document::load(&reloaded.encode()).unwrap();
    assert_eq!(shown(&again, layer), shown(&d, layer));
    match &again.find_block(page).unwrap().1.kind {
        BlockKind::Page(p) => assert_eq!(p.ink.len(), 4),
        _ => unreachable!(),
    }
}
