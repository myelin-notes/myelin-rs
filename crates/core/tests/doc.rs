use myelin_core::{doc::Document, stroke::simplify};
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact};

fn stroke(x: f32, color: u8) -> Vec<[u32; 2]> {
    let mut pts: Vec<_> = (0..40).map(|i| [x + i as f32 * 3.0, (i as f32 * 0.4).sin() * 20.0, 2.0]).collect();
    simplify(&mut pts, color)
}

type Snapshot = Vec<(String, bool, Vec<Vec<[u32; 2]>>)>;

fn snapshot(d: &Document) -> Snapshot {
    d.layers().iter().map(|l| (l.id.to_string(), l.visible, d.strokes(l.id, 0))).collect()
}

#[test]
fn save_load_round_trip() {
    let mut d = Document::new();
    let (a, b, c) = (d.add_layer(), d.add_layer(), d.add_layer());
    d.add_stroke(a, &stroke(0.0, 1));
    d.add_stroke(a, &stroke(9000.0, 2));
    d.add_stroke(b, &stroke(0.0, 3));
    d.set_visible(b, false);
    d.move_layer(c, 0);
    let loaded = Document::load(&d.encode()).unwrap();
    let ids = |d: &Document| d.layers().iter().map(|l| l.id).collect::<Vec<_>>();
    assert_eq!(ids(&loaded), [c, a, b]);
    assert_eq!(snapshot(&loaded), snapshot(&d));
    assert_eq!(loaded.layers().iter().map(|l| l.strokes()).sum::<u32>(), 3);
}

#[test]
fn concurrent_edits_converge() {
    let mut a = Document::new();
    let (l1, l2) = (a.add_layer(), a.add_layer());
    a.add_stroke(l1, &stroke(0.0, 1));
    let mut b = Document::load(&a.encode()).unwrap();

    a.add_stroke(l2, &stroke(10.0, 2));
    a.move_layer(l1, 1);
    let lb = b.add_layer();
    b.add_stroke(lb, &stroke(20.0, 3));
    b.add_stroke(l1, &stroke(30.0, 4));

    let (ua, ub) = (a.encode(), b.encode());
    a.apply_update(&ub).unwrap();
    b.apply_update(&ua).unwrap();
    assert_eq!(a.layers().len(), 3);
    assert_eq!(snapshot(&a), snapshot(&b));
    let orders = |d: &Document| d.layers().iter().map(|l| l.order).collect::<Vec<_>>();
    assert_eq!(orders(&a), orders(&b));

    let (epoch, n) = (a.epoch(), a.strokes(l1, 0).len());
    a.add_stroke(l1, &stroke(40.0, 5));
    assert_eq!(a.epoch(), epoch);
    assert_eq!(a.strokes(l1, n), vec![stroke(40.0, 5)]);
    b.apply_update(&a.encode()).unwrap();
    assert_ne!(b.epoch(), epoch);
    assert_eq!(b.strokes(l1, n).len(), 1);
}

#[test]
fn malformed_input_never_panics() {
    assert!(Document::load(&[0xff; 32]).is_err());
    let mut d = Document::new();
    let l = d.add_layer();
    d.add_stroke(l, &stroke(0.0, 1));
    let full = d.encode();
    let _ = Document::load(&full[..full.len() / 2]);

    let ydoc = Doc::new();
    let layers = ydoc.get_or_insert_map("layers");
    let valid = stroke(0.0, 1);
    {
        let mut txn = ydoc.transact_mut();
        let strokes = ArrayPrelim::from([
            In::from(Any::Buffer(vec![1u8; 7].into())),
            In::from(Any::Buffer(bytemuck::cast_slice::<_, u8>(&valid).into())),
            In::from(Any::from("not a buffer")),
        ]);
        layers.insert(&mut txn, "a-1", MapPrelim::from_iter([("strokes", In::from(strokes))]));
        layers.insert(&mut txn, "x", MapPrelim::default());
        layers.insert(&mut txn, "y", Any::from(5.0));
    }
    let bytes = ydoc.transact().encode_state_as_update_v1(&StateVector::default());
    let d = Document::load(&bytes).unwrap();
    let id = "a-1".parse().unwrap();
    assert_eq!(d.layers().len(), 1);
    assert!(d.layers()[0].visible && d.layers()[0].order == 0.0);
    assert_eq!(d.layers()[0].strokes(), 3);
    let bounds = d.layers()[0].stroke_bounds();
    assert!(bounds[0][0].is_nan() && bounds[2][0].is_nan() && bounds[1][0] < bounds[1][2]);
    assert_eq!(d.stroke(id, 1), Some(valid.clone()));
    assert_eq!(d.stroke(id, 0), None);
    assert_eq!(d.strokes(id, 0), vec![valid.clone()]);
    assert_eq!(d.strokes(id, 1), vec![valid]);
}
