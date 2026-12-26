mod common;

use common::*;
use migrate::{Report, What};
use myelin_core::{
    block::{Block, BlockKind, Id, LineSpacing, Page},
    doc::{Document, ElementHandle},
    node::{Kind, Marks, Node, Pos},
    table::Table,
};
use yrs::{
    Any, Array, Assoc, IndexScope, IndexedSequence, StickyIndex, Text, TransactionMut, Update,
    WriteTxn, Xml, XmlElementPrelim, XmlElementRef, XmlFragment, XmlFragmentRef, XmlTextPrelim,
    XmlTextRef, types::Attrs, updates::decoder::Decode, updates::encoder::Encode,
};

const PAGE: u32 = 1;

fn page_fields<'a>(format: u8) -> Vec<(&'a str, Any)> {
    vec![("contentFormat", Any::from(f64::from(format)))]
}

fn anchor(position: Option<Vec<u8>>, block: Option<Vec<u8>>) -> Any {
    let bytes =
        |b: Vec<u8>| Any::Array(b.into_iter().map(|b| Any::from(f64::from(b))).collect());
    let mut map = std::collections::HashMap::from([
        ("frameId".to_string(), Any::from(uuid(PAGE))),
        ("x".into(), Any::from(0.)),
        ("y".into(), Any::from(0.)),
        ("spaceBefore".into(), Any::from(0.)),
    ]);
    map.extend(position.map(|p| ("position".into(), bytes(p))));
    map.extend(block.map(|p| ("blockPosition".into(), bytes(p))));
    Any::Map(map.into())
}

fn hung(n: u32, anchor: Any) -> yrs::MapPrelim {
    element(
        1,
        n,
        [("pageAnchor", anchor), ("makesSpace", Any::from(false))],
    )
}

/// Builds a page, then anchors one text box at each position `build` returns.
fn page(
    format: u8,
    build: impl FnOnce(&mut TransactionMut, &XmlFragmentRef) -> Vec<Vec<u8>>,
) -> (Document, Report) {
    let bytes = legacy(vec![element(3, PAGE, page_fields(format))], |_, txn| {
        let fragment = txn.get_or_insert_xml_fragment(format!("pf-{}", uuid(PAGE)));
        let positions = build(txn, &fragment);
        let elements = txn.get_or_insert_array("elements");
        for (i, position) in positions.into_iter().enumerate() {
            elements.push_back(txn, hung(100 + i as u32, anchor(Some(position), None)));
        }
    });
    convert_with(&bytes, &Files::default())
}

fn add(
    txn: &mut TransactionMut,
    into: &impl XmlFragment,
    name: &str,
    attrs: &[(&str, Any)],
) -> XmlElementRef {
    let element = into.push_back(txn, XmlElementPrelim::empty(name));
    for (k, v) in attrs {
        element.insert_attribute(txn, *k, v.clone());
    }
    element
}

fn text(txn: &mut TransactionMut, into: &impl XmlFragment, s: &str) -> XmlTextRef {
    into.push_back(txn, XmlTextPrelim::new(s))
}

fn para(txn: &mut TransactionMut, into: &impl XmlFragment, s: &str) -> XmlTextRef {
    let p = add(txn, into, "paragraph", &[]);
    text(txn, &p, s)
}

/// The position before UTF-16 unit `at`.
fn before(txn: &mut TransactionMut, t: &XmlTextRef, at: u32) -> Vec<u8> {
    let index = t.sticky_index(txn, at, Assoc::After).unwrap();
    index.encode_v1()
}

fn of(doc: &Document) -> &Page {
    match &block(doc, PAGE).kind {
        BlockKind::Page(page) => page,
        other => panic!("{other:?}"),
    }
}

fn nodes(doc: &Document) -> &[Node] {
    &of(doc).nodes
}

fn notes(report: &Report, what: What) -> usize {
    report.notes.iter().filter(|n| n.what == what).count()
}

type Spot = (usize, Option<(usize, usize)>, Option<usize>);

