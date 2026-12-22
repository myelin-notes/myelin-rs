use editor::session::can_reorder;
use myelin_core::{
    block::{BlockKind, Page, Preset},
    doc::{Document, ElementHandle},
    stroke::pack_stroke,
};

#[test]
fn the_enabled_state_agrees_with_reorder_across_runs_bands_and_locks() {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    for _ in 0..4 {
        doc.add_stroke(layer, &pack_stroke(&[[0., 10., 2.], [240., 10., 2.]], 1));
    }
    let mut all: Vec<_> = (0..4)
        .map(|index| ElementHandle::Stroke { layer, index })
        .collect();
    let text = BlockKind::Text {
        text: "x".into(),
        size: 16.,
        color: 2,
    };
    let page = || BlockKind::Page(Page::preset(Preset::A4));
    for kind in [text, page(), page()] {
        let id = doc.add_block(layer, [0., 0., 10., 10.], kind).unwrap();
        all.push(ElementHandle::Block(id));
    }
    for locked in [false, true] {
        doc.set_locked(&all[1], locked);
        for mask in 0_u32..1 << all.len() {
            let picked: Vec<_> = (0..all.len())
                .filter(|i| mask & (1 << i) != 0)
                .map(|i| all[i].clone())
                .collect();
            for higher in [true, false] {
                let can = can_reorder(&doc, layer, &picked)[usize::from(higher)];
                assert_eq!(
                    can,
                    doc.reorder(layer, &picked, higher),
                    "mask={mask}, higher={higher}, locked={locked}"
                );
            }
        }
    }
}
