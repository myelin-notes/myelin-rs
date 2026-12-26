mod common;

use common::new_page;
use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Document, ElementHandle, FIRST_CUSTOM, LayerId},
    shape::Shape,
    stroke::{self, Geometry},
};
use yrs::{Any, Doc, Map, Out, ReadTxn, Transact, Update, updates::decoder::Decode};

const RED: [u8; 4] = [200, 10, 10, 255];
const TEAL: [u8; 4] = [10, 150, 150, 255];

fn replica(doc: &Document) -> Doc {
    let replica = Doc::new();
    let bytes = doc.encode();
    let payload = bytes.strip_prefix(Document::FORMAT).unwrap();
    replica
        .transact_mut()
        .apply_update(Update::decode_v1(payload).unwrap())
        .unwrap();
    replica
}

fn color_map(replica: &Doc) -> Option<yrs::MapRef> {
    let layers = replica.get_or_insert_map("layers");
    let txn = replica.transact();
    let Out::YMap(meta) = layers.get(&txn, "_metadata")? else {
        return None;
    };
    match meta.get(&txn, "colors")? {
        Out::YMap(colors) => Some(colors),
        _ => None,
    }
}

/// The persisted entries, read without the crate's reader.
fn stored(doc: &Document) -> Vec<(String, Vec<u8>)> {
    let replica = replica(doc);
    let Some(map) = color_map(&replica) else {
        return Vec::new();
    };
    let txn = replica.transact();
    let mut entries: Vec<_> = map
        .iter(&txn)
        .map(|(k, v)| match v {
            Out::Any(Any::Buffer(b)) => (k.to_string(), b.to_vec()),
            v => panic!("{v:?}"),
        })
        .collect();
    entries.sort();
    entries
}

fn draw(doc: &mut Document, layer: LayerId, rgba: [u8; 4]) -> u8 {
    let index = doc.declare_color(rgba);
    let points = stroke::pack_stroke(&[[0.0, 0.0, 2.0], [10.0, 10.0, 2.0]], index);
    doc.add_stroke_geometry(layer, &Geometry::Packed(points))
        .unwrap();
    index
}

fn stroke_colors(doc: &Document, layer: LayerId) -> Vec<u8> {
    doc.strokes(layer, 0)
        .iter()
        .map(|s| stroke::unpack(s[0]).1)
        .collect()
}

fn color_of(doc: &Document, index: u8) -> Option<[u8; 4]> {
    doc.colors().iter().find(|c| c.0 == index).map(|c| c.1)
}

fn sync(from: &mut Document, to: &mut Document) {
    let state = to.session(Document::FORMAT).unwrap().state_vector();
    let update = from.session(Document::FORMAT).unwrap().update_since(&state);
    to.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
}

fn pair() -> (Document, Document, LayerId) {
    let mut a = Document::new();
    let layer = a.add_layer();
    let b = Document::load(&a.encode()).unwrap();
    (a, b, layer)
}

/// A second colour whose probe starts where `first`'s does.
fn colliding(first: [u8; 4]) -> [u8; 4] {
    let empty = Document::new();
    let home = empty.color_slot(first);
    (0..=u16::MAX)
        .map(|n| [(n >> 8) as u8, n as u8, 77, 255])
        .find(|c| *c != first && empty.color_slot(*c) == home)
        .unwrap()
}

#[test]
fn an_entry_is_stored_with_first_use_and_reused() {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    draw_preset(&mut doc, layer);
    let index = doc.declare_color(RED);
    assert!(index >= FIRST_CUSTOM);
    draw_preset(&mut doc, layer);
    assert!(color_map(&replica(&doc)).is_none(), "nothing until used");
    assert_eq!(draw(&mut doc, layer, RED), index);
    assert_eq!(draw(&mut doc, layer, RED), index);
    assert_eq!(stored(&doc), [(index.to_string(), RED.to_vec())]);
    let reloaded = Document::load(&doc.encode()).unwrap();
    assert_eq!(reloaded.colors(), [(index, RED)]);
    assert_eq!(reloaded.color_slot(RED), index);
}

fn draw_preset(doc: &mut Document, layer: LayerId) {
    let points = stroke::pack_stroke(&[[0.0, 0.0, 2.0], [10.0, 10.0, 2.0]], 3);
    doc.add_stroke_geometry(layer, &Geometry::Packed(points))
        .unwrap();
}

#[test]
fn colliding_colours_probe_forward_and_the_hash_is_pinned() {
    let empty = Document::new();
    // FNV-1a of the four bytes, modulo the 119 custom slots: peers depend on these.
    assert_eq!(empty.color_slot([0, 0, 0, 255]), 111);
    assert_eq!(empty.color_slot([255, 255, 255, 255]), 76);
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let other = colliding(RED);
    let home = draw(&mut doc, layer, RED);
    let next = draw(&mut doc, layer, other);
    let wrapped = if home == 127 { FIRST_CUSTOM } else { home + 1 };
    assert_eq!(next, wrapped);
    assert_eq!((doc.color_slot(RED), doc.color_slot(other)), (home, next));
}