fn spot(doc: &Document, n: u32) -> Spot {
    let slot = (doc.page_slots(id(PAGE)).into_iter())
        .find(|s| s.id == id(n))
        .expect("anchored");
    let spot = slot.spot;
    (slot.node, spot.and_then(|s| s.cell), spot.map(|s| s.at))
}

/// Every position of a page made by the Tauri schema and y-prosemirror, with where the Tauri
/// app shows it, worked out from the ProseMirror document by `js/gen.ts`.
#[test]
fn every_position_of_a_tauri_page_resolves() {
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/anchors.json")).unwrap();
    let numbers = |v: &serde_json::Value| -> Vec<u8> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_u64().unwrap() as u8)
            .collect()
    };
    for state in ["intact", "edited"] {
        let cases = golden[state]["cases"].as_array().unwrap();
        let update = numbers(&golden[state]["update"]);
        let bytes = legacy(vec![element(3, PAGE, page_fields(3))], |_, txn| {
            txn.apply_update(Update::decode_v1(&update).unwrap())
                .unwrap();
            let elements = txn.get_or_insert_array("elements");
            for (i, case) in cases.iter().enumerate() {
                let at = anchor(
                    Some(numbers(&case["position"])),
                    Some(numbers(&case["block"])),
                );
                elements.push_back(txn, hung(100 + i as u32, at));
            }
        });
        let (doc, report) = convert_with(&bytes, &Files::default());
        let slots: std::collections::HashMap<Id, _> = (doc.page_slots(id(PAGE)).into_iter())
            .map(|s| (s.id, s))
            .collect();
        let wrong: Vec<_> = (cases.iter().enumerate())
            .filter_map(|(i, case)| {
                let slot = slots[&id(100 + i as u32)];
                let got = (
                    slot.node,
                    slot.spot
                        .and_then(|s| s.cell)
                        .map(|c| vec![c.0 as u64, c.1 as u64]),
                    slot.spot.map(|s| s.at as u64),
                );
                let cell = case["cell"]
                    .as_array()
                    .map(|c| c.iter().map(|v| v.as_u64().unwrap()).collect());
                let want = (
                    case["node"].as_u64().unwrap() as usize,
                    cell,
                    case["at"].as_u64(),
                );
                (got != want).then_some((i, got, want))
            })
            .collect();
        assert!(wrong.is_empty(), "{state}: {wrong:?}");
        assert_eq!(notes(&report, What::Repaired("anchor position")), 0);
    }
}

#[test]
fn the_tauri_page_keeps_its_content() {
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/anchors.json")).unwrap();
    let update: Vec<u8> = (golden["intact"]["update"].as_array().unwrap().iter())
        .map(|n| n.as_u64().unwrap() as u8)
        .collect();
    let bytes = legacy(vec![element(3, PAGE, page_fields(3))], |_, txn| {
        txn.apply_update(Update::decode_v1(&update).unwrap())
            .unwrap();
    });
    let (doc, report) = convert_with(&bytes, &Files::default());
    let nodes = nodes(&doc);
    let kinds: Vec<_> = nodes.iter().map(|n| n.kind.clone()).collect();
    assert_eq!(kinds.len(), 17);
    assert_eq!(kinds[2], Kind::Heading(2));
    assert_eq!(kinds[3], Kind::Bullet { level: 1 });
    assert_eq!(kinds[4], Kind::Ordered { level: 0, start: 3 });
    assert_eq!(kinds[5], Kind::Ordered { level: 0, start: 1 });
    assert!(matches!(&kinds[8], Kind::Code { lang, .. } if lang == "rust"));
    assert_eq!(nodes[8].id, id(0xcc));
    assert_eq!(nodes[8].text, "l1\nl2😀z");
    assert_eq!(
        (&kinds[9], &kinds[10], &kinds[11], &kinds[13]),
        (&Kind::Mermaid, &Kind::Math, &Kind::Rule, &Kind::Break)
    );
    let Kind::Figure { src, caption, .. } = &kinds[12] else {
        panic!()
    };
    assert!(src.starts_with("blob:") && caption.text == "cap😀");

    let first = &nodes[0];
    assert_eq!(first.text, "aé中😀é boldit\u{1}x😀y\u{1}\u{1}\u{1}tail");
    assert_eq!(first.text.matches('\u{1}').count(), 4);
    assert_eq!(first.objects.len(), 1);
    assert_eq!(first.inline.len(), 3);
    assert!(first.marks.iter().any(|m| m.1.bold));
    assert!(nodes[3].marks.iter().any(|m| m.1.code));
    assert!(
        nodes[5]
            .marks
            .iter()
            .any(|m| m.1.link() == Some("https://e.org"))
    );

    let Kind::Table(t) = &kinds[14] else { panic!() };
    assert_eq!((t.row_count(), t.columns.len()), (3, 3));
    assert_eq!(t.head, [0]);
    assert_eq!(t.cell(1, 0), Some("wide😀\u{1}\n二 second"));
    assert_eq!(t.span(1, 0), [2, 1]);
    assert_eq!(t.span(1, 2), [1, 2]);
    assert_eq!(t.cell(2, 1), Some("k\nv"));
    assert_eq!(notes(&report, What::ListNumbers), 0);
    assert_eq!(notes(&report, What::Repaired("table shape")), 0);
}

