mod common;
use myelin_core::{
    block::{AudioSource, BlockKind, Id, Page, Preset, Segment},
    doc::{CanvasStyleEdit, Document, ElementHandle},
    node::{Kind, MarkEdit, NodeData, Pos},
    shape::Shape,
    stroke::pack_stroke,
};
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, Map, MapPrelim, MapRef, Out, ReadTxn, StateVector,
    Text, TextRef, Transact, Update,
    branch::{Branch, BranchPtr},
    updates::decoder::Decode,
};

fn replica(bytes: &[u8]) -> Doc {
    let doc = Doc::new();
    doc.transact_mut()
        .apply_update(Update::decode_v1(&bytes[8..]).unwrap())
        .unwrap();
    doc
}

fn full(doc: &Doc) -> Vec<u8> {
    doc.transact()
        .encode_state_as_update_v1(&StateVector::default())
}

fn framed(doc: &Doc) -> Vec<u8> {
    [Document::FORMAT.as_slice(), &full(doc)].concat()
}

/// The update carrying only what `edit` writes.
fn delta(doc: &Doc, edit: impl FnOnce(&Doc)) -> Vec<u8> {
    let before = doc.transact().state_vector();
    edit(doc);
    doc.transact().encode_state_as_update_v1(&before)
}

fn apply(canvas: &mut Document, update: &[u8]) -> bool {
    canvas
        .session(Document::FORMAT)
        .unwrap()
        .apply_update(update)
        .is_ok()
}

#[test]
fn mistyped_roots_are_rejected_whole_and_later_valid_updates_still_apply() {
    type Edit = fn(&Doc);
    let cases: [(&str, Edit); 6] = [
        ("buckets as array", |d| {
            d.get_or_insert_array("buckets")
                .push_back(&mut d.transact_mut(), 1);
        }),
        ("destinations as array", |d| {
            d.get_or_insert_array("destinations")
                .push_back(&mut d.transact_mut(), vec![0u8; 48]);
        }),
        ("destination string", |d| {
            d.get_or_insert_map("destinations")
                .insert(&mut d.transact_mut(), "a", "route");
        }),
        ("destination shared map", |d| {
            d.get_or_insert_map("destinations").insert(
                &mut d.transact_mut(),
                "a",
                MapPrelim::default(),
            );
        }),
        ("layerOrder shared map", |d| {
            d.get_or_insert_array("layerOrder")
                .push_back(&mut d.transact_mut(), MapPrelim::default());
        }),
        ("valid layer beside a foreign root", |d| {
            let mut txn = d.transact_mut();
            let layers = txn.get_map("layers").unwrap();
            layers.insert(
                &mut txn,
                "12345678-9abc-4def-8123-000000000009",
                MapPrelim::default(),
            );
            drop(txn);
            d.get_or_insert_map("content")
                .insert(&mut d.transact_mut(), "a", 1);
        }),
    ];
    for (name, edit) in cases {
        let mut canvas = Document::new();
        canvas.add_layer();
        let before = canvas.encode();
        let peer = replica(&before);
        let update = delta(&peer, edit);
        assert!(Document::load(&framed(&peer)).is_err(), "{name}");
        assert!(canvas.apply_snapshot(&framed(&peer)).is_err(), "{name}");
        assert!(!apply(&mut canvas, &update), "{name}");
        assert_eq!(canvas.encode(), before, "{name}");

        let mut honest = Document::load(&before).unwrap();
        honest.add_layer();
        canvas.apply_snapshot(&honest.encode()).unwrap();
        assert_eq!(canvas.layers().len(), 2, "{name}");
    }
}

