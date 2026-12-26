mod common;

use common::*;
use myelin_core::{
    block::{BlockKind, Layout, Page, Preset},
    doc::{Autoformat, Document},
    node::{Kind, MarkEdit, Marks, NodeData, Pos},
};
use yrs::{Any, Doc, In, Map, MapPrelim, ReadTxn, StateVector, TextPrelim, Transact};

fn p(node: usize, at: usize) -> Pos {
    Pos { node, at }
}

#[test]
fn split_join_and_delete_across_nodes_keep_marks() {
    let (mut d, id) = new_page(&["hello world"]);
    d.set_marks(id, p(0, 6), p(0, 11), &MarkEdit::Bold(true))
        .unwrap();
    let caret = d.split(id, p(0, 8)).unwrap();
    assert_eq!(caret, p(1, 0));
    assert_eq!(texts(&d, id), ["hello wo", "rld"]);
    assert_eq!(d.nodes(id)[1].marks, [(3, bold())]);
    assert_eq!(d.nodes(id)[0].marks, [(6, Marks::default()), (2, bold())]);
    assert_eq!(d.join_prev(id, 1), Some(p(0, 8)));
    assert_eq!(d.nodes(id)[0].marks, [(6, Marks::default()), (5, bold())]);

    d.split(id, p(0, 3)).unwrap();
    d.split(id, p(1, 3)).unwrap();
    assert_eq!(texts(&d, id), ["hel", "lo ", "world"]);
    assert_eq!(d.delete(id, p(0, 2), p(2, 2)), Some(p(0, 2)));
    assert_eq!(texts(&d, id), ["herld"]);
    assert_eq!(d.nodes(id)[0].marks, [(2, Marks::default()), (3, bold())]);
}

#[test]
fn split_of_a_heading_makes_a_paragraph_and_the_kind_wins_on_delete() {
    let (mut d, id) = new_page(&["title", "body"]);
    d.set_node_kind(id, 0, Kind::Heading(2)).unwrap();
    d.split(id, p(0, 2)).unwrap();
    assert_eq!(
        d.nodes(id)
            .iter()
            .map(|n| n.kind.clone())
            .collect::<Vec<_>>(),
        [Kind::Heading(2), Kind::Para, Kind::Para]
    );
    d.delete(id, p(0, 1), p(2, 2)).unwrap();
    assert_eq!(
        (texts(&d, id), d.nodes(id)[0].kind.clone()),
        (vec!["tdy".to_string()], Kind::Heading(2))
    );
}

#[test]
fn inserted_marks_do_not_leak_from_neighbours() {
    let (mut d, id) = new_page(&["ab"]);
    d.set_marks(id, p(0, 0), p(0, 2), &MarkEdit::Bold(true))
        .unwrap();
    d.insert(id, p(0, 2), "x", &Marks::default()).unwrap();
    d.insert(id, p(0, 1), "y", &Marks::default()).unwrap();
    d.insert(id, p(0, 0), "z", &italic()).unwrap();
    let n = &d.nodes(id)[0];
    assert_eq!(n.text, "zaybx");
    let runs: Vec<_> = n
        .marks
        .iter()
        .map(|(l, m)| (*l, m.bold, m.italic))
        .collect();
    assert_eq!(
        runs,
        [
            (1, false, true),
            (1, true, false),
            (1, false, false),
            (1, true, false),
            (1, false, false)
        ]
    );
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(loaded.nodes(id)[0].marks, n.marks);
}

#[test]
fn concurrent_overlapping_formats_and_a_split_converge() {
    let (mut a, mut b, id) = pair(&["hello world again"]);
    a.set_marks(id, p(0, 0), p(0, 8), &MarkEdit::Bold(true))
        .unwrap();
    b.set_marks(id, p(0, 5), p(0, 11), &MarkEdit::Italic(true))
        .unwrap();
    sync(&mut a, &mut b);
    assert_eq!(shape(&a, id), shape(&b, id));
    let runs: Vec<_> = a.nodes(id)[0]
        .marks
        .iter()
        .map(|(l, m)| (*l, m.bold, m.italic))
        .collect();
    assert_eq!(
        runs,
        [
            (5, true, false),
            (3, true, true),
            (3, false, true),
            (6, false, false)
        ]
    );

    a.split(id, p(0, 6)).unwrap();
    b.insert(id, p(0, 2), "X", &Marks::default()).unwrap();
    b.insert(id, p(0, 12), "Y", &Marks::default()).unwrap();
    sync(&mut a, &mut b);
    assert_eq!(shape(&a, id), shape(&b, id));
    // Text the split moved is recreated, so an edit made concurrently inside it lands where the moved text was.
    assert_eq!(texts(&a, id), ["heXllo Y", "world again"]);
}