#[test]
fn an_anchor_with_no_surviving_position_starts_the_page() {
    let (doc, report) = page(3, |txn, f| {
        para(txn, f, "one");
        let gone = para(txn, f, "two");
        let position = before(txn, &gone, 1);
        f.remove_range(txn, 1, 1);
        // The other frame's text, and bytes that are no position at all.
        vec![position, vec![9, 9, 9], Vec::new()]
    });
    for n in [100, 101, 102] {
        assert_eq!(spot(&doc, n), (0, None, None));
    }
    assert_eq!(notes(&report, What::Repaired("anchor position")), 3);
}

#[test]
fn a_gap_inside_a_paragraph_is_reported() {
    let bytes = legacy(vec![element(3, PAGE, page_fields(3))], |_, txn| {
        let f = txn.get_or_insert_xml_fragment(format!("pf-{}", uuid(PAGE)));
        let t = para(txn, &f, "abc");
        let elements = txn.get_or_insert_array("elements");
        for (n, at) in [(100, 0), (101, 2)] {
            let at = anchor(Some(before(txn, &t, at)), None);
            elements.push_back(txn, element(1, n, [("pageAnchor", at)]));
        }
    });
    let (doc, report) = convert_with(&bytes, &Files::default());
    assert_eq!(spot(&doc, 101), (0, None, Some(2)));
    assert_eq!(notes(&report, What::NotShown("gap inside a paragraph")), 1);
}

#[test]
fn an_empty_page_has_one_paragraph_and_every_position_is_its_start() {
    let (doc, _) = page(3, |_, f| {
        let start = StickyIndex::new(
            IndexScope::Root(format!("pf-{}", uuid(PAGE)).into()),
            Assoc::Before,
        );
        let _ = f;
        vec![start.encode_v1()]
    });
    assert_eq!(nodes(&doc).len(), 1);
    assert_eq!(spot(&doc, 100), (0, None, None));
}

#[test]
fn format_2_source_text_is_normalized_and_positions_follow() {
    let (doc, _) = page(2, |txn, f| {
        let math = para(txn, f, "😀 $x$ end");
        let link = para(txn, f, "see [[Note]] tail");
        let image = para(txn, f, "![a](/p.png)");
        let code = add(txn, f, "codeBlock", &[]);
        let code = text(txn, &code, "```js\nx=1\n```");
        para(txn, f, "after");
        vec![
            before(txn, &math, 7),  // "e" of "end"
            before(txn, &math, 4),  // inside the formula
            before(txn, &link, 8),  // inside the link
            before(txn, &link, 13), // "t" of "tail"
            before(txn, &image, 5), // inside the image
            before(txn, &code, 7),  // "=" of "x=1"
        ]
    });
    let nodes = nodes(&doc);
    assert_eq!(nodes[0].text, "😀 \u{1} end");
    assert_eq!(nodes[1].text, "see \u{1} tail");
    assert!(matches!(nodes[2].kind, Kind::Figure { .. }));
    assert_eq!(nodes[3].text, "x=1");
    assert_eq!(spot(&doc, 100), (0, None, Some("😀 \u{1} ".len())));
    assert_eq!(spot(&doc, 101), (0, None, Some("😀 ".len())));
    // Either side of the link that replaced the source text.
    assert!([(1, None, Some(4)), (1, None, Some(5))].contains(&spot(&doc, 102)));
    assert_eq!(spot(&doc, 103), (1, None, Some("see \u{1} ".len())));
    assert_eq!(spot(&doc, 104), (2, None, None));
    assert_eq!(spot(&doc, 105), (3, None, Some(1)));
}

