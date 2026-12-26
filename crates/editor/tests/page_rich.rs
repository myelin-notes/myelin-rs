mod common;

use common::Rig;
use editor::blocks::page::input::openable;
use myelin_core::node::{InlineObject, Kind, MarkEdit, Pos};

fn at(node: usize, at: usize) -> Pos {
    Pos { node, at }
}

#[test]
fn shift_enter_breaks_the_line_inside_the_block() {
    let mut r = Rig::new(&[(Kind::Bullet { level: 1 }, "ab")]);
    r.at(0, 1);
    r.ed.enter(&mut r.doc, true);
    r.relayout();
    let node = r.doc.nodes(r.id)[0].clone();
    assert_eq!(r.kinds(), [Kind::Bullet { level: 1 }], "no new item");
    assert_eq!(node.inline, [(1, InlineObject::HardBreak)]);
    assert!(r.ed.head.at > 1, "the caret is after the break");
    let lines = r.ed.laid.as_ref().unwrap().lines.len();
    assert_eq!(lines, 2);
}

#[test]
fn a_click_on_a_tasks_box_ticks_it_and_a_click_on_its_text_does_not() {
    let task = |checked| Kind::Task { level: 0, checked };
    let mut r = Rig::new(&[(task(false), "buy"), (Kind::Para, "")]);
    let c = r.relayout().caret(at(0, 0), false).unwrap();
    let y = c.y + c.h / 2.0;
    r.ed.click(&mut r.doc, [c.x + 4.0, y], 1, false);
    assert_eq!(r.kinds()[0], task(false));
    r.ed.click(&mut r.doc, [c.x - 8.0, y], 1, false);
    assert_eq!(r.kinds()[0], task(true));
    r.relayout();
    r.undo();
    assert_eq!(r.kinds()[0], task(false));
}

#[test]
fn run_values_apply_to_the_selection_or_to_what_is_typed_next() {
    let mut r = Rig::new(&[(Kind::Para, "ab")]);
    r.at(0, 2);
    r.ed.restyle(&mut r.doc, MarkEdit::Size(Some(30)));
    assert_eq!(r.ed.shown_marks(&r.doc).extra().size, Some(30));
    r.typ("c");
    r.ed.select(&mut r.doc, at(0, 0), at(0, 1));
    r.ed.restyle(&mut r.doc, MarkEdit::Color(Some(3)));
    r.relayout();
    let runs: Vec<_> = r.doc.nodes(r.id)[0]
        .marks
        .iter()
        .map(|(n, m)| (*n, m.extra().size, m.extra().color))
        .collect();
    assert_eq!(
        runs,
        [(1, None, Some(3)), (1, None, None), (1, Some(30), None)]
    );
    r.undo();
    assert_eq!(r.doc.nodes(r.id)[0].marks[0].1.extra().color, None);
}

#[test]
fn the_link_at_the_caret_is_the_one_under_it() {
    let mut r = Rig::new(&[(Kind::Para, "see it")]);
    let link = MarkEdit::Link(Some("example.com/a".into()));
    r.doc.set_marks(r.id, at(0, 4), at(0, 6), &link);
    r.relayout();
    r.at(0, 1);
    assert_eq!(r.ed.link_here(&r.doc), None);
    r.at(0, 5);
    assert_eq!(
        r.ed.link_here(&r.doc).as_deref(),
        Some("https://example.com/a")
    );
}

#[test]
fn only_addresses_that_can_be_opened_are() {
    for (href, url) in [
        ("https://a.dev/x", Some("https://a.dev/x")),
        (" mailto:a@b.c ", Some("mailto:a@b.c")),
        ("localhost:3000/p", Some("http://localhost:3000/p")),
        ("10.0.0.1", Some("http://10.0.0.1")),
        ("//cdn.dev/a", Some("https://cdn.dev/a")),
        ("docs.dev?q=1", Some("https://docs.dev?q=1")),
        ("just words", None),
        ("file:///etc/passwd", None),
        ("myelin-pdf:a/1/0-2", None),
        ("notes/today", None),
        ("", None),
    ] {
        assert_eq!(openable(href).as_deref(), url, "{href}");
    }
}

#[test]
fn a_loaded_pictures_shape_is_kept_once_outside_undo_and_not_on_a_locked_page() {
    use editor::blocks::page::flow::Flow;
    use myelin_core::doc::{Document, ElementHandle};
    let figure = Kind::Figure {
        src: "/tmp/a.png".into(),
        alt: String::new(),
        width: None,
        aspect: None,
        caption: "".into(),
    };
    let (mut d, page) = common::new_page(&[(figure, "")]);
    let shape = |d: &Document| match d.nodes(page)[0].kind {
        Kind::Figure { aspect, .. } => aspect,
        ref k => panic!("{k:?}"),
    };
    let flow = Flow::default();
    flow.set_shaper(std::rc::Rc::new(common::Mono));
    let settle = |d: &mut Document| {
        flow.laid_of(d, page);
        flow.sync(d, |b| b.rect)
    };
    d.set_locked(&ElementHandle::Block(page), true);
    settle(&mut d);
    assert_eq!(shape(&d), None);
    d.set_locked(&ElementHandle::Block(page), false);
    d.page_undo_boundary(page);
    d.insert_node(page, 1, myelin_core::node::NodeData::plain(Kind::Para, "x"))
        .unwrap();
    assert!(settle(&mut d));
    assert_eq!(shape(&d), Some(2.0));
    settle(&mut d);
    let saved = d.encode();
    settle(&mut d);
    assert_eq!(d.encode(), saved, "nothing is written again");
    // Undo takes back the paragraph and leaves the shape.
    assert!(d.page_undo(page, false));
    assert_eq!((d.nodes(page).len(), shape(&d)), (1, Some(2.0)));
}
