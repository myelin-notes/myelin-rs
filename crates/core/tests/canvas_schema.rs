use myelin_core::doc::Document;
use yrs::{Any, Doc, Map, MapPrelim, Out, ReadTxn, Transact, Update, updates::decoder::Decode};

fn replica(bytes: &[u8]) -> Doc {
    let doc = Doc::new();
    doc.transact_mut()
        .apply_update(
            Update::decode_v1(bytes.strip_prefix(b"MYELIN\x01\x01").unwrap()).unwrap(),
        )
        .unwrap();
    doc
}

#[test]
fn concurrent_layer_extension_survives_visibility_edit_and_reload() {
    let mut canvas = Document::new();
    let id = canvas.add_layer();
    let key = id.to_string();
    let remote = replica(&canvas.encode());
    let before = remote.transact().state_vector();
    let layers = remote.get_or_insert_map("layers");
    let Out::YMap(layer) = layers.get(&remote.transact(), &key).unwrap() else {
        panic!("expected shared layer");
    };
    layer.insert(&mut remote.transact_mut(), "future", "保留🌊");
    let buckets = remote.get_or_insert_map("buckets");
    let Out::YMap(bucket) = buckets.get(&remote.transact(), &key).unwrap() else {
        panic!("expected shared bucket");
    };
    assert!(!layer.contains_key(&remote.transact(), "blocks"));
    let Out::YMap(blocks) = bucket.get(&remote.transact(), "blocks").unwrap() else {
        panic!("expected shared blocks");
    };
    blocks.insert(
        &mut remote.transact_mut(),
        "12345678-9abc-4def-8123-000000000004",
        MapPrelim::from_iter([
            ("kind", Any::from("future-block")),
            ("x", Any::from(0.0)),
            ("y", Any::from(0.0)),
            ("w", Any::from(25.0)),
            ("h", Any::from(50.0)),
            ("payload", Any::Buffer(vec![0, 255, 128].into())),
        ]),
    );
    let delta = remote.transact().encode_state_as_update_v1(&before);
    canvas.set_visible(id, false);
    canvas
        .session(Document::FORMAT)
        .unwrap()
        .apply_update(&delta)
        .unwrap();
    canvas
        .session(Document::FORMAT)
        .unwrap()
        .apply_update(&delta)
        .unwrap();

    let mut reopened = Document::load(&canvas.encode()).unwrap();
    assert!(!reopened.layers()[0].visible);
    reopened.set_visible(id, true);
    let check = replica(&reopened.encode());
    let txn = check.transact();
    let Out::YMap(layer) = txn.get_map("layers").unwrap().get(&txn, &key).unwrap() else {
        panic!("lost layer");
    };
    assert_eq!(
        layer.get(&txn, "future"),
        Some(Out::Any(Any::from("保留🌊")))
    );
    let Out::YMap(bucket) = txn.get_map("buckets").unwrap().get(&txn, &key).unwrap() else {
        panic!("lost bucket");
    };
    assert!(!bucket.contains_key(&txn, "visible"));
    let Out::YMap(blocks) = bucket.get(&txn, "blocks").unwrap() else {
        panic!("lost blocks");
    };
    let Out::YMap(block) = blocks
        .get(&txn, "12345678-9abc-4def-8123-000000000004")
        .unwrap()
    else {
        panic!("lost unknown block");
    };
    assert_eq!(
        block.get(&txn, "payload"),
        Some(Out::Any(Any::Buffer(vec![0, 255, 128].into())))
    );
    assert_eq!(layer.get(&txn, "visible"), Some(Out::Any(Any::Bool(true))));
}

#[test]
fn trailing_bytes_rejected_before_remote_changes_take_effect() {
    let mut local = Document::new();
    local.add_layer();
    let original = local.encode();
    let mut remote = Document::load(&original).unwrap();
    remote.add_layer();
    let mut malformed = remote.encode();
    malformed.extend_from_slice(&[0, 0]);
    assert!(Document::load(&malformed).is_err());
    assert!(local.apply_snapshot(&malformed).is_err());
    assert_eq!(local.encode(), original);
    assert_eq!(local.layers().len(), 1);
    local.apply_snapshot(&remote.encode()).unwrap();
    assert_eq!(local.layers().len(), 2);
}

const EMPTY: &[u8] = b"MYELIN\x01\x01\x00\x00";

