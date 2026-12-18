use myelin_core::{
    block::{BlockId, BlockKind, Segment},
    doc::{Document, ElementHandle},
};
use yrs::{Any, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact};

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

#[test]
fn round_trip_all_kinds() {
    let mut d = Document::new();
    let l = d.add_layer();
    let pdf = BlockKind::Pdf {
        blob: "b-1".into(),
        pages: vec![[612.0, 792.0], [595.0, 842.0]],
    };
    let transcript = vec![
        Segment {
            start: 0.0,
            end: 1.5,
            text: "hello".into(),
        },
        Segment {
            start: 1.5,
            end: 3.0,
            text: "wörld".into(),
        },
    ];
    let audio = BlockKind::Audio {
        blob: Some("b-2".into()),
        transcript,
    };
    let ids = [
        d.add_block(l, [1.0, 2.0, 30.0, 4.0], text("hi")).unwrap(),
        d.add_block(l, [5.0, 6.0, 70.0, 8.0], latex()).unwrap(),
        d.add_block(l, [9.0, 10.0, 110.0, 12.0], pdf.clone())
            .unwrap(),
        d.add_block(
            l,
            [0.0, 0.0, 280.0, 64.0],
            BlockKind::Audio {
                blob: None,
                transcript: vec![],
            },
        )
        .unwrap(),
    ];
    d.set_kind(ids[3], audio.clone());
    d.set_kind(ids[0], text("edited"));
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(loaded.blocks(l), d.blocks(l));
    assert_eq!(
        loaded.blocks(l).iter().map(|e| e.id).collect::<Vec<_>>(),
        ids
    );
    assert_eq!(loaded.blocks(l)[0].kind, text("edited"));
    assert_eq!(loaded.blocks(l)[2].kind, pdf);
    assert_eq!(loaded.blocks(l)[3].kind, audio);
}

#[test]
fn loaded_doc_adds_above_existing_blocks() {
    let mut d = Document::new();
    let l = d.add_layer();
    d.add_block(l, [0.0; 4], text("a"));
    let mut loaded = Document::load(&d.encode()).unwrap();
    let b = loaded.add_block(l, [0.0; 4], text("b")).unwrap();
    assert_eq!(loaded.blocks(l).last().unwrap().id, b);
    let again = Document::load(&loaded.encode()).unwrap();
    assert_eq!(again.blocks(l).last().unwrap().id, b);
}

#[test]
fn removing_layer_drops_blocks() {
    let mut d = Document::new();
    let (a, b) = (d.add_layer(), d.add_layer());
    let ea = d.add_block(a, [0.0; 4], text("a")).unwrap();
    d.add_block(b, [0.0; 4], text("b"));
    d.remove_layer(a);
    assert!(d.find_block(ea).is_none());
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(
        loaded
            .layers()
            .iter()
            .map(|l| loaded.blocks(l.id).len())
            .sum::<usize>(),
        1
    );
}

#[test]
fn malformed_blocks_are_skipped() {
    let yd = Doc::new();
    let root = yd.get_or_insert_map("layers");
    {
        let mut txn = yd.transact_mut();
        let any = |a: Any| In::from(a);
        let el = |fields: &[(&str, Any)]| {
            MapPrelim::from_iter(fields.iter().map(|(k, v)| (k.to_string(), any(v.clone()))))
        };
        let good = [
            ("kind", "latex".into()),
            ("x", 1.0.into()),
            ("y", 1.0.into()),
            ("w", 5.0.into()),
            ("h", 5.0.into()),
            ("src", "a".into()),
        ];
        let layer = root.insert(&mut txn, "a-1", MapPrelim::default());
        let blocks = layer.insert(&mut txn, "blocks", MapPrelim::default());
        blocks.insert(&mut txn, "a-0", el(&good));
        blocks.insert(
            &mut txn,
            "unknown-kind",
            el(&[("kind", "video".into()), ("x", 0.0.into())]),
        );
        blocks.insert(
            &mut txn,
            "nan",
            el(&[
                ("kind", "latex".into()),
                ("x", f64::NAN.into()),
                ("y", 0.0.into()),
                ("w", 1.0.into()),
                ("h", 1.0.into()),
                ("src", "".into()),
            ]),
        );
        blocks.insert(
            &mut txn,
            "neg",
            el(&[
                ("kind", "latex".into()),
                ("x", 0.0.into()),
                ("y", 0.0.into()),
                ("w", (-1.0).into()),
                ("h", 1.0.into()),
                ("src", "".into()),
            ]),
        );
        blocks.insert(
            &mut txn,
            "bad-pdf",
            el(&[
                ("kind", "pdf".into()),
                ("x", 0.0.into()),
                ("y", 0.0.into()),
                ("w", 1.0.into()),
                ("h", 1.0.into()),
                ("blob", "b".into()),
                ("pages", Any::Buffer(vec![0u8; 5].into())),
            ]),
        );
        blocks.insert(&mut txn, "not-a-map", In::from(Any::from(3.0)));
    }
    let bytes = yd
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    let d = Document::load(&bytes).unwrap();
    let ids: Vec<_> = d
        .blocks("a-1".parse().unwrap())
        .iter()
        .map(|e| e.id.to_string())
        .collect();
    assert_eq!(ids, ["a-0"]);
}

