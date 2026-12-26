mod common;

use common::{KEYS, new_page};
use myelin_core::{
    block::{BlockKind, Id, OutputEdit, OutputPlacement, OutputSource, Sizing},
    code::{
        Lang, RunItem, RunOutput, RunResult, Stream, Table, canonicalize, concat, natural_cmp,
        parse_display, rich_mime, trim_for_storage,
    },
    doc::Document,
    node::{Kind, NodeData},
};
use serde_json::{Value, json};
use yrs::{Any, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact};

fn map(v: Value) -> serde_json::Map<String, Value> {
    let Value::Object(m) = v else { panic!() };
    m
}

fn display(data: Value, metadata: Value) -> RunItem {
    RunItem::Display {
        data: map(data),
        metadata: map(metadata),
    }
}

#[test]
fn concat_joins_only_same_language_blocks_up_to_the_target() {
    let (mut d, id) = new_page(&[]);
    let nodes = [
        ("py", "a = 1"),
        ("", "plain"),
        ("bash", "echo hi"),
        ("python", "print(a)"),
        ("PY", "later()"),
    ];
    for (i, (lang, text)) in nodes.iter().enumerate() {
        let kind = if *lang == "" {
            Kind::Para
        } else {
            Kind::Code {
                lang: lang.to_string(),
                id: None,
            }
        };
        d.insert_node(id, i, NodeData::plain(kind, text)).unwrap();
    }
    let n = d.nodes(id);
    assert_eq!(concat(n, 3), Some((Lang::Python, "a = 1\nprint(a)".into())));
    assert_eq!(concat(n, 2), Some((Lang::Bash, "echo hi".into())));
    assert_eq!(concat(n, 4).unwrap().1, "a = 1\nprint(a)\nlater()");
    assert_eq!(concat(n, 1), None);
    assert_eq!(concat(n, 9), None);
    assert_eq!(canonicalize(" C++ "), Some(Lang::Cpp));
    assert_eq!(canonicalize("nim"), None);
}

#[test]
fn trim_keeps_only_the_rendered_mime() {
    let item = display(
        json!({"text/plain": "<big>", "text/html": "<b>x</b>", "image/png": "AAAA"}),
        json!({"text/html": {"w": 1}, "image/png": {"width": 9}}),
    );
    assert_eq!(rich_mime(&item), Some("text/html"));
    assert_eq!(
        trim_for_storage(&item),
        display(
            json!({"text/html": "<b>x</b>"}),
            json!({"text/html": {"w": 1}})
        )
    );
    let plain = display(json!({"text/plain": "hi", "other": 1}), json!({"other": 2}));
    assert_eq!(
        trim_for_storage(&plain),
        display(json!({"text/plain": "hi"}), json!({}))
    );
    let nulled = display(json!({"text/html": null}), json!({}));
    assert_eq!(
        trim_for_storage(&nulled),
        display(json!({"text/plain": null}), json!({}))
    );
}