#[test]
fn pending_child_of_a_foreign_root_never_admits_its_parent() {
    let mut canvas = Document::new();
    canvas.add_layer();
    let peer = replica(&canvas.encode());
    let foreign = peer.get_or_insert_map("elements");
    let parent = delta(&peer, |d| {
        foreign.insert(&mut d.transact_mut(), "a", MapPrelim::default());
    });
    let child = delta(&peer, |d| {
        let Some(Out::YMap(map)) = foreign.get(&d.transact(), "a") else {
            panic!()
        };
        map.insert(&mut d.transact_mut(), "x", 1);
    });
    assert!(apply(&mut canvas, &child));
    let held = canvas.encode();
    let mut reopened = Document::load(&held).unwrap();
    assert_eq!(reopened.encode(), held);
    assert!(!apply(&mut reopened, &parent));
    assert_eq!(reopened.encode(), held);

    let mut honest = Document::load(&held).unwrap();
    let added = honest.add_layer();
    reopened.apply_snapshot(&honest.encode()).unwrap();
    assert!(reopened.layers().iter().any(|l| l.id == added));
}

// D75: a peer's bad pending item must not make the honest dependency it waits on unappliable.
#[test]
fn mistyped_pending_item_does_not_block_the_valid_update_it_waits_for() {
    let mut canvas = Document::new();
    canvas.add_layer();
    let base = canvas.encode();
    let honest = replica(&base);
    let order = honest.get_or_insert_array("layerOrder");
    let valid = delta(&honest, |d| {
        order.push_back(&mut d.transact_mut(), vec![0u8; 33]);
    });
    let hostile = replica(&framed(&honest));
    let order = hostile.get_or_insert_array("layerOrder");
    let bad = delta(&hostile, |d| {
        order.push_back(&mut d.transact_mut(), "not a marker");
    });
    // A legitimate edit that is also waiting, and is discarded with the bad item.
    let mut author = Document::load(&base).unwrap();
    let first = author.add_layer();
    let middle = author.session(Document::FORMAT).unwrap().state_vector();
    let second = author.add_layer();
    let held = author
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&middle);

    assert!(apply(&mut canvas, &bad));
    assert!(apply(&mut canvas, &held));
    let before = canvas.encode();
    // Invalid by itself: rejected, and the held state stays.
    let foreign = delta(&replica(&base), |d| {
        d.get_or_insert_map("content")
            .insert(&mut d.transact_mut(), "a", 1);
    });
    assert!(!apply(&mut canvas, &foreign));
    assert_eq!(canvas.encode(), before);

    assert!(apply(&mut canvas, &valid));
    assert!(Document::load(&canvas.encode()).is_ok());
    assert!(canvas.layers().iter().all(|l| l.id != second));

    // The ordinary exchange asks again for what was never integrated.
    let state = canvas.session(Document::FORMAT).unwrap().state_vector();
    let again = author
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&state);
    assert!(apply(&mut canvas, &again));
    for id in [first, second] {
        assert!(canvas.layers().iter().any(|l| l.id == id));
    }
    assert!(Document::load(&canvas.encode()).is_ok());
}

fn mutations(bytes: &[u8]) -> impl Iterator<Item = Vec<u8>> + '_ {
    (8..bytes.len()).flat_map(move |i| {
        [0x01, 0x80, 0xff]
            .into_iter()
            .map(move |mask| {
                let mut out = bytes.to_vec();
                out[i] ^= mask;
                out
            })
            .chain([bytes[..i].to_vec()])
    })
}

#[test]
fn damaged_snapshots_and_updates_never_panic() {
    let rich = rich();
    let bytes = rich.encode();
    for damaged in mutations(&bytes) {
        if let Ok(doc) = Document::load(&damaged) {
            doc.encode();
        }
        let mut target = Document::new();
        let _ = apply(&mut target, &damaged[8..]);
    }
}