#[test]
fn autoformat_is_one_undo_step_and_the_typed_char_another() {
    let (mut d, id) = new_page(&["#"]);
    d.page_undo_boundary(id);
    d.insert(id, p(0, 1), " ", &Marks::default()).unwrap();
    let r = d.autoformat(id, p(0, 1), ' ').unwrap();
    assert_eq!((r.kind, r.caret), (Some(Kind::Heading(1)), p(0, 0)));
    assert_eq!(
        (d.nodes(id)[0].kind.clone(), d.nodes(id)[0].text.as_str()),
        (Kind::Heading(1), "")
    );
    assert!(d.page_undo(id, false));
    assert_eq!(
        (d.nodes(id)[0].kind.clone(), d.nodes(id)[0].text.as_str()),
        (Kind::Para, "# ")
    );
    assert!(d.page_undo(id, false));
    assert_eq!(d.nodes(id)[0].text, "#");
    assert!(d.page_undo(id, true) && d.page_undo(id, true));
    assert_eq!(d.nodes(id)[0].kind, Kind::Heading(1));

    let (mut d, id) = new_page(&["**bold*"]);
    d.page_undo_boundary(id);
    d.insert(id, p(0, 7), "*", &Marks::default()).unwrap();
    let r = d.autoformat(id, p(0, 7), '*').unwrap();
    assert_eq!((r.kind, r.caret), (None, p(0, 4)));
    assert_eq!(
        (d.nodes(id)[0].text.as_str(), d.nodes(id)[0].marks.clone()),
        ("bold", vec![(4, bold())])
    );
    assert!(d.page_undo(id, false));
    let n = &d.nodes(id)[0];
    assert_eq!(
        (n.text.as_str(), n.marks.clone()),
        ("**bold**", vec![(8, Marks::default())])
    );
    assert!(d.page_undo(id, false));
    assert_eq!(d.nodes(id)[0].text, "**bold*");
}

fn typed(
    text: &str,
    kind: Kind,
    c: char,
) -> (Document, myelin_core::block::BlockId, Option<Autoformat>) {
    let (mut d, id) = new_page(&[&text[..text.len() - c.len_utf8()]]);
    if kind != Kind::Para {
        d.set_node_kind(id, 0, kind).unwrap();
    }
    let at = text.len() - c.len_utf8();
    d.insert(id, p(0, at), &c.to_string(), &Marks::default())
        .unwrap();
    let r = d.autoformat(id, p(0, at), c);
    (d, id, r)
}

#[test]
fn input_rules_trigger_only_where_they_should() {
    for (src, want) in [
        ("## ", Kind::Heading(2)),
        ("> ", Kind::Quote { callout: None }),
        ("- ", Kind::Bullet { level: 0 }),
        ("  * ", Kind::Bullet { level: 1 }),
        (
            "12. ",
            Kind::Ordered {
                level: 0,
                start: 12,
            },
        ),
        ("3) ", Kind::Ordered { level: 0, start: 3 }),
    ] {
        let (d, id, r) = typed(src, Kind::Para, ' ');
        assert_eq!(r.unwrap().kind, Some(want.clone()), "{src}");
        assert_eq!(
            (d.nodes(id)[0].kind.clone(), d.nodes(id)[0].text.as_str()),
            (want, "")
        );
    }
    let (d, id, r) = typed("[x] ", Kind::Bullet { level: 2 }, ' ');
    assert_eq!(
        r.unwrap().kind,
        Some(Kind::Task {
            level: 2,
            checked: true
        })
    );
    assert_eq!(d.nodes(id)[0].text, "");
    for (src, kind) in [
        ("####### ", Kind::Para),
        ("a# ", Kind::Para),
        ("#x ", Kind::Para),
        ("# ", Kind::Heading(1)),
        ("- ", Kind::Quote { callout: None }),
        ("[ ] ", Kind::Para),
    ] {
        let (d, id, r) = typed(src, kind, ' ');
        assert!(r.is_none(), "{src}");
        assert_eq!(d.nodes(id)[0].text, src);
    }
}

