mod common;

use std::sync::Arc;

use common::{new_page, pair, sync};
use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Document, ElementHandle, FIRST_CUSTOM, TextFace},
    markdown,
    node::{InlineObject, Kind, MarkEdit, Marks, NodeData, Pos},
};
use yrs::{
    Any, Doc, Map, MapRef, OffsetKind, Options, Out, ReadTxn, Text, TextRef, Transact, Update,
    types::Attrs, updates::decoder::Decode,
};

const RED: [u8; 4] = [200, 10, 20, 255];

fn p(node: usize, at: usize) -> Pos {
    Pos { node, at }
}

fn text_box(text: &str) -> BlockKind {
    BlockKind::Text {
        text: text.into(),
        size: 24.,
        color: 0,
    }
}

fn board(text: &str, face: &TextFace) -> (Document, BlockId) {
    let mut d = Document::new();
    let layer = d.add_layer();
    let id = d
        .add_text_block(layer, [0., 0., 200., 80.], text_box(text), face)
        .unwrap();
    (d, id)
}

fn replica(d: &Document) -> Document {
    Document::load(&d.encode()).unwrap()
}

/// A plain yrs peer, reading the bytes without this crate.
fn raw(d: &Document) -> Doc {
    let doc = Doc::with_options(Options {
        offset_kind: OffsetKind::Bytes,
        ..Options::default()
    });
    doc.transact_mut()
        .apply_update(Update::decode_v1(&d.encode()[8..]).unwrap())
        .unwrap();
    doc
}

/// Every shared text reading `content`, with the map holding it.
fn texts(doc: &Doc, content: &str) -> Vec<(MapRef, TextRef)> {
    use yrs::{Array, GetString};
    fn find(txn: &impl ReadTxn, value: Out, content: &str, out: &mut Vec<(MapRef, TextRef)>) {
        match value {
            Out::YMap(map) => {
                for (_, value) in map.iter(txn) {
                    match value {
                        Out::YText(t) if t.get_string(txn) == content => {
                            out.push((map.clone(), t))
                        }
                        value => find(txn, value, content, out),
                    }
                }
            }
            Out::YArray(a) => a.iter(txn).for_each(|v| find(txn, v, content, out)),
            _ => {}
        }
    }
    let buckets: MapRef = doc.get_or_insert_map("buckets");
    let mut out = Vec::new();
    find(&doc.transact(), Out::YMap(buckets), content, &mut out);
    out
}

fn attrs(doc: &Doc, content: &str) -> Vec<(String, Attrs)> {
    let (_, text) = texts(doc, content).remove(0);
    let txn = doc.transact();
    text.diff(&txn, |_| ())
        .into_iter()
        .map(|d| {
            let run = match d.insert {
                Out::Any(Any::String(s)) => s.to_string(),
                _ => "\u{1}".into(),
            };
            (run, d.attributes.map(|a| *a).unwrap_or_default())
        })
        .collect()
}

fn runs(d: &Document, id: BlockId) -> Vec<(String, Marks)> {
    d.text_block_runs(id).unwrap()
}