#[test]
fn what_the_editor_would_delete_is_deleted_and_reported() {
    let (doc, report) = page(3, |txn, f| {
        para(txn, f, "kept");
        let p = add(txn, f, "paragraph", &[]);
        let t = text(txn, &p, "marked");
        let unknown = Attrs::from([("highlight".into(), Any::Map(Default::default()))]);
        t.format(txn, 0, 6, unknown);
        add(txn, f, "callout", &[]);
        add(txn, f, "figure", &[]);
        let code = add(txn, f, "codeBlock", &[]);
        add(txn, &code, "hardBreak", &[]);
        let outer = add(txn, f, "paragraph", &[]);
        add(txn, &outer, "paragraph", &[]);
        Vec::new()
    });
    let texts: Vec<_> = nodes(&doc).iter().map(|n| n.text.as_str()).collect();
    // The paragraph stays when only its text goes.
    assert_eq!(texts, ["kept", ""]);
    let what = What::EditorDeletes;
    assert_eq!(notes(&report, what), 5);
}

#[test]
fn deep_nesting_does_not_overflow() {
    let (doc, report) = page(3, |txn, f| {
        let mut inner = add(txn, f, "paragraph", &[]);
        for _ in 0..2_000 {
            inner = add(txn, &inner, "paragraph", &[]);
        }
        para(txn, f, "kept");
        Vec::new()
    });
    assert!(nodes(&doc).iter().any(|n| n.text == "kept"));
    assert_eq!(notes(&report, What::Lost("content nested too deeply")), 1);
}

#[test]
fn a_repeated_code_block_id_is_replaced() {
    let (doc, _) = page(3, |txn, f| {
        for s in ["a", "b"] {
            let code = add(txn, f, "codeBlock", &[("blockId", Any::from(uuid(7)))]);
            text(txn, &code, s);
        }
        Vec::new()
    });
    let nodes = nodes(&doc);
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[0].id, id(7));
    assert_ne!(nodes[1].id, id(7));
}

#[test]
fn odd_values_are_read_as_tauri_shows_them() {
    let (doc, report) = page(3, |txn, f| {
        for (name, attrs) in [
            ("heading", vec![("level", Any::from("9"))]),
            ("bulletListItem", vec![("indent", Any::from(7.))]),
            ("orderedListItem", vec![("order", Any::from(5.))]),
            ("orderedListItem", vec![("order", Any::from(1.))]),
            ("paragraph", vec![("lineSpacing", Any::from("huge"))]),
            ("paragraph", vec![("lineSpacing", Any::from("double"))]),
        ] {
            let e = add(txn, f, name, &attrs);
            text(txn, &e, "a\nb");
        }
        Vec::new()
    });
    let nodes = nodes(&doc);
    assert_eq!(nodes[0].kind, Kind::Heading(6));
    assert_eq!(nodes[1].kind, Kind::Bullet { level: 0 });
    assert_eq!(nodes[2].kind, Kind::Ordered { level: 0, start: 5 });
    assert_eq!(nodes[0].text, "a\u{1}b");
    assert!(nodes[4].style.is_empty());
    assert_eq!(
        nodes[5].style.len(),
        1,
        "{:?}",
        LineSpacing::Double.as_str()
    );
    // The second item showed 1 and will show 6.
    assert_eq!(notes(&report, What::ListNumbers), 1);
}