#[test]
fn hit_picks_topmost_visible() {
    let mut d = Document::new();
    let (lo, hi) = (d.add_layer(), d.add_layer());
    let a = d.add_block(lo, [0.0, 0.0, 50.0, 50.0], text("a")).unwrap();
    let b = d.add_block(lo, [0.0, 0.0, 50.0, 50.0], text("b")).unwrap();
    let top = d.add_block(hi, [0.0, 0.0, 20.0, 20.0], latex()).unwrap();
    let hit = |d: &Document, p, accept: fn(&BlockKind) -> bool| d.hit(p, 0.0, false, accept);
    let p = [10.0, 10.0];
    assert_eq!(hit(&d, p, |_| true), Some(ElementHandle::Block(top)));
    assert_eq!(
        hit(&d, [30.0, 30.0], |_| true),
        Some(ElementHandle::Block(b))
    );
    assert_eq!(
        hit(&d, p, |k| matches!(k, BlockKind::Text { .. })),
        Some(ElementHandle::Block(b))
    );
    d.set_visible(hi, false);
    assert_eq!(hit(&d, p, |_| true), Some(ElementHandle::Block(b)));
    d.remove(&ElementHandle::Block(b));
    assert_eq!(hit(&d, p, |_| true), Some(ElementHandle::Block(a)));
}

#[test]
fn later_pdf_hit_over_earlier_text() {
    let mut d = Document::new();
    let l = d.add_layer();
    d.add_block(l, [0.0, 0.0, 50.0, 50.0], text("a")).unwrap();
    let pdf = BlockKind::Pdf {
        blob: "b-1".into(),
        pages: vec![[10.0, 10.0]],
    };
    let top = d.add_block(l, [20.0, 20.0, 50.0, 50.0], pdf).unwrap();
    assert_eq!(
        d.hit([30.0, 30.0], 0.0, false, |_| true),
        Some(ElementHandle::Block(top))
    );
}

#[test]
fn block_key_round_trips_and_rejects_malformed() {
    let id = BlockId {
        counter: 7,
        client: 0xabc,
    };
    assert_eq!(id.to_string(), "abc-7");
    assert_eq!("abc-7".parse(), Ok(id));
    for bad in ["zz-1", "abc", "1-x", "01-5", "1-", "-1"] {
        assert!(bad.parse::<BlockId>().is_err(), "{bad}");
    }
}

#[test]
fn malformed_transcript_entries_are_dropped() {
    let yd = Doc::new();
    let root = yd.get_or_insert_map("layers");
    {
        let mut txn = yd.transact_mut();
        let seg = |s: f64, e: Any, t: Any| {
            Any::from(std::collections::HashMap::from([
                ("start".to_string(), s.into()),
                ("end".to_string(), e),
                ("text".to_string(), t),
            ]))
        };
        let transcript = Any::from(vec![
            seg(0.0, 1.0.into(), "ok".into()),
            seg(1.0, "x".into(), "bad end".into()),
            seg(f64::NAN, 2.0.into(), "nan".into()),
            seg(2.0, 3.0.into(), 7.0.into()),
            Any::from(5.0),
        ]);
        let fields = [
            ("kind", "audio".into()),
            ("x", 0.0.into()),
            ("y", 0.0.into()),
            ("w", 1.0.into()),
            ("h", 1.0.into()),
            ("transcript", transcript),
        ];
        let layer = root.insert(&mut txn, "a-1", MapPrelim::default());
        let blocks = layer.insert(&mut txn, "blocks", MapPrelim::default());
        blocks.insert(
            &mut txn,
            "a-0",
            MapPrelim::from_iter(
                fields
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), In::from(v))),
            ),
        );
    }
    let d = Document::load(
        &yd.transact()
            .encode_state_as_update_v1(&StateVector::default()),
    )
    .unwrap();
    let BlockKind::Audio { blob, transcript } = &d.blocks("a-1".parse().unwrap())[0].kind
    else {
        panic!()
    };
    assert_eq!(*blob, None);
    assert_eq!(
        *transcript,
        [Segment {
            start: 0.0,
            end: 1.0,
            text: "ok".into()
        }]
    );
}