fn rich() -> Document {
    let mut d = Document::new();
    let layer = d.add_layer();
    let blob = d.blobs.insert(b"media".to_vec().into());
    let page = d
        .add_block(
            layer,
            [0., 0., 794., 1123.],
            BlockKind::Page(Page::preset(Preset::A4)),
        )
        .unwrap();
    d.insert_node(page, 0, NodeData::plain(Kind::Para, "a𝄞é"))
        .unwrap();
    d.set_marks(
        page,
        Pos { node: 0, at: 1 },
        Pos { node: 0, at: 5 },
        &MarkEdit::Bold(true),
    )
    .unwrap();
    d.insert_table(page, 1, 1, 2).unwrap();
    for kind in [
        BlockKind::Text {
            text: "text".into(),
            size: 12.,
            color: 1,
        },
        BlockKind::Latex {
            src: "x".into(),
            color: 1,
        },
        BlockKind::Flag {
            type_id: "t".into(),
            label: "l".into(),
        },
        BlockKind::Pdf {
            blob: blob.clone(),
            pages: vec![[1., 1.]],
        },
        BlockKind::Audio {
            blob: None,
            transcript: Vec::new(),
        },
        BlockKind::Shape {
            shape: Shape::Line([[0., 0.], [1., 1.]]),
            color: 0,
            size: 2.,
            dashed: false,
            filled: false,
        },
    ] {
        d.add_block(layer, [1., 2., 30., 40.], kind).unwrap();
    }
    let audio = d
        .blocks(layer)
        .iter()
        .find(|b| matches!(b.kind, BlockKind::Audio { .. }))
        .unwrap()
        .id;
    let digest = myelin_core::block::sha256_hex(b"media");
    assert!(d.set_audio_source(
        audio,
        AudioSource {
            blob,
            codec: "encoded".into(),
            mime_type: "audio/mpeg".into(),
            file_name: "a.mp3".into(),
            duration: 1.,
        }
    ));
    assert!(d.publish_audio_transcript(
        audio,
        &digest,
        &[Segment {
            start: 0.,
            end: 1.,
            text: "hi".into()
        }]
    ));
    d
}

/// Every shared map in the document, depth first.
fn maps(doc: &Doc) -> Vec<MapRef> {
    fn walk(txn: &impl ReadTxn, value: Out, out: &mut Vec<MapRef>) {
        match value {
            Out::YMap(map) => {
                for (_, value) in map.iter(txn) {
                    walk(txn, value, out);
                }
                out.push(map);
            }
            Out::YArray(array) => {
                for value in array.iter(txn) {
                    walk(txn, value, out);
                }
            }
            _ => {}
        }
    }
    let buckets = doc.get_or_insert_map("buckets");
    let mut out = Vec::new();
    walk(&doc.transact(), Out::YMap(buckets), &mut out);
    out
}

fn marked(doc: &Doc) -> Vec<String> {
    let maps = maps(doc);
    let txn = doc.transact();
    let mut out: Vec<String> = maps
        .iter()
        .filter_map(|map| match map.get(&txn, "future") {
            Some(Out::Any(Any::String(tag))) => Some(tag.to_string()),
            _ => None,
        })
        .collect();
    out.sort();
    out
}

#[test]
fn unknown_nested_fields_survive_edits_moves_and_reload() {
    let canvas = rich();
    let peer = replica(&canvas.encode());
    let mut tags = Vec::new();
    for (index, map) in maps(&peer).into_iter().enumerate() {
        // Only records with named fields; the id-keyed collections would treat this as an entry.
        let record = ["kind", "text", "start", "placement"]
            .iter()
            .any(|key| map.contains_key(&peer.transact(), key));
        if record {
            let tag = format!("保留{index}");
            map.insert(&mut peer.transact_mut(), "future", tag.as_str());
            tags.push(tag);
        }
    }
    tags.sort();
    // Blocks, two nodes, the two table rows and the caption.
    assert_eq!(tags.len(), 12);

    let mut canvas = Document::load(&framed(&peer)).unwrap();
    let layer = canvas.layers()[0].id;
    let blocks: Vec<_> = canvas.blocks(layer).to_vec();
    assert_eq!(blocks.len(), 7);
    let page = blocks
        .iter()
        .find(|b| matches!(b.kind, BlockKind::Page(_)))
        .unwrap()
        .id;
    for block in &blocks {
        assert!(canvas.edit_block_transform(block.id, Some([1., 1.]), None, None));
    }
    canvas
        .edit_table_cell(page, 1, 1, &table_column(&canvas, page, 1, 0), 0..0, "cell")
        .unwrap();
    canvas.move_node(page, 1, 0).unwrap();
    canvas.move_node(page, 1, 0).unwrap();
    canvas
        .set_marks(
            page,
            Pos { node: 0, at: 0 },
            Pos { node: 0, at: 1 },
            &MarkEdit::Italic(true),
        )
        .unwrap();
    let reopened = Document::load(&canvas.encode()).unwrap();
    assert_eq!(marked(&replica(&reopened.encode())), tags);
}