#[test]
fn display_bundles_need_an_object_data() {
    assert_eq!(
        parse_display(r#"{"data":{"text/plain":"a"}}"#),
        Some(display(json!({"text/plain": "a"}), json!({})))
    );
    assert_eq!(
        parse_display(r#"{"data":{},"metadata":null}"#),
        Some(display(json!({}), json!({})))
    );
    for bad in [
        "nope",
        "[]",
        r#"{"metadata":{}}"#,
        r#"{"data":3}"#,
        r#"{"data":{},"metadata":3}"#,
    ] {
        assert_eq!(parse_display(bad), None, "{bad}");
    }
}

#[test]
fn code_output_round_trips_with_saved_output() {
    let mut d = Document::new();
    let l = d.add_layer();
    let (frame, node) = (Id::from_u128(3), Id::from_u128(4));
    let linked = BlockKind::CodeOutput {
        source: OutputSource::Live {
            frame,
            node,
            placement: OutputPlacement::Attached,
        },
        sizing: Sizing::Automatic,
    };
    let id = d
        .add_block(l, [1.0, 2.0, 360.0, 220.0], linked.clone())
        .unwrap();
    assert_eq!(
        Document::load(&d.encode()).unwrap().blocks(l)[0].kind,
        linked
    );

    let saved = RunOutput {
        language: Lang::Python,
        items: vec![
            RunItem::Line {
                stream: Stream::Stderr,
                text: "boom".into(),
            },
            display(json!({"text/plain": "ü"}), json!({})),
        ],
        dropped: 5,
        result: Some(RunResult {
            exit_code: Some(1),
            duration_ms: 12,
            error: None,
            cancelled: true,
        }),
    };
    let unlinked = BlockKind::CodeOutput {
        source: OutputSource::Snapshot(saved),
        sizing: Sizing::Manual,
    };
    d.set_kind(id, unlinked.clone());
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(loaded.blocks(l)[0].kind, unlinked);
}

#[test]
fn moving_a_card_pins_it_and_resizing_stops_auto_fit() {
    let mut d = Document::new();
    let l = d.add_layer();
    let source = OutputSource::Live {
        frame: KEYS[5].parse().unwrap(),
        node: KEYS[6].parse().unwrap(),
        placement: OutputPlacement::Attached,
    };
    let kind = BlockKind::CodeOutput {
        source,
        sizing: Sizing::Automatic,
    };
    let id = d.add_block(l, [0.0, 0.0, 300.0, 200.0], kind).unwrap();
    let e = myelin_core::doc::ElementHandle::Block(id);
    let flags = |d: &Document| match &d.find_block(id).unwrap().1.kind {
        BlockKind::CodeOutput { source, sizing } => (source.placement(), *sizing),
        _ => unreachable!(),
    };
    d.set_rect(&e, [1.0, 2.0, 350.0, 225.0]);
    assert_eq!(flags(&d), (OutputPlacement::Attached, Sizing::Automatic));
    d.set_output_rect(id, [5.0, 0.0, 300.0, 200.0], OutputEdit::Pin);
    assert_eq!(flags(&d), (OutputPlacement::Pinned, Sizing::Automatic));
    d.set_output_rect(id, [5.0, 0.0, 320.0, 200.0], OutputEdit::Resize);
    assert_eq!(
        flags(&Document::load(&d.encode()).unwrap()),
        (OutputPlacement::Pinned, Sizing::Manual)
    );
}

#[test]
fn malformed_code_output_fields_are_dropped() {
    let yd = Doc::new();
    let layers = yd.get_or_insert_map("layers");
    let buckets = yd.get_or_insert_map("buckets");
    {
        let mut txn = yd.transact_mut();
        let el = |extra: &[(&str, Any)]| {
            let base = [
                ("kind", "code_output".into()),
                ("x", 0.0.into()),
                ("y", 0.0.into()),
                ("w", 1.0.into()),
                ("h", 1.0.into()),
            ];
            MapPrelim::from_iter(
                base.iter()
                    .chain(extra)
                    .map(|(k, v)| (k.to_string(), In::from(v.clone()))),
            )
        };
        layers.insert(&mut txn, KEYS[9], MapPrelim::default());
        let bucket = buckets.insert(&mut txn, KEYS[9], MapPrelim::default());
        let blocks = bucket.insert(&mut txn, "blocks", MapPrelim::default());
        blocks.insert(
            &mut txn,
            KEYS[0],
            el(&[("page", "".into()), ("code", "".into())]),
        );
        blocks.insert(&mut txn, KEYS[1], el(&[("page", KEYS[5].into())]));
        blocks.insert(
            &mut txn,
            KEYS[2],
            el(&[("page", "zz".into()), ("code", KEYS[6].into())]),
        );
        blocks.insert(&mut txn, KEYS[3], el(&[("saved", "{not json".into())]));
        blocks.insert(
            &mut txn,
            KEYS[4],
            el(&[("page", KEYS[5].into()), ("code", KEYS[6].into())]),
        );
        let saved = RunOutput {
            language: Lang::Python,
            items: vec![],
            dropped: 1,
            result: None,
        };
        let json = serde_json::to_string(&saved).unwrap();
        blocks.insert(
            &mut txn,
            KEYS[7],
            el(&[
                ("page", KEYS[5].into()),
                ("code", KEYS[6].into()),
                ("saved", json.as_str().into()),
            ]),
        );
    }
    let bytes = [
        b"MYELIN\x01\x01".as_slice(),
        &yd.transact()
            .encode_state_as_update_v1(&StateVector::default()),
    ]
    .concat();
    let d = Document::load(&bytes).unwrap();
    let ids: Vec<_> = d
        .blocks(KEYS[9].parse().unwrap())
        .iter()
        .map(|e| e.id.to_string())
        .collect();
    assert_eq!(ids, [KEYS[0], KEYS[4], KEYS[7]]);
    let kind = |id: &str| &d.find_block(id.parse().unwrap()).unwrap().1.kind;
    assert!(matches!(
        kind(KEYS[0]),
        BlockKind::CodeOutput {
            source: OutputSource::Empty {
                placement: OutputPlacement::Attached
            },
            sizing: Sizing::Automatic
        }
    ));
    assert!(matches!(
        kind(KEYS[4]),
        BlockKind::CodeOutput {
            source: OutputSource::Live {
                placement: OutputPlacement::Attached,
                ..
            },
            sizing: Sizing::Automatic
        }
    ));
    assert!(
        matches!(kind(KEYS[7]), BlockKind::CodeOutput { source: OutputSource::Snapshot(out), .. } if out.dropped == 1)
    );
}

fn frame_table() -> RunItem {
    display(
        json!({"application/vnd.dataresource+json": {
            "schema": {"fields": [{"name": "index", "type": "integer"}, {"name": "name", "type": "string"}, {"name": "x", "type": "number"}], "primaryKey": ["index"]},
            "data": [{"index": 0, "name": "item10", "x": 2.0}, {"index": 1, "name": "item9", "x": null}, {"index": 2, "name": "Item2", "x": 1.5}, {"index": 3, "name": null, "x": {"a": [1]}}]
        }}),
        json!({"application/vnd.dataresource+json": {"totalRows": 1200}}),
    )
}

#[test]
fn a_dataresource_becomes_text_cells_with_missing_values_as_nan() {
    let t = Table::from_item(&frame_table()).unwrap();
    assert_eq!(
        t.columns
            .iter()
            .map(|c| (c.name.as_str(), c.numeric, c.index))
            .collect::<Vec<_>>(),
        [
            ("index", true, true),
            ("name", false, false),
            ("x", true, false)
        ]
    );
    let text = |r: usize| {
        t.rows[r]
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(text(0), ["0", "item10", "2"]);
    assert_eq!(text(1), ["1", "item9", "NaN"]);
    assert_eq!(text(3), ["3", "NaN", r#"{"a":[1]}"#]);
    assert_eq!((t.total, t.rows.len()), (1200, 4));
    assert_eq!(t.col_chars(1), 6);
    assert!(
        Table::from_item(&display(
            json!({"application/vnd.dataresource+json": {"schema": {}}}),
            json!({})
        ))
        .is_none()
    );
    assert!(Table::from_item(&display(json!({"text/plain": "x"}), json!({}))).is_none());
}

#[test]
fn a_table_never_claims_fewer_total_rows_than_it_has() {
    let mut item = frame_table();
    let RunItem::Display { metadata, .. } = &mut item else {
        panic!()
    };
    metadata.clear();
    assert_eq!(Table::from_item(&item).unwrap().total, 4);
}

#[test]
fn sorting_puts_missing_last_ascending_and_first_descending_and_reads_digits_as_numbers() {
    let t = Table::from_item(&frame_table()).unwrap();
    assert_eq!(t.order(None), [0, 1, 2, 3]);
    assert_eq!(t.order(Some((2, false))), [2, 0, 3, 1]);
    assert_eq!(t.order(Some((1, false))), [2, 1, 0, 3]);
    assert_eq!(t.order(Some((1, true))), [3, 0, 1, 2]);
    assert_eq!(natural_cmp("a2", "a10"), std::cmp::Ordering::Less);
    assert_eq!(natural_cmp("B", "a"), std::cmp::Ordering::Greater);
    assert_eq!(natural_cmp("007", "7"), std::cmp::Ordering::Equal);
}