#[test]
fn inline_rules_mark_object_and_ignore_non_matches() {
    let marked = |src: &str, c| {
        let (d, id, r) = typed(src, Kind::Para, c);
        (r.is_some(), d.nodes(id)[0].clone())
    };
    let (hit, n) = marked("a *it* ", ' ');
    assert!(!hit && n.text == "a *it* ");
    let (hit, n) = marked("a *it*", '*');
    assert!(hit && n.text == "a it" && n.marks == [(2, Marks::default()), (2, italic())]);
    let (hit, n) = marked("~~gone~~", '~');
    assert!(hit && n.text == "gone" && n.marks[0].1.strike);
    let (hit, n) = marked("use `code`", '`');
    assert!(hit && n.text == "use code" && n.marks[1].1.code);
    let (hit, n) = marked("snake_case_", '_');
    assert!(!hit && n.text == "snake_case_");
    let (hit, n) = marked("_x_", '_');
    assert!(hit && n.text == "x" && n.marks[0].1.italic);
    let (hit, n) = marked("a * b*", '*');
    assert!(!hit && n.text == "a * b*");
    let (hit, n) = marked("cost $x^2$", '$');
    assert!(hit && n.text == "cost \u{1}" && n.objects == [(5, "x^2".to_string())]);
    let (hit, _) = marked("$5 and $", '$');
    assert!(!hit);
    let (hit, n) = marked("**x*", '*');
    assert!(!hit && n.text == "**x*");
    let (d, id, r) = typed("**bold**", Kind::Heading(1), '*');
    assert!(r.is_some() && d.nodes(id)[0].marks == [(4, bold())]);
}

#[test]
fn rev_changes_only_for_touched_nodes_locally_remotely_and_through_undo() {
    let (mut a, mut b, id) = pair(&["one", "two", "three"]);
    let revs = |d: &Document| d.nodes(id).iter().map(|n| n.rev).collect::<Vec<_>>();
    let before = revs(&a);
    assert!(before.windows(2).all(|w| w[0] != w[1]));
    a.insert(id, p(1, 3), "!", &Marks::default()).unwrap();
    let after = revs(&a);
    assert_eq!((after[0], after[2]), (before[0], before[2]));
    assert!(after[1] > before[1]);
    a.insert(id, p(1, 0), "", &Marks::default()).unwrap();
    assert_eq!(revs(&a), after, "an edit that changes nothing keeps revs");

    let rb = revs(&b);
    let blocks = b.blocks_rev();
    b.apply_snapshot(&a.encode()).unwrap();
    let nb = revs(&b);
    assert_eq!((nb[0], nb[2]), (rb[0], rb[2]));
    assert_ne!(nb[1], rb[1]);
    assert!(b.blocks_rev() > blocks);
    let blocks = b.blocks_rev();
    b.apply_snapshot(&a.encode()).unwrap();
    assert_eq!((revs(&b), b.blocks_rev()), (nb, blocks));

    a.page_undo_boundary(id);
    a.remove_node(id, 0).unwrap();
    let (r1, r2) = (a.nodes(id)[0].rev, a.nodes(id)[1].rev);
    assert!(a.page_undo(id, false));
    assert_eq!(texts(&a, id), ["one", "two!", "three"]);
    assert_eq!((a.nodes(id)[1].rev, a.nodes(id)[2].rev), (r1, r2));
}

#[test]
fn undo_reverts_only_local_steps() {
    let (mut a, mut b, id) = pair(&["hello world"]);
    a.page_undo_boundary(id);
    a.insert(id, p(0, 11), "!", &Marks::default()).unwrap();
    a.page_undo_boundary(id);
    a.split(id, p(0, 5)).unwrap();
    b.apply_snapshot(&a.encode()).unwrap();
    b.insert(id, p(0, 5), "?", &Marks::default()).unwrap();
    a.apply_snapshot(&b.encode()).unwrap();
    assert_eq!(texts(&a, id), ["hello?", " world!"]);
    assert!(a.page_undo(id, false));
    assert_eq!(texts(&a, id), ["hello world!?"]);
    assert!(a.page_undo(id, false));
    assert_eq!(texts(&a, id), ["hello world?"]);
    assert!(a.page_undo(id, true) && a.page_undo(id, true));
    b.apply_snapshot(&a.encode()).unwrap();
    assert_eq!(shape(&a, id), shape(&b, id));
    assert_eq!(texts(&b, id).concat(), "hello? world!");
    assert_eq!(texts(&b, id).len(), 2);
}