fn table_column(
    doc: &Document,
    page: myelin_core::block::BlockId,
    node: usize,
    at: usize,
) -> String {
    match &doc.nodes(page)[node].kind {
        Kind::Table(table) => table.columns[at].clone(),
        kind => panic!("{kind:?}"),
    }
}

#[test]
fn superseded_anchor_and_ink_keys_are_ignored_and_kept() {
    let mut canvas = Document::new();
    let layer = canvas.add_layer();
    let rect = [0., 0., 794., 1123.];
    let page = BlockKind::Page(Page::preset(Preset::A4));
    let page = canvas.add_block(layer, rect, page).unwrap();
    let latex = BlockKind::Latex {
        src: "x".into(),
        color: 1,
    };
    let latex = canvas.add_block(layer, [1., 2., 30., 40.], latex).unwrap();

    // The old readers accepted these values: an end-of-page boundary and two packed points.
    let place = [
        ("pos", Any::Buffer(vec![0; 17].into())),
        ("space_before", 4.into()),
        ("makes_space", true.into()),
    ];
    let mut anchor = place.to_vec();
    anchor.extend([
        ("frame", Any::from(page.to_string())),
        ("fallbackX", 5.into()),
        ("fallbackY", 6.into()),
    ]);
    let peer = replica(&canvas.encode());
    let block = |doc: &Doc, kind: &str| {
        let kind = Some(Out::Any(Any::from(kind)));
        let found = maps(doc)
            .into_iter()
            .find(|map| map.get(&doc.transact(), "kind") == kind);
        found.unwrap()
    };
    let (page_map, latex_map) = (block(&peer, "page"), block(&peer, "latex"));
    {
        let mut txn = peer.transact_mut();
        for (key, value) in &anchor {
            latex_map.insert(&mut txn, *key, value.clone());
        }
        let ink = page_map.insert(&mut txn, "ink", MapPrelim::default());
        let id = latex.to_string();
        let record = ink.insert(&mut txn, id, MapPrelim::default());
        record.insert(&mut txn, "points", Any::Buffer(vec![0; 16].into()));
        for (key, value) in place {
            record.insert(&mut txn, key, value);
        }
    }

    let mut loaded = Document::load(&framed(&peer)).unwrap();
    let block_of = loaded.find_block(latex).unwrap().1;
    assert!(block_of.anchor.is_none());
    assert_eq!(block_of.rect, [1., 2., 30., 40.]);
    let BlockKind::Page(found) = &loaded.find_block(page).unwrap().1.kind else {
        panic!("page");
    };
    assert!(found.ink.is_empty());

    let block_handle = ElementHandle::Block(latex);
    assert!(loaded.set_rect(&block_handle, [7., 8., 30., 40.]).is_some());
    let saved = replica(&loaded.encode());
    let (page_map, latex_map) = (block(&saved, "page"), block(&saved, "latex"));
    let txn = saved.transact();
    for (key, value) in anchor {
        assert_eq!(latex_map.get(&txn, key), Some(Out::Any(value)), "{key}");
    }
    let Some(Out::YMap(ink)) = page_map.get(&txn, "ink") else {
        panic!("ink map");
    };
    assert_eq!(ink.len(&txn), 1);
}

