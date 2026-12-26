use myelin_core::{
    block::{BlockKind, Id, Page},
    doc::{Document, ElementHandle, LayerId, PaintRun},
    stroke::pack_stroke,
};

fn line(doc: &mut Document, layer: LayerId) -> Id {
    doc.add_stroke(layer, &pack_stroke(&[[0., 10., 2.], [240., 10., 2.]], 1));
    doc.stroke_id(layer, doc.layers()[0].strokes() - 1).unwrap()
}

fn label(doc: &mut Document, layer: LayerId) -> Id {
    doc.add_block(
        layer,
        [0., 0., 240., 20.],
        BlockKind::Text {
            text: "x".into(),
            size: 16.,
            color: 2,
        },
    )
    .unwrap()
}

fn order(doc: &Document) -> Vec<Id> {
    let l = &doc.layers()[0];
    let mut ids = Vec::new();
    for run in l.paint_order() {
        match run {
            PaintRun::Block(id) => ids.push(id),
            PaintRun::Ink(_, inks) => ids.extend(inks.iter()),
            PaintRun::Strokes(range) => {
                ids.extend(range.map(|i| doc.stroke_id(l.id, i).unwrap()))
            }
        }
    }
    ids
}

fn check(doc: &Document, expected: &[Id]) {
    assert_eq!(order(doc), expected);
    assert_eq!(order(&Document::load(&doc.encode()).unwrap()), expected);
}

fn merge(a: &mut Document, b: &mut Document) {
    let mut left = a.session(Document::FORMAT).unwrap();
    let mut right = b.session(Document::FORMAT).unwrap();
    let x = left.update_since(&right.state_vector());
    let y = right.update_since(&left.state_vector());
    for _ in 0..2 {
        left.apply_update(&y).unwrap();
        right.apply_update(&x).unwrap();
    }
}

#[test]
fn moved_ink_keeps_geometry_slots_and_hit_order_on_both_peers() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let first = line(&mut a, layer);
    let text = label(&mut a, layer);
    let last = line(&mut a, layer);
    let mut b = Document::load(&a.encode()).unwrap();
    let epochs = [a.layers()[0].epoch(), b.layers()[0].epoch()];
    let ink = ElementHandle::Stroke { layer, index: 1 };
    let hit = |doc: &Document| doc.hit([20., 10.], 0., true, |_| true);
    assert_eq!(hit(&a), Some(ink.clone()));
    assert!(a.reorder(layer, &[ink], false));
    merge(&mut a, &mut b);
    for (doc, epoch) in [&a, &b].into_iter().zip(epochs) {
        check(doc, &[first, last, text]);
        assert_eq!(doc.layers()[0].epoch(), epoch);
        assert_eq!(doc.stroke_id(layer, 1), Some(last));
        assert_eq!(hit(doc), Some(ElementHandle::Block(text)));
        assert_eq!(
            doc.hit([20., 10.], 0., true, |_| false),
            Some(ElementHandle::Stroke { layer, index: 1 })
        );
    }
}

#[test]
fn multi_selection_moves_one_neighbor_per_run_inside_each_band() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let page = |doc: &mut Document| {
        doc.add_block(layer, [0., 0., 200., 200.], BlockKind::Page(Page::custom()))
            .unwrap()
    };
    let p = page(&mut d);
    let a = line(&mut d, layer);
    let b = label(&mut d, layer);
    let c = line(&mut d, layer);
    let q = page(&mut d);
    let e = label(&mut d, layer);
    let f = line(&mut d, layer);
    check(&d, &[p, q, a, b, c, e, f]);
    assert!(!d.reorder(layer, &[ElementHandle::Block(q)], true));
    let selected = [
        ElementHandle::Block(e),
        ElementHandle::Block(p),
        ElementHandle::Block(b),
        ElementHandle::Stroke { layer, index: 0 },
    ];
    assert!(d.reorder(layer, &selected, true));
    check(&d, &[q, p, c, a, b, f, e]);
    assert!(d.reorder(layer, &selected, false));
    check(&d, &[p, q, a, b, c, e, f]);
}

#[test]
fn label_can_sit_between_independent_survivors() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let left = line(&mut a, layer);
    let text = label(&mut a, layer);
    a.cut_strokes(layer, &[([120., 10.], 5.)]);
    let right = a.stroke_id(layer, 1).unwrap();
    check(&a, &[left, right, text]);
    let mut b = Document::load(&a.encode()).unwrap();
    assert!(a.reorder(layer, &[ElementHandle::Block(text)], false));
    merge(&mut a, &mut b);
    for doc in [&a, &b] {
        check(doc, &[left, text, right]);
        assert_eq!(
            doc.hit([30., 10.], 0., true, |_| true),
            Some(ElementHandle::Block(text))
        );
        assert_eq!(
            doc.hit([200., 10.], 0., true, |_| true),
            Some(ElementHandle::Stroke { layer, index: 1 })
        );
    }
    b.remove_stroke(layer, 0);
    merge(&mut a, &mut b);
    for doc in [&a, &b] {
        check(doc, &[text, right]);
    }
}