#[test]
fn marks_are_converted() {
    let (doc, report) = page(3, |txn, f| {
        let t = para(txn, f, "abcd");
        let map = |k: &str, v: Any| Any::Map(std::sync::Arc::new([(k.to_string(), v)].into()));
        let on = Any::Map(Default::default());
        let code = Attrs::from([("code".into(), on.clone()), ("bold".into(), on)]);
        t.format(txn, 0, 1, code);
        let size = Attrs::from([("fontSize".into(), map("size", Any::from(10.6)))]);
        t.format(txn, 1, 1, size);
        let ink = Attrs::from([("textColor".into(), map("color", Any::from("#191C1E")))]);
        t.format(txn, 2, 1, ink);
        let link = Attrs::from([("link".into(), map("href", Any::from("")))]);
        t.format(txn, 3, 1, link);
        Vec::new()
    });
    let marks: Vec<Marks> = nodes(&doc)[0].marks.iter().map(|m| m.1.clone()).collect();
    assert!(marks[0].code && marks[0].bold);
    assert_eq!(marks[1].extra().size, Some(11));
    assert_eq!(marks[2], Marks::default());
    assert_eq!(notes(&report, What::FontSize), 1);
    assert_eq!(notes(&report, What::Repaired("link")), 1);
}

/// Rows of cells given as (text, attributes).
type Cells<'a> = &'a [(&'a str, &'a [(&'a str, Any)])];

fn table(rows: &[Cells]) -> (Table, Report) {
    let (doc, report) = page(3, |txn, f| {
        let table = add(txn, f, "table", &[]);
        for cells in rows {
            let row = add(txn, &table, "table_row", &[]);
            for (s, attrs) in *cells {
                let cell = add(txn, &row, "table_cell", attrs);
                para(txn, &cell, s);
            }
        }
        Vec::new()
    });
    match &nodes(&doc)[0].kind {
        Kind::Table(t) => (t.as_ref().clone(), report),
        other => panic!("{other:?}"),
    }
}

/// Each row as `text` or `text*columns,rows`; covered and padded cells are `_`.
fn shown(t: &Table) -> Vec<String> {
    (0..t.row_count())
        .map(|r| {
            let cells = (0..t.columns.len()).map(|c| {
                let s = t.cell(r, c).unwrap();
                let s = if s.is_empty() { "_" } else { s };
                match t.span(r, c) {
                    [1, 1] => s.to_string(),
                    [w, h] => format!("{s}*{w},{h}"),
                }
            });
            cells.collect::<Vec<_>>().join(" ")
        })
        .collect()
}

// Expected shapes are what `fixTables` of prosemirror-tables 1.8.5 gave for the same input.
#[test]
fn tables_are_repaired_like_the_editor_repairs_them() {
    let (t, _) = table(&[
        &[("a", &[]), ("b", &[]), ("c", &[])],
        &[("d", &[])],
        &[("e", &[]), ("f", &[])],
    ]);
    assert_eq!(shown(&t), ["a b c", "d _ _", "_ e f"]);

    let (t, _) = table(&[&[("h", &[])], &[("d", &[]), ("e", &[])]]);
    assert_eq!(shown(&t), ["_ h", "d e"]);

    let tall = [("rowspan", Any::from(9.))];
    let (t, report) = table(&[&[("a", &tall), ("b", &[])], &[("c", &[])]]);
    assert_eq!(shown(&t), ["a*1,2 b", "_ c"]);
    assert_eq!(notes(&report, What::Repaired("table shape")), 1);
}

#[test]
fn hostile_spans_are_bounded() {
    let spans = [("colspan", Any::from(0.)), ("rowspan", Any::from(-1.))];
    let (t, report) = table(&[&[("a", &spans), ("b", &[])]]);
    assert_eq!(shown(&t), ["a b"]);
    assert_eq!(notes(&report, What::Repaired("table span")), 1);

    let huge = [("colspan", Any::from(1e12)), ("rowspan", Any::from(1e12))];
    let (doc, _) = page(3, |txn, f| {
        let table = add(txn, f, "table", &[]);
        for _ in 0..400 {
            let row = add(txn, &table, "table_row", &[]);
            let cell = add(txn, &row, "table_cell", &huge);
            para(txn, &cell, "x");
        }
        para(txn, f, "after");
        Vec::new()
    });
    assert_eq!(nodes(&doc).len(), 1);
}

#[test]
fn settings_out_of_range_are_replaced() {
    let fields = [
        ("displayName", Any::from("  ")),
        ("pageWidth", Any::from("wide")),
        ("pageHeight", Any::from(-1.)),
        ("pageMargin", Any::from(500.)),
        ("lineSpacing", Any::from("relaxed")),
    ];
    let (doc, report) = convert(vec![element(3, PAGE, fields)]);
    let block: &Block = block(&doc, PAGE);
    assert_eq!(block.rect, [0., 0., 680., 880.]);
    let page = of(&doc);
    assert_eq!((page.name.as_str(), page.margin), ("Page Frame", 192.));
    assert_eq!(page.line_spacing, LineSpacing::Relaxed);
    assert_eq!(notes(&report, What::Repaired("pageMargin")), 1);
}

#[test]
fn many_anchors_on_one_long_page_convert_quickly() {
    let started = std::time::Instant::now();
    let (doc, _) = page(3, |txn, f| {
        let long = "word ".repeat(20_000);
        let t = para(txn, f, &long);
        let mut texts = vec![t];
        for _ in 0..2_000 {
            texts.push(para(txn, f, "line"));
        }
        (0..10_000)
            .map(|i| before(txn, &texts[i % 2], (i % 4) as u32))
            .collect()
    });
    assert_eq!(doc.page_slots(id(PAGE)).len(), 10_000);
    assert!(started.elapsed().as_secs() < 30);
}

#[test]
fn colliding_spans_and_disagreeing_widths_match_the_editor() {
    let tall = [("rowspan", Any::from(2.))];
    let wide = [("colspan", Any::from(2.))];
    let (t, _) = table(&[&[("a", &[]), ("b", &tall)], &[("c", &wide)]]);
    assert_eq!(shown(&t), ["a b*1,2 _ _", "_ _ _ c"]);

    let px = |w: f64| [("colwidth", Any::Array([Any::from(w)].into()))];
    let (first, second) = (px(100.), px(200.));
    let (t, _) = table(&[&[("a", &first), ("b", &[])], &[("c", &second), ("d", &[])]]);
    assert_eq!(t.widths, [(0, 0, 200), (1, 0, 200)]);
}

/// The words after the place where element `n` hangs.
fn after(doc: &Document, n: u32) -> String {
    let (node, cell, at) = spot(doc, n);
    assert_eq!(cell, None);
    nodes(doc)[node].text[at.unwrap_or(0)..].to_owned()
}

fn exchange(a: &mut Document, b: &mut Document) {
    let format = Document::FORMAT;
    for (from, to) in [(0, 1), (1, 0)] {
        let docs = [&mut *a, &mut *b];
        let seen = docs[to].session(format).unwrap().state_vector();
        let update = docs[from].session(format).unwrap().update_since(&seen);
        docs[to]
            .session(format)
            .unwrap()
            .apply_update(&update)
            .unwrap();
    }
}

#[test]
fn converted_anchors_follow_their_words_through_edits() {
    let bytes = legacy(vec![element(3, PAGE, page_fields(3))], |_, txn| {
        let fragment = txn.get_or_insert_xml_fragment(format!("pf-{}", uuid(PAGE)));
        para(txn, &fragment, "first");
        let t = para(txn, &fragment, "é😀 before target after");
        para(txn, &fragment, "last");
        let position = before(txn, &t, "é😀 before ".encode_utf16().count() as u32);
        let elements = txn.get_or_insert_array("elements");
        elements.push_back(txn, hung(100, anchor(Some(position.clone()), None)));
        let points = [0., 0., 0.5, 30., 10., 0.5];
        let fields = [
            ("pageAnchor", anchor(Some(position), None)),
            ("makesSpace", Any::from(false)),
            ("points", Any::Array(points.map(Any::from).to_vec().into())),
            ("size", Any::from(4.)),
        ];
        elements.push_back(txn, element(0, 101, fields));
    });
    let legacy = migrate::Legacy::open(Some(&bytes), &[] as &[&[u8]]).unwrap();
    let done = migrate::convert(&legacy, &Files::default()).unwrap();
    let mut a = Document::load(&done.bytes).unwrap();
    let mut b = Document::load(&done.bytes).unwrap();
    a.enable_canvas_history();
    let page = id(PAGE);
    let hangs = |doc: &Document, node: usize, words: &str| {
        for n in [100, 101] {
            assert_eq!(spot(doc, n).0, node, "{n}");
            assert_eq!(after(doc, n), words, "{n}");
        }
    };
    let at = |node, at| Pos { node, at };
    hangs(&a, 1, "target after");

    // One device types and moves the paragraph while the other deletes words and the first one.
    a.insert(page, at(1, 0), "typed ", &Marks::default())
        .unwrap();
    a.move_node(page, 1, 2).unwrap();
    let text = nodes(&b)[1].text.clone();
    b.delete(page, at(1, 0), at(1, text.find("before").unwrap()))
        .unwrap();
    b.remove_node(page, 0).unwrap();
    exchange(&mut a, &mut b);
    for doc in [&a, &b] {
        assert_eq!(nodes(doc).len(), 2);
        hangs(doc, 1, "target after");
    }

    // Version 1 leaves a place at the end of the first half of a split, and undo returns it.
    a.canvas_undo_boundary();
    let (node, _, place) = spot(&a, 100);
    let place = place.unwrap();
    a.split(page, at(node, place)).unwrap();
    hangs(&a, 1, "");
    assert!(a.canvas_undo(false));
    hangs(&a, 1, "target after");

    // Without its paragraph an element stays on the page, and undo brings both back.
    a.canvas_undo_boundary();
    a.remove_node(page, 1).unwrap();
    assert!(a.page_slots(page).iter().any(|s| s.id == id(100)));
    assert!(a.canvas_undo(false));
    exchange(&mut a, &mut b);
    for doc in [&a, &b, &Document::load(&b.encode()).unwrap()] {
        hangs(doc, 1, "target after");
    }

    // Undoing the page's deletion restores what hung on it, for both devices.
    a.canvas_undo_boundary();
    a.remove_block(page);
    exchange(&mut a, &mut b);
    assert!(b.find_block(page).is_none());
    assert!(a.canvas_undo(false));
    exchange(&mut a, &mut b);
    for doc in [&a, &b] {
        hangs(doc, 1, "target after");
    }

    let handle = ElementHandle::Block(id(100));
    assert!(a.anchored(&handle).is_some());
    a.unanchor(&handle).unwrap();
    exchange(&mut a, &mut b);
    assert!(b.anchored(&handle).is_none());
    assert!(b.page_slots(page).iter().all(|s| s.id != id(100)));
}

#[test]
fn an_element_on_a_formula_in_a_cell_hangs_from_its_line() {
    let (doc, report) = page(3, |txn, fragment| {
        let table = add(txn, fragment, "table", &[]);
        let mut place = Vec::new();
        for n in 0..3 {
            let row = add(txn, &table, "table_row", &[]);
            let cell = add(txn, &row, "table_cell", &[]);
            para(txn, &cell, "above");
            let formula = add(txn, &cell, "mathBlock", &[]);
            let source = text(txn, &formula, "a^2");
            if n == 2 {
                place.push(before(txn, &source, 1));
            }
        }
        place
    });
    assert_eq!(spot(&doc, 100), (0, Some((2, 0)), Some("above\na".len())));
    assert!(report.notes.is_empty(), "{:?}", report.notes);
}

#[test]
fn unusual_text_colours_keep_the_text_and_are_reported() {
    let (doc, report) = page(3, |txn, fragment| {
        let t = para(txn, fragment, "abcd");
        let colours = [
            "rgba(255, 0, 0, 0.87)",
            "inherit",
            "oklch(0.7 0.1 200)",
            "#00ff00",
        ];
        for (at, colour) in (0..).zip(colours) {
            let value =
                std::collections::HashMap::from([("color".to_string(), Any::from(colour))]);
            let mark = Attrs::from([("textColor".into(), Any::Map(value.into()))]);
            t.format(txn, at, 1, mark);
        }
        Vec::new()
    });
    let node = &nodes(&doc)[0];
    assert_eq!(&*node.text, "abcd");
    let colours: Vec<_> = node.marks.iter().map(|m| m.1.extra().color).collect();
    assert!(
        matches!(colours[..], [Some(_), None, Some(_)]),
        "{colours:?}"
    );
    for what in [
        What::Undecided("text color alpha"),
        What::Repaired("color"),
        What::Undecided("color syntax"),
    ] {
        assert_eq!(notes(&report, what), 1);
    }
}

#[test]
fn a_place_before_an_old_note_link_stays_before_it() {
    let (doc, _) = page(2, |txn, fragment| {
        let top = para(txn, fragment, "[[Note]] tail");
        let table = add(txn, fragment, "table", &[]);
        let row = add(txn, &table, "table_row", &[]);
        let cell = add(txn, &row, "table_cell", &[]);
        let inner = para(txn, &cell, "[[Note]] tail");
        vec![before(txn, &top, 0), before(txn, &inner, 0)]
    });
    assert_eq!(spot(&doc, 100), (0, None, Some(0)));
    assert_eq!(spot(&doc, 101), (1, Some((0, 0)), Some(0)));
}

#[test]
fn approved_changes_in_a_cell_are_counted() {
    let (_, report) = page(3, |txn, f| {
        let table = add(txn, f, "table", &[]);
        let row = add(txn, &table, "table_row", &[]);
        let cell = add(txn, &row, "table_cell", &[]);
        para(txn, &cell, "a");
        let double = add(
            txn,
            &cell,
            "paragraph",
            &[("lineSpacing", Any::from("double"))],
        );
        text(txn, &double, "b");
        let diagram = [
            ("language", Any::from("mermaid")),
            ("blockId", Any::from(uuid(9))),
        ];
        add(txn, &cell, "codeBlock", &diagram);
        add(txn, f, "figure", &[("src", Any::from("https://a.b/c.png"))]);
        Vec::new()
    });
    assert_eq!(notes(&report, What::CellSpacing), 1);
    assert_eq!(notes(&report, What::CellCodeLink), 1);
    assert_eq!(notes(&report, What::NotShown("web figure")), 1);
}

#[test]
fn a_library_picture_is_named_from_the_top_of_the_library() {
    let figures = |doc: &Document| -> Vec<String> {
        let src = |n: &Node| match &n.kind {
            Kind::Figure { src, .. } => Some(src.to_string()),
            _ => None,
        };
        nodes(doc).iter().filter_map(src).collect()
    };
    let (doc, report) = page(3, |txn, f| {
        for src in ["/My Pics/x.png", "//a.b/x.png", "x.png", "./x.png"] {
            add(txn, f, "figure", &[("src", Any::from(src))]);
        }
        Vec::new()
    });
    let want = ["My Pics/x.png", "//a.b/x.png", "x.png", "./x.png"];
    assert_eq!(figures(&doc), want);
    assert_eq!(notes(&report, What::NotShown("library figure")), 1);

    let bytes = legacy(vec![element(3, PAGE, page_fields(2))], |_, txn| {
        let fragment = txn.get_or_insert_xml_fragment(format!("pf-{}", uuid(PAGE)));
        para(txn, &fragment, "![a](/My Pics/x.png)");
    });
    let old = migrate::Legacy::open(Some(&bytes), &[] as &[&[u8]]).unwrap();
    let converted = migrate::convert(&old, &Files::default()).unwrap();
    let verdict = migrate::verify(&old, &converted, &Files::default());
    assert!(verdict.findings.is_empty(), "{:?}", verdict.findings);
    let doc = Document::load(&converted.bytes).unwrap();
    assert_eq!(figures(&doc), ["My Pics/x.png"]);
}