#[test]
fn superseded_media_keys_and_forms_are_ignored_and_kept() {
    let mut canvas = Document::new();
    let layer = canvas.add_layer();
    let blob = canvas.blobs.insert(b"media".to_vec().into());
    let page = BlockKind::Page(Page::preset(Preset::A4));
    let page = canvas
        .add_block(layer, [0., 0., 794., 1123.], page)
        .unwrap();
    let line = pack_stroke(&[[10., 10., 2.], [20., 10., 2.]], 1);
    canvas
        .add_anchored_stroke(page, &line, 0, [0., 0.], false, 0.)
        .unwrap();
    let empty = BlockKind::Audio {
        blob: None,
        transcript: Vec::new(),
    };
    let audio = canvas
        .add_block(layer, [0., 0., 10., 10.], empty.clone())
        .unwrap();
    let pdf = BlockKind::Pdf {
        blob: blob.clone(),
        pages: vec![[10., 10.]],
    };
    let [old_pdf, text_pdf] = [0, 1].map(|_| {
        canvas
            .add_block(layer, [0., 0., 10., 10.], pdf.clone())
            .unwrap()
    });
    assert!(canvas.edit_canvas_style(CanvasStyleEdit::Pattern(None)));
    assert!(canvas.edit_canvas_style(CanvasStyleEdit::Background(Some("#000000".into()))));
    let ink = |d: &Document| match &d.find_block(page).unwrap().1.kind {
        BlockKind::Page(p) => p.ink[0].points.clone(),
        _ => panic!("page"),
    };
    let points = ink(&canvas);

    let mut bytes = b"MYELIN-MEDIA\x01".to_vec();
    bytes.extend([7; 32]);
    let buffer = Any::Buffer(bytes.into());
    let map = |fields: Vec<(&str, Any)>| {
        Any::from(
            fields
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect::<std::collections::HashMap<_, _>>(),
        )
    };
    let segment = map(vec![
        ("start", 0.into()),
        ("end", 1.into()),
        ("text", "old".into()),
    ]);
    let pages: Vec<u8> = [10f32, 10.]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let tile = map(vec![
        ("blob", buffer.clone()),
        ("width", 8.into()),
        ("height", 8.into()),
    ]);
    let string_source = Any::from(vec![Any::from(&*blob), Any::Buffer(vec![].into())]);
    let old: [(Id, Vec<(&str, Any)>); 3] = [
        (
            audio,
            vec![
                ("blob", buffer.clone()),
                ("transcript", Any::from(vec![segment])),
            ],
        ),
        (
            old_pdf,
            vec![("pages", Any::Buffer(pages.into())), ("blob", buffer)],
        ),
        (text_pdf, vec![("pdfSource", string_source)]),
    ];
    let peer = replica(&canvas.encode());
    let find = |doc: &Doc, key: &str| {
        let found = maps(doc)
            .into_iter()
            .find(|map| map.get(&doc.transact(), key).is_some());
        found.unwrap()
    };
    let block = |doc: &Doc, id: Id| {
        let blocks = find(doc, "blocks");
        let txn = doc.transact();
        let Some(Out::YMap(blocks)) = blocks.get(&txn, "blocks") else {
            panic!("blocks");
        };
        match blocks.get(&txn, &id.to_string()) {
            Some(Out::YMap(map)) => map,
            _ => panic!("block"),
        }
    };
    let style = |doc: &Doc| {
        let layers = doc.get_or_insert_map("layers");
        let txn = doc.transact();
        let Some(Out::YMap(meta)) = layers.get(&txn, "_metadata") else {
            panic!("metadata");
        };
        match meta.get(&txn, "style") {
            Some(Out::YMap(style)) => style,
            _ => panic!("style"),
        }
    };
    for (id, fields) in &old {
        let row = block(&peer, *id);
        let mut txn = peer.transact_mut();
        if *id == old_pdf {
            row.remove(&mut txn, "pdfSource");
        }
        for (key, value) in fields {
            row.insert(&mut txn, *key, value.clone());
        }
    }
    let (home, meta) = (find(&peer, "points"), style(&peer));
    home.insert(&mut peer.transact_mut(), "color", 5);
    meta.insert(&mut peer.transact_mut(), "tile", tile.clone());

    let loaded = Document::load(&framed(&peer)).unwrap();
    assert_eq!(loaded.find_block(audio).unwrap().1.kind, empty);
    assert!(loaded.find_block(old_pdf).is_none());
    assert!(loaded.find_block(text_pdf).is_none());
    assert_eq!(loaded.canvas_style().tile, None);
    assert_eq!(ink(&loaded), points);

    let saved = replica(&loaded.encode());
    for (id, fields) in old {
        let row = block(&saved, id);
        for (key, value) in fields {
            assert_eq!(
                row.get(&saved.transact(), key),
                Some(Out::Any(value)),
                "{key}"
            );
        }
    }
    let (home, meta) = (find(&saved, "points"), style(&saved));
    let txn = saved.transact();
    assert_eq!(home.get(&txn, "color"), Some(Out::Any(5.into())));
    assert_eq!(meta.get(&txn, "tile"), Some(Out::Any(tile)));
}