#[test]
fn competing_moves_keep_one_winning_placement() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let x = label(&mut a, layer);
    let y = line(&mut a, layer);
    let z = label(&mut a, layer);
    let mut b = Document::load(&a.encode()).unwrap();
    let selected = [ElementHandle::Stroke { layer, index: 0 }];
    assert!(a.reorder(layer, &selected, true));
    assert!(b.reorder(layer, &selected, false));
    merge(&mut a, &mut b);
    let winner = order(&a);
    assert!(winner == [x, z, y] || winner == [y, x, z], "{winner:?}");
    for doc in [&a, &b] {
        check(doc, &winner);
    }
}

#[test]
fn concurrent_deletion_never_resurrects_a_moved_stroke() {
    let mut a = Document::new();
    let layer = a.add_layer();
    line(&mut a, layer);
    let text = label(&mut a, layer);
    let survivor = line(&mut a, layer);
    let mut b = Document::load(&a.encode()).unwrap();
    assert!(a.reorder(layer, &[ElementHandle::Stroke { layer, index: 0 }], true));
    b.remove_stroke(layer, 0);
    merge(&mut a, &mut b);
    for doc in [&a, &b] {
        check(doc, &[text, survivor]);
    }
}

#[test]
fn repeated_moves_match_tauri_for_every_selection_of_mixed_elements() {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let ids = [
        line(&mut doc, layer),
        label(&mut doc, layer),
        line(&mut doc, layer),
        label(&mut doc, layer),
        line(&mut doc, layer),
    ];
    let mut expected = ids;
    for mask in 0_u32..32 {
        for higher in [true, false] {
            let selected =
                |id: Id| mask & (1 << ids.iter().position(|&v| v == id).unwrap()) != 0;
            let handles: Vec<_> = ids
                .iter()
                .enumerate()
                .filter(|(_, id)| selected(**id))
                .map(|(i, &id)| {
                    if i % 2 == 0 {
                        ElementHandle::Stroke {
                            layer,
                            index: (i / 2) as u32,
                        }
                    } else {
                        ElementHandle::Block(id)
                    }
                })
                .collect();
            // Tauri's element-ordering.ts scans from the destination edge.
            let old = expected;
            for step in 1..ids.len() {
                let (from, to) = if higher {
                    (ids.len() - step - 1, ids.len() - step)
                } else {
                    (step, step - 1)
                };
                if selected(expected[from]) && !selected(expected[to]) {
                    expected.swap(from, to);
                }
            }
            assert_eq!(doc.reorder(layer, &handles, higher), old != expected);
            assert_eq!(order(&doc), expected, "mask={mask}, higher={higher}");
        }
    }
    check(&doc, &expected);
}

#[test]
fn cutting_a_moved_stroke_keeps_the_new_sibling_beside_it() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let left = line(&mut a, layer);
    let text = label(&mut a, layer);
    let above = label(&mut a, layer);
    assert!(a.reorder(layer, &[ElementHandle::Stroke { layer, index: 0 }], true));
    check(&a, &[text, left, above]);
    let mut b = Document::load(&a.encode()).unwrap();
    a.cut_strokes(layer, &[([120., 10.], 5.)]);
    let right = a.stroke_id(layer, 1).unwrap();
    merge(&mut a, &mut b);
    for doc in [&a, &b] {
        check(doc, &[text, left, right, above]);
    }
}

#[test]
fn deleting_across_markers_preserves_survivors_and_cached_order() {
    let mut a = Document::new();
    let l = a.add_layer();
    let first = line(&mut a, l);
    let back = label(&mut a, l);
    line(&mut a, l);
    let second = label(&mut a, l);
    line(&mut a, l);
    let last = line(&mut a, l);
    let mut b = Document::load(&a.encode()).unwrap();
    assert!(a.reorder(l, &[ElementHandle::Stroke { layer: l, index: 1 }], true));
    merge(&mut a, &mut b);
    let _ = b.layers()[0].paint_order();
    a.replace_strokes(l, &[1, 2], &[]);
    merge(&mut a, &mut b);
    for doc in [&a, &b] {
        check(doc, &[first, back, second, last]);
    }
    b.remove_block(back);
    let added = line(&mut b, l);
    merge(&mut a, &mut b);
    for doc in [&a, &b] {
        check(doc, &[first, second, last, added]);
    }
}

#[test]
fn concurrent_reorder_moves_only_the_uuid_seen_by_the_mover() {
    for explicit in [false, true] {
        let mut a = Document::new();
        let l = a.add_layer();
        let left = line(&mut a, l);
        let text = label(&mut a, l);
        let top = label(&mut a, l);
        let handle = ElementHandle::Stroke { layer: l, index: 0 };
        if explicit {
            assert!(a.reorder(l, std::slice::from_ref(&handle), true));
        }
        let mut b = Document::load(&a.encode()).unwrap();
        let epoch = b.layers()[0].epoch();
        assert!(a.reorder(l, &[handle], true));
        b.cut_strokes(l, &[([120., 10.], 5.)]);
        let right = b.stroke_id(l, 1).unwrap();
        assert_eq!(b.layers()[0].epoch(), epoch);
        merge(&mut a, &mut b);
        let expected = if explicit {
            [text, right, top, left]
        } else {
            [right, text, left, top]
        };
        for doc in [&a, &b] {
            check(doc, &expected);
        }
    }
}