#[test]
fn concurrent_first_uses_of_one_colour_merge_into_one_entry() {
    let (mut a, mut b, layer) = pair();
    let index = draw(&mut a, layer, RED);
    assert_eq!(draw(&mut b, layer, RED), index);
    sync(&mut a, &mut b);
    sync(&mut b, &mut a);
    for doc in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        assert_eq!(doc.colors(), [(index, RED)]);
        assert_eq!(stroke_colors(doc, layer), [index, index]);
    }
}

#[test]
fn concurrent_colliding_colours_converge_on_one_winner() {
    let (mut a, mut b, layer) = pair();
    let other = colliding(RED);
    let index = draw(&mut a, layer, RED);
    assert_eq!(draw(&mut b, layer, other), index);
    sync(&mut a, &mut b);
    sync(&mut b, &mut a);
    let winner = color_of(&a, index).unwrap();
    assert!(winner == RED || winner == other);
    assert_eq!(color_of(&b, index), Some(winner));
    let loser = if winner == RED { other } else { RED };
    assert_ne!(draw(&mut a, layer, loser), index);
}

#[test]
fn a_malformed_entry_is_ignored_and_never_overwritten() {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    draw(&mut doc, layer, TEAL);
    let home = doc.color_slot(RED);
    let remote = replica(&doc);
    let before = remote.transact().state_vector();
    color_map(&remote)
        .unwrap()
        .insert(&mut remote.transact_mut(), home.to_string(), "newer");
    let update = remote.transact().encode_state_as_update_v1(&before);
    doc.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    assert_eq!(color_of(&doc, home), None);
    assert_ne!(draw(&mut doc, layer, RED), home);
    let remote = replica(&doc);
    let value = color_map(&remote)
        .unwrap()
        .get(&remote.transact(), &home.to_string());
    assert_eq!(value, Some(Out::Any(Any::from("newer"))));
}

#[test]
fn a_full_palette_gives_the_nearest_colour_and_stores_nothing() {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    for n in 0..119u8 {
        draw(&mut doc, layer, [n * 2, 0, 0, 255]);
    }
    assert_eq!(doc.colors().len(), 119);
    let index = doc.declare_color([100, 3, 0, 255]);
    assert_eq!(color_of(&doc, index), Some([100, 0, 0, 255]));
    draw(&mut doc, layer, [100, 3, 0, 255]);
    assert_eq!(doc.colors().len(), 119);
}

#[test]
fn undo_keeps_the_entry_a_peer_relies_on() {
    let (mut a, mut b, layer) = pair();
    a.enable_canvas_history();
    let index = draw(&mut a, layer, RED);
    sync(&mut a, &mut b);
    assert_eq!(draw(&mut b, layer, RED), index);
    assert!(a.canvas_undo(false));
    sync(&mut a, &mut b);
    sync(&mut b, &mut a);
    for doc in [&a, &b] {
        assert_eq!(stroke_colors(doc, layer), [index]);
        assert_eq!(color_of(doc, index), Some(RED));
    }
    assert!(a.canvas_undo(true));
    assert_eq!(stroke_colors(&a, layer), [index, index]);
    assert_eq!(a.colors(), [(index, RED)]);
}

#[test]
fn a_palette_change_alone_leaves_layer_caches_alone() {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    draw_preset(&mut doc, layer);
    let epoch = doc.layers()[0].epoch();
    draw(&mut doc, layer, TEAL);
    assert_eq!(
        doc.layers()[0].epoch(),
        epoch,
        "nor does authoring a new colour"
    );
    let cache = |doc: &Document| {
        let l = &doc.layers()[0];
        (
            l.epoch(),
            l.edit_cursor(),
            l.splice_revision(),
            l.removed().len(),
        )
    };
    let before = cache(&doc);
    let remote = replica(&doc);
    let state = remote.transact().state_vector();
    let map = color_map(&remote).unwrap();
    map.insert(&mut remote.transact_mut(), "9", Any::Buffer(RED.into()));
    let update = remote.transact().encode_state_as_update_v1(&state);
    doc.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    assert_eq!(color_of(&doc, 9), Some(RED));
    assert_eq!(cache(&doc), before);
}

fn shape(color: u8) -> BlockKind {
    BlockKind::Shape {
        shape: Shape::Rect,
        color: color.into(),
        size: 4.0,
        dashed: false,
        filled: false,
    }
}