#[test]
fn empty_snapshot_and_format_rejection() {
    let mut doc = Document::load(EMPTY).unwrap();
    assert_eq!(doc.encode(), EMPTY);
    doc.add_layer();
    let before = doc.encode();
    for input in (0..EMPTY.len()).map(|i| &EMPTY[..i]).chain([
        &EMPTY[8..],
        include_bytes!("fixtures/unmarked-rust.bin").as_slice(),
        include_bytes!("fixtures/tauri-yjs-v1.bin").as_slice(),
        b"MYELIN\x02\x01\x00\x00",
        b"MYELIN\x01\x02\x00\x00",
    ]) {
        assert!(Document::load(input).is_err());
        assert!(doc.apply_snapshot(input).is_err());
        assert_eq!(doc.encode(), before);
    }
    assert!(doc.session(b"MYELIN\x02\x01").is_err());
    assert!(doc.session(b"MYELIN\x01\x02").is_err());
    assert!(doc.session(&[]).is_err());
}

#[test]
fn raw_deltas_survive_out_of_order_delivery_and_checkpoint() {
    let mut a = Document::new();
    let mut b = Document::load(&a.encode()).unwrap();
    let start = b.session(Document::FORMAT).unwrap().state_vector();
    let id = a.add_layer();
    let sender = a.session(Document::FORMAT).unwrap();
    let first = sender.update_since(&start);
    let middle = sender.state_vector();
    a.set_visible(id, false);
    let second = a.session(Document::FORMAT).unwrap().update_since(&middle);
    assert!(Document::load(&first).is_err());
    assert!(Update::decode_v1(&second).is_ok());
    let mut receiver = b.session(Document::FORMAT).unwrap();
    receiver.apply_update(&second).unwrap();
    let mut b = Document::load(&b.encode()).unwrap();
    let mut receiver = b.session(Document::FORMAT).unwrap();
    receiver.apply_update(&first).unwrap();
    receiver.apply_update(&first).unwrap();
    assert_eq!(b.layers()[0].id, id);
    assert!(!b.layers()[0].visible);
    let state = b.session(Document::FORMAT).unwrap().state_vector();
    a.remove_layer(id);
    let deletion = a.session(Document::FORMAT).unwrap().update_since(&state);
    let mut receiver = b.session(Document::FORMAT).unwrap();
    receiver.apply_update(&deletion).unwrap();
    assert!(b.layers().is_empty());
}

#[test]
fn concurrent_session_updates_converge_without_snapshot_headers() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let mut b = Document::load(&a.encode()).unwrap();
    let base = a.session(Document::FORMAT).unwrap().state_vector();
    a.set_visible(layer, false);
    let new_layer = b.add_layer();
    let mut left = a.session(Document::FORMAT).unwrap();
    let mut right = b.session(Document::FORMAT).unwrap();
    let da = left.update_since(&base);
    let db = right.update_since(&base);
    let mut invalid = db.clone();
    invalid.push(0);
    assert!(left.apply_update(&invalid).is_err());
    left.apply_update(&db).unwrap();
    right.apply_update(&da).unwrap();
    assert_eq!(left.state_vector(), right.state_vector());
    for doc in [a, b] {
        let reopened = Document::load(&doc.encode()).unwrap();
        assert_eq!(reopened.layers().len(), 2);
        assert!(!reopened.layers()[0].visible);
        assert_eq!(reopened.layers()[1].id, new_layer);
    }
}

#[test]
fn fixed_placement_record_and_late_marker_match_snapshot_projection() {
    use myelin_core::doc::PaintRun;
    use yrs::{Array, ArrayPrelim, In};
    let raw = Doc::new();
    let layers = raw.get_or_insert_map("layers");
    let buckets = raw.get_or_insert_map("buckets");
    let key = "00000000-0000-0000-0000-000000000001";
    layers.insert(&mut raw.transact_mut(), key, MapPrelim::default());
    let bucket = buckets.insert(
        &mut raw.transact_mut(),
        key,
        MapPrelim::from_iter([
            ("strokes", In::from(ArrayPrelim::default())),
            ("placements", In::from(MapPrelim::default())),
        ]),
    );
    let Out::YArray(array) = bucket.get(&raw.transact(), "strokes").unwrap() else {
        panic!()
    };
    let Out::YMap(placements) = bucket.get(&raw.transact(), "placements").unwrap() else {
        panic!()
    };
    for id in [2, 3] {
        let mut words = vec![0u8; 32];
        words[15] = id;
        array.push_back(&mut raw.transact_mut(), Any::Buffer(words.into()));
    }
    let target = "00000000-0000-0000-0000-000000000002";
    placements.insert(
        &mut raw.transact_mut(),
        target,
        Any::Buffer(vec![7; 16].into()),
    );
    let snapshot = || {
        let mut bytes = b"MYELIN\x01\x01".to_vec();
        bytes.extend(
            raw.transact()
                .encode_state_as_update_v1(&Default::default()),
        );
        bytes
    };
    let mut canvas = Document::load(&snapshot()).unwrap();
    let epoch = canvas.layers()[0].epoch();
    assert_eq!(canvas.layers()[0].paint_order(), [PaintRun::Strokes(0..2)]);
    let mut marker = vec![1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];
    marker.extend([7; 16]);
    array.push_back(&mut raw.transact_mut(), Any::Buffer(marker.into()));
    canvas.apply_snapshot(&snapshot()).unwrap();
    assert_eq!(canvas.layers()[0].epoch(), epoch);
    for doc in [&canvas, &Document::load(&snapshot()).unwrap()] {
        assert_eq!(
            doc.layers()[0].paint_order(),
            [PaintRun::Strokes(1..2), PaintRun::Strokes(0..1)]
        );
    }
    bucket.insert(&mut raw.transact_mut(), "placements", MapPrelim::default());
    canvas.apply_snapshot(&snapshot()).unwrap();
    assert_eq!(canvas.layers()[0].paint_order(), [PaintRun::Strokes(0..2)]);
}