#[test]
fn undo_restores_a_removed_node_with_its_formatting() {
    let (mut d, id) = new_page(&["keep", "bold me"]);
    d.set_marks(id, p(1, 0), p(1, 4), &MarkEdit::Bold(true))
        .unwrap();
    d.page_undo_boundary(id);
    d.remove_node(id, 1).unwrap();
    assert!(d.page_undo(id, false));
    assert_eq!(d.nodes(id)[1].marks, [(4, bold()), (3, Marks::default())]);
}

#[test]
fn nodes_insert_move_remove_convert_and_round_trip() {
    let (mut d, id) = new_page(&["a", "b", "c"]);
    d.move_node(id, 0, 2).unwrap();
    assert_eq!(texts(&d, id), ["b", "c", "a"]);
    d.move_node(id, 2, 0).unwrap();
    d.move_node(id, 0, 1).unwrap();
    assert_eq!(texts(&d, id), ["b", "a", "c"]);
    d.set_node_style(id, 1, "w", Some(myelin_core::node::Prop::Num(2.0)))
        .unwrap();
    d.move_node(id, 1, 0).unwrap();
    assert_eq!(
        d.nodes(id)[0].style,
        [("w".to_string(), myelin_core::node::Prop::Num(2.0))]
    );
    d.remove_node(id, 2).unwrap();
    assert_eq!(d.insert_node(id, 9, NodeData::new(Kind::Rule)), None);

    let at = d.insert_object(id, p(0, 1), "x^2").unwrap();
    assert_eq!((at, d.nodes(id)[0].text.as_str()), (p(0, 2), "a\u{1}"));
    d.set_object(id, 0, 1, "y").unwrap();
    assert_eq!(d.nodes(id)[0].objects, [(1, "y".to_string())]);
    d.set_node_kind(
        id,
        0,
        Kind::Code {
            lang: "rs".into(),
            id: None,
        },
    )
    .unwrap();
    let n = &d.nodes(id)[0];
    assert_eq!(
        (n.text.as_str(), n.objects.len(), n.marks.len()),
        ("a$y$", 0, 0)
    );
    d.set_node_text(id, 0, "fn main() {}\nlet a$y$;").unwrap();
    d.set_node_kind(
        id,
        0,
        Kind::Figure {
            src: "s".into(),
            alt: "a".into(),
            width: None,
            aspect: None,
            caption: "c".into(),
        },
    )
    .unwrap();
    d.set_figure(id, 0, "s2", "a2", "c2").unwrap();
    d.set_node_kind(id, 0, Kind::Para).unwrap();
    // The words kept behind the figure are back, newlines read as spaces.
    assert_eq!(d.nodes(id)[0].text, "fn main() {} let a$y$;");
    assert_eq!(
        d.insert(id, p(0, 0), "x\ny", &Marks::default()),
        Some(p(0, 3))
    );
    assert_eq!(d.nodes(id)[0].text, "x yfn main() {} let a$y$;");
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(shape(&loaded, id), shape(&d, id));
    assert_eq!(
        page(&loaded, id)
            .nodes
            .iter()
            .map(|n| n.id)
            .collect::<Vec<_>>(),
        page(&d, id).nodes.iter().map(|n| n.id).collect::<Vec<_>>()
    );
}

#[test]
fn code_text_keeps_newlines_and_set_node_text_edits_only_the_difference() {
    let (mut a, id) = new_page(&[]);
    a.insert_node(
        id,
        0,
        NodeData::plain(
            Kind::Code {
                lang: String::new(),
                id: None,
            },
            "let a = 1;\nlet b = 2;",
        ),
    )
    .unwrap();
    let mut b = Document::load(&a.encode()).unwrap();
    a.set_node_text(id, 0, "let a = 10;\nlet b = 2;").unwrap();
    b.set_node_text(id, 0, "let a = 1;\nlet b = 2; // c")
        .unwrap();
    sync(&mut a, &mut b);
    assert_eq!(texts(&a, id), ["let a = 10;\nlet b = 2; // c"]);
    assert_eq!(texts(&a, id), texts(&b, id));
}

