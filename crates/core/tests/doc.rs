mod common;

use common::KEYS;
use myelin_core::{
    block::{Block, BlockKind},
    doc::{Document, ElementHandle, LayerId},
    stroke::simplify,
};
use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact};

fn stroke(x: f32, color: u8) -> Vec<[u32; 2]> {
    let mut pts: Vec<_> = (0..40)
        .map(|i| [x + i as f32 * 3.0, (i as f32 * 0.4).sin() * 20.0, 2.0])
        .collect();
    simplify(&mut pts, color)
}

type Snapshot = Vec<(String, bool, Vec<Vec<[u32; 2]>>)>;

fn snapshot(d: &Document) -> Snapshot {
    d.layers()
        .iter()
        .map(|l| (l.id.to_string(), l.visible, d.strokes(l.id, 0)))
        .collect()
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
    a.apply_snapshot(&ub).unwrap();
    b.apply_snapshot(&ua).unwrap();
    assert_eq!(a.layers().len(), 3);
    assert_eq!(snapshot(&a), snapshot(&b));
    let orders = |d: &Document| d.layers().iter().map(|l| l.order).collect::<Vec<_>>();
    assert_eq!(orders(&a), orders(&b));

    let n = a.strokes(l1, 0).len();
    a.add_stroke(l1, &stroke(40.0, 5));
    assert_eq!(a.strokes(l1, n), vec![stroke(40.0, 5)]);
    b.apply_snapshot(&a.encode()).unwrap();
    assert_eq!(b.strokes(l1, n).len(), 1);
}

type Cache = Vec<(LayerId, u64, bool, Vec<[u32; 4]>, Vec<Block>)>;

fn cache(d: &Document) -> Cache {
    let bits = |b: &[f32; 4]| b.map(f32::to_bits);
    d.layers()
        .iter()
        .map(|l| {
            (
                l.id,
                l.order.to_bits(),
                l.visible,
                l.stroke_bounds().iter().map(bits).collect(),
                d.blocks(l.id).to_vec(),
            )
        })
        .collect()
}

fn sync(from: &Document, to: &mut Document) {
    to.apply_snapshot(&from.encode()).unwrap();
    assert_eq!(cache(to), cache(&Document::load(&to.encode()).unwrap()));
}

fn text(s: &str) -> BlockKind {
    BlockKind::Text {
        text: s.into(),
        size: 20.0,
        color: 0,
    }
}

#[test]
fn remote_updates_patch_caches_incrementally() {
    let mut a = Document::new();
    let (l1, l2) = (a.add_layer(), a.add_layer());
    a.add_stroke(l1, &stroke(0.0, 1));
    a.add_stroke(l1, &stroke(100.0, 2));
    let mut b = Document::load(&a.encode()).unwrap();
    let layer_epoch =
        |d: &Document, id| d.layers().iter().find(|l| l.id == id).unwrap().epoch();
    let (epoch, e1) = (b.epoch(), layer_epoch(&b, l1));

    a.add_stroke(l1, &stroke(200.0, 3));
    sync(&a, &mut b);
    assert_eq!((b.epoch(), layer_epoch(&b, l1)), (epoch, e1));

    a.remove_stroke(l1, 0);
    sync(&a, &mut b);
    assert_eq!(b.layers()[0].removed(), [0]);
    assert_eq!(layer_epoch(&b, l1), e1);
    assert_ne!(b.epoch(), epoch);

    // Concurrent appends interleave by client id, so one side sees an insert below its own stroke.
    a.add_stroke(l1, &stroke(300.0, 4));
    b.add_stroke(l1, &stroke(400.0, 5));
    let (ea, eb) = (layer_epoch(&a, l1), layer_epoch(&b, l1));
    sync(&b, &mut a);
    sync(&a, &mut b);
    assert!(layer_epoch(&a, l1) != ea || layer_epoch(&b, l1) != eb);
    assert_eq!(a.strokes(l1, 0), b.strokes(l1, 0));

    let (e2, rev) = (layer_epoch(&b, l2), b.blocks_rev());
    let blk = a.add_block(l2, [0.0, 0.0, 10.0, 10.0], text("x")).unwrap();
    sync(&a, &mut b);
    a.set_kind(blk, text("y"));
    a.set_rect(&ElementHandle::Block(blk), [5.0, 5.0, 20.0, 20.0]);
    a.set_visible(l1, false);
    a.move_layer(l2, 0);
    sync(&a, &mut b);
    assert_eq!(layer_epoch(&b, l2), e2);
    assert!(b.blocks_rev() > rev);
    let newest = b.add_block(l2, [0.0; 4], text("z")).unwrap();
    assert_ne!(newest, blk);
    assert_eq!(b.blocks(l2).last().unwrap().id, newest);

    a.remove_block(blk);
    a.remove_layer(l1);
    let l3 = a.add_layer();
    a.add_stroke(l3, &stroke(0.0, 6));
    sync(&a, &mut b);
    assert_eq!(b.layers().len(), 2);

    let rev = b.blocks_rev();
    sync(&a, &mut b);
    assert_eq!(b.blocks_rev(), rev);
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
    let buckets = ydoc.get_or_insert_map("buckets");
    let valid = stroke(0.0, 1);
    {
        let mut txn = ydoc.transact_mut();
        let strokes = ArrayPrelim::from([
            In::from(Any::Buffer(vec![1u8; 7].into())),
            In::from(Any::Buffer(
                [
                    1u128.to_be_bytes().as_slice(),
                    bytemuck::cast_slice::<_, u8>(&valid),
                ]
                .concat()
                .into(),
            )),
            In::from(Any::from("not a buffer")),
        ]);
        layers.insert(&mut txn, KEYS[1], MapPrelim::default());
        buckets.insert(
            &mut txn,
            KEYS[1],
            MapPrelim::from_iter([("strokes", In::from(strokes))]),
        );
        layers.insert(&mut txn, "x", MapPrelim::default());
        layers.insert(&mut txn, "y", Any::from(5.0));
    }
    let bytes = [
        b"MYELIN\x01\x01".as_slice(),
        &ydoc
            .transact()
            .encode_state_as_update_v1(&StateVector::default()),
    ]
    .concat();
    let d = Document::load(&bytes).unwrap();
    let id = KEYS[1].parse().unwrap();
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