/// Each way of putting a colour on something records it, and a peer gets both together.
#[test]
fn every_authoring_path_records_its_colour() {
    type Author = fn(&mut Document, LayerId, BlockId, u8);
    let paths: [(&str, Author); 6] = [
        ("new block", |d, layer, _, c| {
            d.add_block(layer, [0.0, 0.0, 9.0, 9.0], shape(c)).unwrap();
        }),
        ("restyled block", |d, layer, _, _| {
            let id = d.add_block(layer, [0.0, 0.0, 9.0, 9.0], shape(0)).unwrap();
            let c = d.declare_color(RED);
            d.set_kind(id, shape(c));
        }),
        ("recoloured stroke", |d, layer, _, c| {
            draw_preset(d, layer);
            assert_eq!(d.recolor_strokes(layer, &[0], c), 1);
        }),
        ("anchored stroke", |d, _, page, c| {
            let points = stroke::pack_stroke(&[[5.0, 5.0, 2.0], [9.0, 9.0, 2.0]], c);
            d.add_anchored_stroke(page, &points, 0, [0.0; 2], false, 0.0)
                .unwrap();
        }),
        ("recoloured anchored stroke", |d, _, page, _| {
            let points = stroke::pack_stroke(&[[5.0, 5.0, 2.0], [9.0, 9.0, 2.0]], 0);
            let handle = d
                .add_anchored_stroke(page, &points, 0, [0.0; 2], false, 0.0)
                .unwrap();
            let myelin_core::doc::ElementHandle::Ink { id, .. } = handle else {
                panic!()
            };
            let c = d.declare_color(RED);
            d.recolor_ink(page, id, c);
        }),
        ("highlighter", |d, layer, _, c| {
            let points = stroke::pack_stroke(
                &[[0.0, 0.0, 2.0], [10.0, 10.0, 2.0]],
                c | stroke::HIGHLIGHT,
            );
            d.add_stroke_geometry(layer, &Geometry::Packed(points))
                .unwrap();
        }),
    ];
    for (name, author) in paths {
        let (mut a, page) = new_page(&["text"]);
        let layer = a.layers()[0].id;
        let mut b = Document::load(&a.encode()).unwrap();
        let index = a.declare_color(RED);
        author(&mut a, layer, page, index);
        sync(&mut a, &mut b);
        assert_eq!(color_of(&b, index), Some(RED), "{name}");
        assert_eq!(stored(&b), [(index.to_string(), RED.to_vec())], "{name}");
    }
}

#[test]
fn a_copied_colour_is_reallocated_in_the_destination() {
    let mut source = Document::new();
    let layer = source.add_layer();
    let index = draw(&mut source, layer, RED);
    let mut destination = Document::new();
    let target = destination.add_layer();
    draw(&mut destination, target, colliding(RED));
    let copied = draw(&mut destination, target, color_of(&source, index).unwrap());
    assert_ne!(copied, index);
    assert_eq!(color_of(&destination, copied), Some(RED));
}

#[test]
fn pasting_remaps_colours_that_contend_for_one_slot_here_or_among_themselves() {
    let (red, other) = ([200, 10, 20, 255], colliding([200, 10, 20, 255]));
    let mut from = Document::new();
    let source = from.add_layer();
    // Both start at one slot, so the source keeps them in two and the destination must too.
    let slots = [draw(&mut from, source, red), draw(&mut from, source, other)];
    let lost = (FIRST_CUSTOM..128).find(|i| !slots.contains(i)).unwrap();
    from.add_block(source, [0., 0., 10., 10.], shape(lost))
        .unwrap();
    let mut elements: Vec<_> = (0..2)
        .map(|index| ElementHandle::Stroke {
            layer: source,
            index,
        })
        .collect();
    elements.push(ElementHandle::Block(from.blocks(source)[0].id));
    let clip = from.copy_elements(&elements, &Default::default());

    let mut to = Document::new();
    let layer = to.add_layer();
    // The second colour is already here, in the slot the first one had in the source.
    let held = draw(&mut to, layer, other);
    assert_eq!(held, slots[0]);
    to.enable_canvas_history();
    assert_eq!(to.paste_elements(&clip, layer, [5., 0.]).len(), 3);
    for doc in [&to, &Document::load(&to.encode()).unwrap()] {
        let pasted: Vec<_> = stroke_colors(doc, layer)[1..]
            .iter()
            .map(|i| color_of(doc, *i))
            .collect();
        assert_eq!(pasted, [Some(red), Some(other)]);
        let BlockKind::Shape { color, .. } = doc.blocks(layer)[0].kind else {
            panic!("shape")
        };
        assert_eq!(color, 0, "a colour the source had lost stays theme ink");
        assert_eq!(doc.colors().len(), 2);
    }
    assert!(to.canvas_undo(false));
    assert_eq!(stroke_colors(&to, layer).len(), 1);
}