#[test]
fn malformed_remote_nodes_are_skipped_without_shifting_edits() {
    let yd = Doc::new();
    let layers = yd.get_or_insert_map("layers");
    let buckets = yd.get_or_insert_map("buckets");
    {
        let mut txn = yd.transact_mut();
        layers.insert(&mut txn, KEYS[9], MapPrelim::default());
        let bucket = buckets.insert(&mut txn, KEYS[9], MapPrelim::default());
        let blocks = bucket.insert(&mut txn, "blocks", MapPrelim::default());
        let fields = [
            ("kind", "page".into()),
            ("x", 0.0.into()),
            ("y", 0.0.into()),
            ("w", 5.0.into()),
            ("h", 5.0.into()),
            ("page_h", 880.0.into()),
        ];
        let block = blocks.insert(
            &mut txn,
            KEYS[0],
            MapPrelim::from_iter(
                fields.map(|(k, v): (&str, Any)| (k.to_string(), In::from(v))),
            ),
        );
        let node = |id, kind: &str, text: Option<&str>| {
            let mut f = vec![("kind".to_string(), In::from(Any::from(kind)))];
            if let Some(t) = text {
                f.push(("text".to_string(), In::from(TextPrelim::new(t))));
            }
            (id, f)
        };
        let (records, order) = node_containers(vec![
            node(KEYS[5], "p", Some("first")),
            node("bad id", "p", Some("x")),
            node(KEYS[6], "video", None),
            node(KEYS[7], "p", None),
            node(KEYS[8], "h", Some("second")),
        ]);
        let records = block.insert(&mut txn, "nodes", records);
        records.insert(&mut txn, KEYS[9], 3.0);
        block.insert(&mut txn, "nodeOrder", order);
    }
    let mut d = Document::load(
        &[
            b"MYELIN\x01\x01".as_slice(),
            &yd.transact()
                .encode_state_as_update_v1(&StateVector::default()),
        ]
        .concat(),
    )
    .unwrap();
    let id = KEYS[0].parse().unwrap();
    assert_eq!(texts(&d, id), ["first", "second"]);
    let a = d.page_anchor(id, 1, true).unwrap();
    d.insert(id, p(1, 6), "!", &Marks::default()).unwrap();
    d.split(id, p(0, 2)).unwrap();
    d.remove_node(id, 2).unwrap();
    assert_eq!(texts(&d, id), ["fi", "rst"]);
    assert_eq!(d.page_resolve(id, &a), Some(2));
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(texts(&loaded, id), ["fi", "rst"]);
}

#[test]
fn page_settings_round_trip_and_set_kind_keeps_nodes() {
    let mut d = Document::new();
    let l = d.add_layer();
    let settings = Page {
        layout: Layout::Continuous,
        page_numbers: true,
        name: "Notes".into(),
        ..Page::preset(Preset::A4)
    };
    let id = d
        .add_block(l, [1.0, 2.0, 794.0, 500.0], BlockKind::Page(settings))
        .unwrap();
    d.insert_node(id, 0, NodeData::plain(Kind::Para, "héllo"))
        .unwrap();
    d.set_kind(
        id,
        BlockKind::Page(Page {
            margin: 10.0,
            ..Page::custom()
        }),
    );
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(page(&loaded, id).margin, 10.0);
    assert_eq!(texts(&loaded, id), ["héllo"]);
    assert_eq!(shape(&loaded, id), shape(&d, id));
}

#[test]
fn setup_applies_paper_and_validates_margin() {
    let custom = Page {
        margin: 30.0,
        page_h: 500.0,
        ..Page::custom()
    };
    let (p, w) = custom.setup(Some(Preset::A4), 0.5, true).unwrap();
    assert_eq!(
        (p.preset, p.page_h, p.margin, p.page_numbers, w),
        (Some(Preset::A4), 1123.0, 48.0, true, Some(794.0))
    );
    let (kept, w) = p.setup(None, 2.0, false).unwrap();
    assert_eq!(
        (kept.preset, kept.page_h, kept.margin, w),
        (None, 1123.0, 192.0, None)
    );
    for bad in [-0.1, 2.01, f32::NAN, f32::INFINITY] {
        assert!(custom.setup(None, bad, false).is_none(), "{bad}");
    }
    assert_eq!(custom.margin_for(Some(Preset::Letter)), 96.0);
    assert_eq!(p.margin_for(Some(Preset::Letter)), 48.0);
    assert_eq!(Page::clean_name("  \t "), "Page Frame");
    assert_eq!(Page::clean_name(" Notes "), "Notes");
}