#[test]
fn framed_mixed_snapshot_and_wrong_root_shapes_are_rejected() {
    use yrs::{Array, Text};

    for kind in ["foreign", "layers", "layerOrder"] {
        let mut canvas = Document::new();
        canvas.add_layer();
        let before = canvas.encode();
        let base = replica(&before);
        let state = base.transact().state_vector();
        match kind {
            "foreign" => {
                base.get_or_insert_map("elements").insert(
                    &mut base.transact_mut(),
                    "legacy",
                    true,
                );
            }
            "layers" => {
                base.get_or_insert_text("layers").insert(
                    &mut base.transact_mut(),
                    0,
                    "incompatible",
                );
            }
            "layerOrder" => {
                base.get_or_insert_array("layerOrder")
                    .push_back(&mut base.transact_mut(), "array with the wrong item kind");
            }
            _ => unreachable!(),
        }
        let payload = base
            .transact()
            .encode_state_as_update_v1(&Default::default());
        let mut mixed = Document::FORMAT.to_vec();
        mixed.extend(payload);
        assert!(Document::load(&mixed).is_err(), "{kind}");
        assert!(canvas.apply_snapshot(&mixed).is_err(), "{kind}");
        let delta = base.transact().encode_state_as_update_v1(&state);
        assert!(
            canvas
                .session(Document::FORMAT)
                .unwrap()
                .apply_update(&delta)
                .is_err(),
            "{kind}"
        );
        assert_eq!(canvas.encode(), before);
    }
}

#[test]
fn concurrent_first_canvas_style_edits_share_metadata_and_preserve_explicit_clear() {
    use myelin_core::doc::{CanvasColorMode, CanvasPattern, CanvasStyleEdit, CanvasTile};

    let mut left = Document::new();
    left.add_layer();
    let mut right = Document::load(&left.encode()).unwrap();
    let left_epoch = left.layers()[0].epoch();
    let right_epoch = right.layers()[0].epoch();
    assert!(left.edit_canvas_style(CanvasStyleEdit::Pattern(Some(CanvasPattern::Dots))));
    assert!(
        right.edit_canvas_style(CanvasStyleEdit::BackgroundMode(Some(
            CanvasColorMode::Custom
        )))
    );
    assert!(right.edit_canvas_style(CanvasStyleEdit::Tile(Some(None))));
    let before = left.encode();
    left.apply_snapshot(&right.encode()).unwrap();
    right.apply_snapshot(&before).unwrap();
    for doc in [&left, &right, &Document::load(&left.encode()).unwrap()] {
        let style = doc.canvas_style();
        assert_eq!(style.pattern, Some(CanvasPattern::Dots));
        assert_eq!(style.background_mode, Some(CanvasColorMode::Custom));
        assert_eq!(style.tile, Some(None));
        assert_eq!(style.background, None);
        assert_eq!(doc.layers().len(), 1);
    }
    assert_eq!(left.layers()[0].epoch(), left_epoch);
    assert_eq!(right.layers()[0].epoch(), right_epoch);
    let blob = left.blobs.insert(b"tile".to_vec().into());
    let tile = CanvasTile {
        blob: blob.clone(),
        world_size: [16., 32.],
    };
    assert!(left.edit_canvas_style(CanvasStyleEdit::Tile(Some(Some(tile.clone())))));
    let wire = left.encode();
    let restored = Document::load(&wire).unwrap();
    assert_eq!(restored.encode(), wire);
    assert_eq!(restored.canvas_style().tile, Some(Some(tile)));
    let invalid = CanvasTile {
        blob,
        world_size: [16., 512.],
    };
    let before = left.encode();
    // The storable edit beside it is held back too.
    assert!(!left.edit_canvas_styles([
        CanvasStyleEdit::Pattern(Some(CanvasPattern::Image)),
        CanvasStyleEdit::Tile(Some(Some(invalid))),
    ]));
    assert_eq!(left.encode(), before);
    assert!(left.edit_canvas_style(CanvasStyleEdit::Tile(None)));
    assert_eq!(left.canvas_style().tile, None);
}
