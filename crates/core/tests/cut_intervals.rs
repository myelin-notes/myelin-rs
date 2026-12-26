use myelin_core::{block::Id, doc::Document, stroke};

type Projection = Vec<(Id, Vec<[u32; 2]>)>;

fn projection(doc: &Document, expected: &[(f32, f32)]) -> Projection {
    let layer = &doc.layers()[0];
    let strokes = doc.strokes(layer.id, 0);
    assert_eq!(strokes.len(), expected.len());
    assert_eq!(layer.strokes() as usize, expected.len());
    strokes
        .into_iter()
        .zip(expected)
        .enumerate()
        .map(|(i, (words, &(left, right)))| {
            let index = i as u32;
            let id = doc.stroke_id(layer.id, index).unwrap();
            assert_eq!(layer.stroke_index(id), Some(index));
            assert_eq!(doc.stroke(layer.id, index).as_ref(), Some(&words));
            assert_eq!(layer.stroke_bounds()[i], stroke::bounds(&words));
            assert_eq!(stroke::unpack(words[0]).0, [left, 0., 1.]);
            assert_eq!(stroke::unpack(*words.last().unwrap()).0, [right, 0., 1.]);
            (id, words)
        })
        .collect()
}

fn concurrent(cuts: &[(f32, f32)], orders: &[&[usize]], expected: &[(f32, f32)]) {
    let mut seed = Document::new();
    let layer = seed.add_layer();
    seed.add_stroke(
        layer,
        &stroke::pack_stroke(&[[0., 0., 1.], [240., 0., 1.]], 3),
    );
    let snapshot = seed.encode();
    let state = seed.session(Document::FORMAT).unwrap().state_vector();
    let mut writers = Vec::new();
    let mut updates = Vec::new();
    for &(x, radius) in cuts {
        let mut author = Document::load(&snapshot).unwrap();
        author.cut_strokes(layer, &[([x, 0.], radius)]);
        updates.push(
            author
                .session(Document::FORMAT)
                .unwrap()
                .update_since(&state),
        );
        writers.push(author.encode());
    }
    let mut reference = None;
    for &order in orders {
        // A fresh receiver and the first author reopening its own unsynced cut.
        for start in [&snapshot, &writers[order[0]]] {
            let mut doc = Document::load(start).unwrap();
            for &i in order.iter().chain(order.iter().rev()) {
                doc.session(Document::FORMAT)
                    .unwrap()
                    .apply_update(&updates[i])
                    .unwrap();
            }
            let visible = projection(&doc, expected);
            let reopened = Document::load(&doc.encode()).unwrap();
            assert_eq!(projection(&reopened, expected), visible);
            assert_eq!(reference.get_or_insert_with(|| visible.clone()), &visible);
        }
    }
}

const BOTH: &[&[usize]] = &[&[0, 1], &[1, 0]];

// The sparse straight line samples every two units. A radius-five circle
// removes samples up to six units away, including the stroke radius.
#[test]
fn concurrent_disjoint_cuts_keep_every_gap_in_source_order() {
    concurrent(
        &[(40., 5.), (120., 5.), (200., 5.)],
        &[
            &[0, 1, 2],
            &[0, 2, 1],
            &[1, 0, 2],
            &[1, 2, 0],
            &[2, 0, 1],
            &[2, 1, 0],
        ],
        &[(0., 32.), (48., 112.), (128., 192.), (208., 240.)],
    );
}

#[test]
fn concurrent_overlapping_cuts_remove_the_union() {
    concurrent(&[(80., 5.), (88., 5.)], BOTH, &[(0., 72.), (96., 240.)]);
}

#[test]
fn concurrent_identical_cuts_leave_a_single_pair_of_fragments() {
    concurrent(&[(80., 5.), (80., 5.)], BOTH, &[(0., 72.), (88., 240.)]);
}

#[test]
fn complete_erasure_covers_a_concurrent_partial_cut() {
    concurrent(&[(120., 130.), (80., 5.)], BOTH, &[]);
}

#[test]
fn a_different_geometry_revision_never_uses_old_interval_coordinates() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let line = stroke::pack_stroke(&[[0., 0., 1.], [240., 0., 1.]], 2);
    a.add_stroke(layer, &line);
    let mut b = Document::load(&a.encode()).unwrap();
    a.cut_strokes(layer, &[([120., 0.], 5.)]);
    let replacement = stroke::pack_stroke(&[[0., 0., 1.], [32., 0., 1.]], 2);
    b.set_stroke_geometry(layer, 0, &replacement);
    let left = a.encode();
    a.apply_snapshot(&b.encode()).unwrap();
    b.apply_snapshot(&left).unwrap();
    for d in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        assert_eq!(d.strokes(layer, 0), [replacement.clone()]);
    }
}

#[test]
fn appending_after_a_split_keeps_the_existing_layer_projection() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let line = stroke::pack_stroke(&[[0., 0., 1.], [240., 0., 1.]], 2);
    a.add_stroke(layer, &line);
    a.cut_strokes(layer, &[([120., 0.], 5.)]);
    let mut b = Document::load(&a.encode()).unwrap();
    let epoch = b.layers()[0].epoch();
    a.add_stroke(layer, &line);
    b.apply_snapshot(&a.encode()).unwrap();
    assert_eq!(b.layers()[0].epoch(), epoch);
    assert_eq!(b.strokes(layer, 0), a.strokes(layer, 0));
    b.remove_stroke(layer, 2);
    assert_eq!(b.layers()[0].strokes(), 2);
    assert_eq!(
        b.strokes(layer, 0),
        Document::load(&b.encode()).unwrap().strokes(layer, 0)
    );
}

#[test]
fn replacing_and_recutting_a_fragment_does_not_change_its_siblings() {
    let mut a = Document::new();
    let l = a.add_layer();
    let line = stroke::pack_stroke(&[[0., 0., 1.], [240., 0., 1.]], 2);
    a.add_stroke(l, &line);
    a.cut_strokes(l, &[([120., 0.], 5.)]);
    let left = a.stroke_id(l, 0).unwrap();
    let right = a.stroke_id(l, 1).unwrap();
    let mut b = Document::load(&a.encode()).unwrap();
    let replacement = stroke::pack_stroke(&[[0., 0., 1.], [60., 0., 1.]], 2);
    assert!(a.set_stroke_geometry(l, 0, &replacement));
    a.cut_strokes(l, &[([30., 0.], 5.)]);
    b.apply_snapshot(&a.encode()).unwrap();
    let expected = &[(0., 22.), (38., 60.), (128., 240.)];
    let visible = projection(&a, expected);
    assert_eq!(projection(&b, expected), visible);
    assert_eq!(visible[0].0, left);
    assert_eq!(visible[2].0, right);
    b.remove_stroke(l, 1);
    a.apply_snapshot(&b.encode()).unwrap();
    for d in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        let after = projection(d, &[(0., 22.), (128., 240.)]);
        assert_eq!(after[0].0, left);
        assert_eq!(after[1].0, right);
    }
}