#[test]
fn inline_atoms_survive_concurrent_unicode_text_and_node_copy() {
    use myelin_core::node::{InlineObject, OBJECT};
    let (mut a, mut b, page) = pair(&["é🖋z"]);
    let mention = InlineObject::Mention {
        id: "peer-id".into(),
        label: "Mél 🖋".into(),
    };
    assert_eq!(
        a.insert_inline_object(page, p(0, 2), mention.clone()),
        Some(p(0, 3))
    );
    let end = a.nodes(page)[0].text.len();
    a.insert_inline_object(page, p(0, end), InlineObject::HardBreak)
        .unwrap();
    let note = InlineObject::NoteLink {
        title: "Notes/Épreuve".into(),
        note_id: None,
        page_frame_id: Some("another-frame".into()),
    };
    a.insert_inline_object(page, p(0, end + 1), note.clone())
        .unwrap();
    let mut bytes = Vec::new();
    Any::Map(std::sync::Arc::new(std::collections::HashMap::from([(
        "future".into(),
        Any::from(vec![0i32, 128, 255]),
    )])))
    .encode(&mut bytes);
    let opaque = InlineObject::Opaque(bytes);
    a.insert_inline_object(page, p(0, end + 2), opaque.clone())
        .unwrap();
    b.insert(page, p(0, 0), "λ", &Marks::default()).unwrap();
    sync(&mut a, &mut b);

    let objects = [
        (4, mention),
        (10, InlineObject::HardBreak),
        (11, note),
        (12, opaque),
    ];
    for doc in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        let node = &doc.nodes(page)[0];
        assert_eq!(node.text, format!("λé{OBJECT}🖋z{OBJECT}{OBJECT}{OBJECT}"));
        assert_eq!(node.inline, objects);
        assert!(
            node.inline
                .iter()
                .all(|(offset, _)| node.text.is_char_boundary(*offset))
        );
    }
    let part = a.nodes(page)[0].data().slice(4, 13);
    a.insert_node(page, 1, part).unwrap();
    let copy = &a.nodes(page)[1];
    assert_eq!(
        copy.inline,
        objects.map(|(offset, object)| (offset - 4, object))
    );
}

#[test]
fn bulk_converted_ink_finds_and_deletes_only_its_own_shifted_records() {
    use myelin_core::{doc::ElementHandle, stroke};
    let (mut d, page_id) = new_page(&["text"]);
    let layer = d.layers()[0].id;
    let line =
        |i: usize| [0, 1].map(|j| stroke::pack([(i * 20 + j * 8) as f32, 50., 1.], 1, j != 0));
    for i in 0..10 {
        d.add_stroke(layer, &line(i));
    }
    let ids: Vec<_> = (0..10).map(|i| d.stroke_id(layer, i).unwrap()).collect();
    for &id in ids.iter().skip(1).step_by(2) {
        let index = d.layers()[0].stroke_index(id).unwrap();
        d.anchor(
            &ElementHandle::Stroke { layer, index },
            page_id,
            0,
            [0.; 2],
            false,
        )
        .unwrap();
    }
    d.remove_stroke(layer, d.layers()[0].stroke_index(ids[0]).unwrap());

    let free = |d: &Document| {
        (0..d.layers()[0].strokes())
            .map(|i| {
                (
                    d.stroke_id(layer, i).unwrap(),
                    d.strokes(layer, i as usize)[0].clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    let ink = |d: &Document| {
        page(d, page_id)
            .ink
            .iter()
            .map(|ink| (ink.id, ink.geometry()))
            .collect::<Vec<_>>()
    };
    let mut reloaded = Document::load(&d.encode()).unwrap();
    assert_eq!(ink(&reloaded).len(), 5);
    assert!(ink(&reloaded) == ink(&d));
    let survivors = free(&reloaded);
    assert_eq!(survivors.len(), 4);
    reloaded.remove_block(page_id);
    assert_eq!(free(&reloaded), survivors);
    sync(&mut d, &mut reloaded);
    assert_eq!(free(&d), survivors);
    assert_eq!(free(&Document::load(&d.encode()).unwrap()), survivors);
}