#[test]
fn malformed_block_values_stay_in_the_bytes_without_hiding_valid_neighbours() {
    let mut canvas = Document::new();
    let layer = canvas.add_layer();
    let good = canvas
        .add_block(
            layer,
            [0., 0., 10., 10.],
            BlockKind::Latex {
                src: "good".into(),
                color: 1,
            },
        )
        .unwrap();
    let peer = replica(&canvas.encode());
    let base = [("x", 0.), ("y", 0.), ("w", 10.), ("h", 10.)];
    let buffer = |bytes: &[u8]| Any::Buffer(bytes.into());
    let text = |value: &str| Any::from(value);
    let cases: Vec<(&str, Vec<(&str, Any)>)> = vec![
        ("text", vec![("text", Any::from(1.)), ("size", 12.into())]),
        ("text", vec![("text", text("a")), ("size", f64::NAN.into())]),
        ("image", vec![("blob", buffer(&[1; 7]))]),
        ("flag", vec![("x", f64::INFINITY.into())]),
        ("latex", vec![("src", buffer(b"x"))]),
        (
            "page",
            vec![("nodes", text("none")), ("page_h", 880.into())],
        ),
        ("pdf", vec![("pdfSource", buffer(&[0; 23]))]),
        (
            "pdf",
            vec![("pdfSource", Any::from(vec![text("a"), buffer(&[0; 23])]))],
        ),
        ("pdf", vec![("blob", text("a")), ("pages", buffer(&[0; 7]))]),
        ("audio", vec![("w", (-1.).into())]),
        (
            "code_output",
            vec![("page", text("NOT-A-UUID")), ("code", text("x"))],
        ),
        (
            "shape",
            vec![("shape", text("line")), ("pts", buffer(&[0; 15]))],
        ),
        (
            "shape",
            vec![
                ("shape", text("line")),
                ("pts", buffer(&[f32::NAN; 4].map(f32::to_le_bytes).concat())),
                ("size", 1.into()),
            ],
        ),
    ];
    let buckets = peer.get_or_insert_map("buckets");
    let Some(Out::YMap(bucket)) = buckets.get(&peer.transact(), &layer.to_string()) else {
        panic!()
    };
    let Some(Out::YMap(blocks)) = bucket.get(&peer.transact(), "blocks") else {
        panic!()
    };
    let mut raw = Vec::new();
    {
        let mut txn = peer.transact_mut();
        for (index, (kind, fields)) in cases.into_iter().enumerate() {
            let id = format!("12345678-9abc-4def-8123-{index:012}");
            let mut record: std::collections::HashMap<&str, Any> =
                base.map(|(k, v)| (k, Any::from(v))).into_iter().collect();
            record.insert("kind", Any::from(kind));
            record.extend(fields);
            blocks.insert(&mut txn, id.clone(), MapPrelim::from_iter(record));
            raw.push(id);
        }
        // Keys no reader can address.
        for key in ["x", "00000000-0000-0000-0000-000000000000"] {
            blocks.insert(&mut txn, key, MapPrelim::default());
            raw.push(key.into());
        }
        blocks.insert(&mut txn, "12345678-9abc-4def-8123-999999999999", 5);
        bucket.insert(&mut txn, "strokeColors", ArrayPrelim::default());
    }
    let values = |doc: &Doc| {
        let buckets = doc.get_or_insert_map("buckets");
        let txn = doc.transact();
        let Some(Out::YMap(bucket)) = buckets.get(&txn, &layer.to_string()) else {
            panic!()
        };
        let Some(Out::YMap(blocks)) = bucket.get(&txn, "blocks") else {
            panic!()
        };
        raw.iter()
            .map(|key| {
                let Some(Out::YMap(map)) = blocks.get(&txn, key) else {
                    panic!("lost {key}");
                };
                use yrs::types::ToJson;
                // NaN never equals itself; compare the printed form.
                let Any::Map(fields) = map.to_json(&txn) else {
                    panic!()
                };
                let mut fields: Vec<_> =
                    fields.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
                fields.sort();
                fields
            })
            .collect::<Vec<_>>()
    };
    let before = values(&peer);
    canvas.apply_snapshot(&framed(&peer)).unwrap();
    for mut doc in [Document::load(&framed(&peer)).unwrap(), canvas] {
        let ids: Vec<_> = doc.blocks(layer).iter().map(|b| b.id).collect();
        assert_eq!(ids, [good]);
        assert!(doc.edit_block_transform(good, Some([2., 0.]), None, None));
        assert_eq!(values(&replica(&doc.encode())), before);
    }
}