#[test]
fn box_runs_and_face_are_sparse_attributes_that_merge() {
    let (mut a, id) = board("abcdef", &TextFace::default());
    assert_eq!(a.text_face(id), TextFace::default());
    let fields = raw(&a);
    let (map, _) = texts(&fields, "abcdef").remove(0);
    for key in ["fontFamily", "bold", "italic"] {
        assert!(!map.contains_key(&fields.transact(), key), "{key}");
    }

    assert!(a.style_text_block(id, &MarkEdit::Bold(true)));
    let mut b = replica(&a);
    // Different marks on one range, from two peers, all survive.
    let slot = a.declare_color(RED);
    assert!(a.format_text_block(id, 1..4, &MarkEdit::Color(Some(slot))));
    assert!(a.format_text_block(id, 1..4, &MarkEdit::Bold(false)));
    assert!(b.format_text_block(id, 2..5, &MarkEdit::Size(Some(40))));
    assert!(b.format_text_block(id, 2..5, &MarkEdit::Family(Some("Lora".into()))));
    sync(&mut a, &mut b);
    for d in [&a, &b, &replica(&a)] {
        assert_eq!(d.colors(), [(slot, RED)]);
        assert!(d.text_face(id).bold);
        let at_c = runs(d, id);
        let c = &at_c.iter().find(|r| r.0.starts_with('c')).unwrap().1;
        assert!(c.unbold, "{at_c:?}");
        let e = c.extra();
        assert_eq!(
            (e.color, e.size, e.family.as_deref()),
            (Some(slot), Some(40), Some("Lora"))
        );
    }
    let read = attrs(&raw(&a), "abcdef");
    let c = &read.iter().find(|r| r.0.starts_with('c')).unwrap().1;
    assert_eq!(c.get("bold"), Some(&Any::Bool(false)));
    assert_eq!(c.get("color"), Some(&Any::from(f64::from(slot))));
    assert_eq!(c.get("fontSize"), Some(&Any::from(40.0)));
    assert_eq!(c.get("fontFamily"), Some(&Any::from("Lora")));
    assert!(read[0].1.is_empty());

    // A whole-box value replaces every run's own.
    assert!(a.style_text_block(id, &MarkEdit::Size(Some(30))));
    assert!(runs(&a, id).iter().all(|r| r.1.extra().size.is_none()));
    assert!(matches!(
        a.find_block(id).unwrap().1.kind,
        BlockKind::Text { size: 30.0, .. }
    ));
}

#[test]
fn code_excludes_the_other_marks() {
    let (mut d, page) = new_page(&["abcd"]);
    d.set_marks(page, p(0, 0), p(0, 4), &MarkEdit::Bold(true));
    d.set_marks(page, p(0, 0), p(0, 4), &MarkEdit::Link(Some("u".into())));
    d.set_marks(page, p(0, 1), p(0, 3), &MarkEdit::Code(true));
    d.set_marks(page, p(0, 0), p(0, 4), &MarkEdit::Italic(true));
    let read = attrs(&raw(&d), "abcd");
    let code = &read.iter().find(|r| r.0 == "bc").unwrap().1;
    assert_eq!(code.keys().collect::<Vec<_>>(), [&Arc::from("code")]);
    assert!(read[0].1.contains_key("italic"));

    // Typed backticks exclude them too.
    let (mut d, page) = new_page(&["a `c"]);
    d.set_marks(page, p(0, 0), p(0, 4), &MarkEdit::Bold(true));
    d.insert(page, p(0, 4), "`", &Marks::default()).unwrap();
    d.autoformat(page, p(0, 4), '`').unwrap();
    let read = attrs(&raw(&d), "a c");
    assert_eq!(read[1].1.keys().collect::<Vec<_>>(), [&Arc::from("code")]);

    // Peers who combine them concurrently keep both, and a mark can be taken off code.
    let (mut a, mut b, page) = pair(&["abcd"]);
    a.set_marks(page, p(0, 0), p(0, 4), &MarkEdit::Code(true));
    b.set_marks(page, p(0, 0), p(0, 4), &MarkEdit::Bold(true));
    sync(&mut a, &mut b);
    let both = Marks {
        bold: true,
        code: true,
        ..Marks::default()
    };
    assert_eq!(a.nodes(page)[0].marks, [(4, both.clone())]);
    assert_eq!(b.nodes(page)[0].marks, [(4, both.clone())]);
    assert_eq!(MarkEdit::Italic(true).apply(both.clone()), both);
    a.set_marks(page, p(0, 0), p(0, 4), &MarkEdit::Bold(false));
    let code = MarkEdit::Code(true).apply(both);
    assert_eq!(a.nodes(page)[0].marks, [(4, code)]);
}