#[test]
fn malformed_node_and_record_values_do_not_hide_valid_siblings() {
    let canvas = rich();
    let layer = canvas.layers()[0].id;
    let page = canvas.blocks(layer)[0].id;
    let audio = canvas
        .blocks(layer)
        .iter()
        .find(|b| matches!(b.kind, BlockKind::Audio { .. }))
        .unwrap()
        .id;
    let peer = replica(&canvas.encode());
    let all = maps(&peer);
    let find = |key: &str, value: &str| {
        all.iter()
            .find(|map| {
                matches!(map.get(&peer.transact(), key), Some(Out::Any(Any::String(s))) if &*s == value)
            })
            .unwrap()
            .clone()
    };
    let page_map = find("kind", "page");
    let Some(Out::YMap(nodes)) = page_map.get(&peer.transact(), "nodes") else {
        panic!()
    };
    let Some(Out::YArray(order)) = page_map.get(&peer.transact(), "nodeOrder") else {
        panic!()
    };
    let audio_map = find("kind", "audio");
    let Some(Out::YMap(captions)) = audio_map.get(&peer.transact(), "audioCaptions") else {
        panic!()
    };
    {
        let mut txn = peer.transact_mut();
        let bad = "12345678-9abc-4def-8123-000000000001";
        nodes.insert(&mut txn, "not an id", MapPrelim::default());
        nodes.insert(
            &mut txn,
            "12345678-9abc-4def-8123-000000000002",
            "not a node",
        );
        let (marker, token) = common::marker(bad, 7);
        nodes.insert(
            &mut txn,
            bad,
            MapPrelim::from_iter([
                ("kind", Any::from("p")),
                ("text", Any::from("plain string, not shared")),
                ("placement", token),
            ]),
        );
        order.insert(&mut txn, 0, marker);
        // Stale, dangling and foreign entries in the order array.
        order.insert(&mut txn, 0, common::marker(bad, 9).0);
        order.insert(&mut txn, 0, "not a marker");
        let digest = myelin_core::block::sha256_hex(b"media");
        captions.insert(&mut txn, format!("{digest}/nope"), MapPrelim::default());
        captions.insert(&mut txn, digest.clone(), 3);
    }
    let count = nodes.len(&peer.transact());
    let mut doc = Document::load(&framed(&peer)).unwrap();
    assert_eq!(doc.nodes(page).len(), 2);
    assert_eq!(doc.audio_transcript(audio).len(), 1);
    // Edits and inserts must address the visible nodes, not the skipped slots.
    doc.insert(page, Pos { node: 0, at: 0 }, "z", &Default::default())
        .unwrap();
    doc.move_node(page, 0, 1).unwrap();
    doc.remove_node(page, 0).unwrap();
    let reopened = Document::load(&doc.encode()).unwrap();
    assert_eq!(reopened.nodes(page).len(), 1);
    assert_eq!(reopened.nodes(page)[0].text, "za𝄞é");
    let check = replica(&reopened.encode());
    let page_map = maps(&check)
        .into_iter()
        .find(|map| map.contains_key(&check.transact(), "nodes"))
        .unwrap();
    let Some(Out::YMap(nodes)) = page_map.get(&check.transact(), "nodes") else {
        panic!()
    };
    assert_eq!(nodes.len(&check.transact()), count - 1);
}