#[test]
fn malformed_values_are_left_out_and_neighbours_stay() {
    let (d, id) = board("abcdef", &TextFace::default());
    let peer = raw(&d);
    let (map, text) = texts(&peer, "abcdef").remove(0);
    let before = peer.transact().state_vector();
    {
        let mut txn = peer.transact_mut();
        let bad = Attrs::from([
            ("color".into(), Any::from(300.0)),
            ("fontSize".into(), Any::from(-3.0)),
            ("fontFamily".into(), Any::from(true)),
            ("bold".into(), Any::from("yes")),
            ("link".into(), Any::from(4.0)),
        ]);
        text.format(&mut txn, 0, 2, bad);
        text.format(
            &mut txn,
            2,
            2,
            Attrs::from([("italic".into(), true.into())]),
        );
        map.insert(&mut txn, "fontFamily", 7);
        map.insert(&mut txn, "bold", "true");
    }
    let update = peer.transact().encode_state_as_update_v1(&before);
    let mut d = d;
    d.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    assert_eq!(d.text_face(id), TextFace::default());
    let read = runs(&d, id);
    assert_eq!(
        read.iter().map(|r| r.0.as_str()).collect::<String>(),
        "abcdef"
    );
    assert_eq!(read[0].1, Marks::default());
    assert!(read.iter().any(|r| r.0 == "cd" && r.1.italic));
}

#[test]
fn a_custom_colour_and_link_title_survive_copy_between_documents() {
    let (mut a, page) = new_page(&["page text"]);
    let layer = a.layers()[0].id;
    let boxed = a
        .add_block(layer, [0., 0., 100., 20.], text_box("in a box"))
        .unwrap();
    let slot = a.declare_color(RED);
    a.set_marks(page, p(0, 0), p(0, 4), &MarkEdit::Color(Some(slot)));
    assert!(a.format_text_block(boxed, 0..2, &MarkEdit::Color(Some(slot))));
    let cell = a.insert_table(page, 1, 1, 2).unwrap();
    let column = match &a.nodes(page)[cell].kind {
        Kind::Table(t) => t.columns[0].clone(),
        k => panic!("{k:?}"),
    };
    let rich = NodeData {
        marks: vec![(
            4,
            Marks::default().with(|e| {
                e.color = Some(slot);
                e.size = Some(18);
                e.family = Some("Lora".into());
                e.link = Some("https://y.org".into());
                e.title = Some("Y".into());
            }),
        )],
        ..NodeData::plain(Kind::Para, "cell")
    };
    a.replace_table_cell(page, cell, 1, &column, 0..0, &[rich.clone()])
        .unwrap();

    // The target already uses the source's slot for another colour.
    let mut b = Document::new();
    let target = b.add_layer();
    let taken = (0..=2000)
        .map(|i: u16| [(i % 256) as u8, (i / 256) as u8, 0, 255])
        .find(|c| b.color_slot(*c) == slot)
        .unwrap();
    let filler = b
        .add_block(target, [0., 0., 100., 20.], text_box("x"))
        .unwrap();
    b.declare_color(taken);
    b.format_text_block(filler, 0..1, &MarkEdit::Color(Some(slot)));
    let mut a_colors = a.colors();
    a_colors.retain(|c| c.0 == slot);
    let clip = a.copy_elements(
        &[ElementHandle::Block(page), ElementHandle::Block(boxed)],
        &Default::default(),
    );
    let pasted = b.paste_elements(&clip, target, [10., 10.]);
    let b = replica(&b);
    let here = b.colors().iter().find(|c| c.1 == RED).unwrap().0;
    assert!(here >= FIRST_CUSTOM && here != slot);
    for handle in pasted {
        let ElementHandle::Block(id) = handle else {
            continue;
        };
        match &b.find_block(id).unwrap().1.kind {
            BlockKind::Text { .. } => {
                assert_eq!(runs(&b, id)[0].1.extra().color, Some(here));
            }
            _ => {
                let nodes = b.nodes(id);
                assert_eq!(nodes[0].marks[0].1.extra().color, Some(here));
                let Kind::Table(t) = &nodes[1].kind else {
                    panic!()
                };
                let marks = &t.blocks(1, 0)[0].marks[0].1;
                assert_eq!(marks.extra().color, Some(here));
                assert_eq!(marks.extra().size, Some(18));
                assert_eq!(marks.extra().family.as_deref(), Some("Lora"));
                assert_eq!(marks.link(), Some("https://y.org"));
                assert_eq!(marks.extra().title.as_deref(), Some("Y"));
            }
        }
    }

    // Text pasted from the clipboard carries its source palette, and a lost entry is theme ink.
    let (mut c, page) = new_page(&["z"]);
    let mut nodes = vec![rich.clone(), rich];
    nodes[1].marks[0].1 = Marks::default().with(|e| e.color = Some(FIRST_CUSTOM + 1));
    nodes[0].marks[0].1 = Marks::default().with(|e| e.color = Some(slot));
    c.adopt_node_colors(&mut nodes, &a_colors);
    c.paste_nodes(page, p(0, 1), p(0, 1), nodes).unwrap();
    let c = replica(&c);
    let here = c.colors().iter().find(|x| x.1 == RED).unwrap().0;
    let used: Vec<_> = c
        .nodes(page)
        .iter()
        .flat_map(|n| n.marks.iter().filter_map(|m| m.1.extra().color))
        .collect();
    assert_eq!(used, [here, 0]);
}