#[test]
fn text_content_inside_a_shared_array_cannot_hang_the_reader() {
    let canvas = rich();
    let layer = canvas.layers()[0].id;
    let page = canvas.blocks(layer)[0].id;
    let peer = replica(&canvas.encode());
    let nodes = maps(&peer)
        .into_iter()
        .find_map(|map| match map.get(&peer.transact(), "nodeOrder") {
            Some(Out::YArray(nodes)) => Some(nodes),
            _ => None,
        })
        .unwrap();
    // A peer can address any shared type as text, whatever it was declared as.
    let as_text = TextRef::from(BranchPtr::from(<ArrayRef as AsRef<Branch>>::as_ref(&nodes)));
    let update = delta(&peer, |d| {
        as_text.insert(&mut d.transact_mut(), 0, "𝄞 words");
    });
    let mut canvas = Document::load(&canvas.encode()).unwrap();
    assert!(apply(&mut canvas, &update));
    for doc in [&canvas, &Document::load(&canvas.encode()).unwrap()] {
        assert!(doc.blocks(layer).iter().any(|b| b.id == page));
    }
}

#[test]
fn extreme_coordinates_and_signed_transforms_survive_concurrent_edits_and_reload() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let id = a
        .add_block(
            layer,
            [-3.0e38, 3.0e38, 0., 1.0e-40],
            BlockKind::Latex {
                src: "x".into(),
                color: 1,
            },
        )
        .unwrap();
    let mut b = Document::load(&a.encode()).unwrap();
    assert!(a.edit_block_transform(id, None, Some([-2., 0.]), None));
    assert!(b.edit_block_transform(id, Some([1.0e38, -1.0e38]), None, Some(-7.5)));
    b.set_rect(&ElementHandle::Block(id), [-3.0e38, 2.0e38, 0., 1.0e-40])
        .unwrap();
    let (ua, ub) = (a.encode(), b.encode());
    a.apply_snapshot(&ub).unwrap();
    b.apply_snapshot(&ua).unwrap();
    for doc in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        let block = doc.find_block(id).unwrap().1;
        assert_eq!(block.rect, [-3.0e38, 2.0e38, 0., 1.0e-40]);
        assert_eq!(block.transform.scale(), [-2., 0.]);
        assert_eq!(block.transform.translation(), [1.0e38, -1.0e38]);
        assert_eq!(block.transform.radians(), -7.5);
        assert!(
            block
                .visual_bounds()
                .is_none_or(|bounds| bounds.iter().all(|v| v.is_finite()))
        );
    }
    let before = a.encode();
    assert!(!a.edit_block_transform(id, Some([f32::NAN, 0.]), None, None));
    assert!(!a.edit_block_transform(id, None, None, Some(f32::INFINITY)));
    assert_eq!(a.encode(), before);
}

#[test]
fn a_huge_frame_height_does_not_size_an_unbounded_sheet_list() {
    let page = Page::preset(Preset::A4);
    assert!(page.sheets([0., 0., 794., 3.0e38]).len() <= 10_000);
    assert!(
        page.overlap([0., 0., 794., 3.0e38], [-10., -10., 1., 1.])
            .is_none()
    );
}

#[test]
fn an_authored_block_is_never_dropped_on_reload() {
    for rect in [[f32::NAN, 0., 1., 1.], [0., 0., -1., 1.]] {
        let mut doc = Document::new();
        let layer = doc.add_layer();
        let kind = BlockKind::Latex {
            src: "x".into(),
            color: 1,
        };
        if let Some(id) = doc.add_block(layer, rect, kind) {
            assert!(
                Document::load(&doc.encode())
                    .unwrap()
                    .find_block(id)
                    .is_some()
            );
        }
    }
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let kind = BlockKind::Latex {
        src: "x".into(),
        color: 1,
    };
    let id = doc.add_block(layer, [0., 0., 5., 5.], kind).unwrap();
    doc.set_rect(&ElementHandle::Block(id), [0., 0., -1., 1.]);
    let reopened = Document::load(&doc.encode()).unwrap();
    assert_eq!(reopened.find_block(id).unwrap().1.rect, [0., 0., 5., 5.]);
}