#[test]
fn figure_size_and_caption_are_stored_merged_and_undone() {
    let (mut a, page) = new_page(&[""]);
    a.set_node_kind(
        page,
        0,
        Kind::Figure {
            src: "p.png".into(),
            alt: "alt".into(),
            width: None,
            aspect: None,
            caption: "".into(),
        },
    )
    .unwrap();
    a.set_figure(page, 0, "p.png", "alt", "a **bold** [[Note]] @x")
        .unwrap();
    let mut b = replica(&a);
    a.page_undo_boundary(page);
    a.set_figure_width(page, 0, Some(0.05)).unwrap();
    b.set_figure_aspect(page, 0, 1.5).unwrap();
    sync(&mut a, &mut b);
    let figure = |d: &Document| match d.nodes(page)[0].kind.clone() {
        Kind::Figure {
            width,
            aspect,
            caption,
            ..
        } => (width, aspect, caption),
        k => panic!("{k:?}"),
    };
    let (width, aspect, caption) = figure(&replica(&a));
    assert_eq!((width, aspect), (Some(0.15), Some(1.5)));
    assert!(caption.marks.iter().any(|m| m.1.bold));
    assert!(matches!(
        &caption.inline[..],
        [(_, InlineObject::NoteLink { title, .. })] if title == "Note"
    ));
    let raw_doc = raw(&a);
    assert!(
        attrs(&raw_doc, &caption.text.replace('\u{1}', ""))
            .iter()
            .any(|r| r.0 == "bold" && r.1.contains_key("bold"))
    );
    a.page_undo(page, false);
    assert_eq!(figure(&a).0, None);
    assert_eq!(figure(&a).1, Some(1.5), "the peer's change stays");
}

#[test]
fn peers_editing_one_caption_keep_each_others_words() {
    let (mut a, page) = new_page(&[""]);
    let figure = |caption: &str| Kind::Figure {
        src: "p.png".into(),
        alt: String::new(),
        width: None,
        aspect: None,
        caption: caption.into(),
    };
    a.set_node_kind(page, 0, figure("the résumé cat")).unwrap();
    let mut b = replica(&a);
    a.set_node_kind(page, 0, figure("See the résumé cat"))
        .unwrap();
    b.set_node_kind(page, 0, figure("the résumè cat")).unwrap();
    sync(&mut a, &mut b);
    for d in [&a, &b] {
        assert_eq!(d.nodes(page)[0].kind, figure("See the résumè cat"));
    }
}

#[test]
fn markdown_keeps_titles_links_to_notes_and_hard_breaks() {
    let md = "[t](https://x.y \"Title\") [[Folder/Note|alias]]\\\nnext";
    let nodes = markdown::parse(md);
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].marks[0].1.extra().title.as_deref(), Some("Title"));
    let kinds: Vec<_> = nodes[0].inline.iter().map(|i| i.1.clone()).collect();
    assert_eq!(
        kinds,
        [
            InlineObject::NoteLink {
                title: "Folder/Note|alias".into(),
                note_id: None,
                page_frame_id: None,
            },
            InlineObject::HardBreak,
        ]
    );
    assert_eq!(markdown::write(&nodes), md);
}
