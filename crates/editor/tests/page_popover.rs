mod common;

use common::Rig;
use editor::blocks::page::input::{Dir, NestKind};
use myelin_core::{
    doc::Document,
    node::{Kind, Pos},
};

fn at(node: usize, at: usize) -> Pos {
    Pos { node, at }
}

fn fig(src: &str) -> Kind {
    Kind::Figure {
        src: src.into(),
        alt: String::new(),
        width: None,
        aspect: None,
        caption: String::new().into(),
    }
}

impl Rig {
    fn go(&mut self, d: Dir) {
        self.ed.move_to(&mut self.doc, d, false);
        self.relayout();
    }
}

fn math_page() -> Rig {
    let mut r = Rig::new(&[(Kind::Para, "a")]);
    r.typ("$x$");
    r.typ("b");
    r.at(0, 1);
    r
}

#[test]
fn the_caret_on_a_diagram_math_block_or_figure_opens_its_popover_and_a_text_node_does_not() {
    let mut r = Rig::new(&[
        (Kind::Para, "a"),
        (Kind::Mermaid, "graph TD"),
        (Kind::Math, "x"),
        (fig("s"), ""),
        (Kind::Para, "b"),
    ]);
    r.at(0, 1);
    assert!(r.ed.nested(&r.doc).is_none());
    let kinds: Vec<_> = (1..=3)
        .map(|n| {
            r.go(Dir::Right);
            let nested = r.ed.nested(&r.doc).unwrap();
            assert_eq!(nested.node, n);
            nested.kind
        })
        .collect();
    assert_eq!(
        kinds,
        [NestKind::Mermaid, NestKind::Display, NestKind::Figure]
    );
    r.go(Dir::Right);
    assert!(r.ed.nested(&r.doc).is_none());
    r.ed.select(&mut r.doc, at(0, 0), at(2, 0));
    assert!(r.ed.nested(&r.doc).is_none(), "a range does not open it");
}

#[test]
fn the_popover_text_goes_into_the_page_and_follows_undo_and_remote_edits() {
    let mut r = Rig::new(&[(Kind::Math, "x")]);
    r.at(0, 0);
    let n = r.ed.nested(&r.doc).unwrap();
    assert_eq!(n.text, "x");
    r.ed.nested_replace(&mut r.doc, "x^2\n+y");
    assert_eq!(r.texts(), ["x^2\n+y"], "a display formula has lines");
    r.ed.nested_replace(&mut r.doc, "x^2\n+y");
    r.undo();
    assert_eq!(
        (r.texts(), r.ed.nested(&r.doc).map(|n| n.text)),
        (vec!["x".to_string()], Some("x".to_string()))
    );
    let id = r.id;
    let mut other = Document::new();
    other.apply_snapshot(&r.doc.encode()).unwrap();
    other.set_node_text(id, 0, "remote").unwrap();
    r.doc.apply_snapshot(&other.encode()).unwrap();
    r.ed.sync(&r.doc);
    assert_eq!(
        r.ed.nested(&r.doc).map(|n| n.text),
        Some("remote".to_string())
    );
}

#[test]
fn enter_in_a_diagram_keeps_the_indent_and_three_in_a_row_leave_while_a_formula_leaves_at_its_end()
 {
    let mut r = Rig::new(&[(Kind::Mermaid, "  a")]);
    r.at(0, 0);
    assert!(r.ed.nested_enter(&mut r.doc, "  a", 3..3));
    assert_eq!(
        (r.texts()[0].as_str(), r.ed.take_nest_sel()),
        ("  a\n  ", Some(6..6))
    );
    assert!(r.ed.nested_enter(&mut r.doc, "  a\n  ", 6..6));
    assert!(r.ed.nested_enter(&mut r.doc, "  a\n  \n  ", 9..9));
    assert_eq!(
        (r.texts(), r.kinds().len(), r.ed.head),
        (["  a", ""].map(String::from).to_vec(), 2, at(1, 0)),
        "the blank lines asked to leave and are dropped"
    );
    assert!(r.ed.nested(&r.doc).is_none());

    let mut r = Rig::new(&[(Kind::Math, "x")]);
    r.at(0, 0);
    assert!(
        !r.ed.nested_enter(&mut r.doc, "x\ny", 0..0),
        "in the middle Enter is a new line for the field"
    );
    assert!(r.ed.nested_enter(&mut r.doc, "x", 1..1));
    assert_eq!(
        (r.kinds(), r.ed.head),
        ([Kind::Math, Kind::Para].to_vec(), at(1, 0))
    );
}

#[test]
fn a_diagram_tab_indents_the_lines_it_touches() {
    let mut r = Rig::new(&[(Kind::Mermaid, "a\nb")]);
    r.at(0, 0);
    assert!(r.ed.nested_tab(&mut r.doc, "a\nb", 0..3, false));
    assert_eq!(
        (r.texts()[0].as_str(), r.ed.take_nest_sel()),
        ("  a\n  b", Some(2..7))
    );
    let mut r = Rig::new(&[(Kind::Math, "a")]);
    r.at(0, 0);
    assert!(
        !r.ed.nested_tab(&mut r.doc, "a", 0..0, false),
        "a formula has no use for it"
    );
}

#[test]
fn arrows_at_the_edge_of_the_popover_leave_for_the_neighbouring_nodes() {
    let mut r = Rig::new(&[(Kind::Para, "a"), (Kind::Math, "x"), (Kind::Para, "b")]);
    r.at(1, 0);
    assert!(
        !r.ed.nested_arrow(&mut r.doc, "x", 1..1, Dir::Left),
        "not at the start"
    );
    assert!(r.ed.nested_arrow(&mut r.doc, "x", 0..0, Dir::Left));
    assert_eq!(r.ed.head, at(0, 1));
    r.at(1, 0);
    assert!(r.ed.nested_arrow(&mut r.doc, "xy", 2..2, Dir::Right));
    assert_eq!(
        (r.texts()[1].as_str(), r.ed.head),
        ("xy", at(2, 0)),
        "leaving gives the page the text"
    );
    r.at(1, 0);
    assert!(
        !r.ed.nested_arrow(&mut r.doc, "x\ny", 1..1, Dir::Down),
        "a multi-line source moves inside first"
    );
}

#[test]
fn a_figure_popover_is_one_markdown_line_that_sets_the_fields() {
    let mut r = Rig::new(&[(Kind::Para, "a"), (fig("blob:1"), "")]);
    r.at(1, 0);
    let n = r.ed.nested(&r.doc).unwrap();
    assert_eq!(n.text, "![](blob:1)");
    r.ed.nested_replace(&mut r.doc, "![cat](blob:1 \"A cat\")");
    assert_eq!(
        r.kinds()[1],
        Kind::Figure {
            src: "blob:1".into(),
            alt: "cat".into(),
            width: None,
            aspect: None,
            caption: "A cat".into()
        }
    );
    r.ed.nested_replace(&mut r.doc, "![cat](blob");
    assert_eq!(
        r.kinds()[1],
        Kind::Figure {
            src: "blob:1".into(),
            alt: "cat".into(),
            width: None,
            aspect: None,
            caption: "A cat".into()
        },
        "text that is no figure changes nothing"
    );
    r.ed.nested_exit(&mut r.doc);
    assert_eq!(
        (r.kinds().len(), r.ed.head),
        (3, at(2, 0)),
        "leaving a last figure makes the paragraph to continue in"
    );
}

#[test]
fn backspace_in_an_empty_popover_turns_a_block_into_a_paragraph() {
    let mut r = Rig::new(&[(Kind::Mermaid, "x")]);
    r.at(0, 0);
    r.ed.nested_replace(&mut r.doc, "");
    r.ed.nested_delete(&mut r.doc);
    assert_eq!((r.kinds(), r.ed.head), ([Kind::Para].to_vec(), at(0, 0)));
}

#[test]
fn arrows_step_onto_an_inline_formula_and_open_it_instead_of_passing_it() {
    let mut r = math_page();
    r.go(Dir::Right);
    assert_eq!(
        r.ed.nested(&r.doc).map(|n| (n.kind, n.at, n.text)),
        Some((NestKind::Inline, Some(1), "x".to_string()))
    );
    r.ed.nested_exit(&mut r.doc);
    assert_eq!(
        (r.ed.head, r.ed.nested(&r.doc)),
        (at(0, 2), None),
        "leaving by the right puts the caret after it"
    );
    r.go(Dir::Left);
    assert_eq!(
        r.ed.nested(&r.doc).map(|n| n.kind),
        Some(NestKind::Inline),
        "and left steps back onto it"
    );
    assert!(r.ed.nested_arrow(&mut r.doc, "x", 0..0, Dir::Left));
    assert_eq!(
        r.ed.head,
        at(0, 1),
        "out by the left puts the caret before it"
    );
}

#[test]
fn an_inline_formula_is_edited_through_set_object_and_a_blank_one_goes() {
    let mut r = math_page();
    r.go(Dir::Right);
    r.ed.nested_replace(&mut r.doc, "y^2");
    assert_eq!(r.doc.nodes(r.id)[0].objects, [(1, "y^2".to_string())]);
    r.ed.nested_replace(&mut r.doc, "  ");
    assert_eq!(
        (r.texts(), r.ed.nested(&r.doc)),
        (vec!["ab".to_string()], None)
    );
    r.undo();
    assert_eq!(r.doc.nodes(r.id)[0].objects.len(), 1);
}

#[test]
fn clicking_a_formula_picture_opens_it_and_one_on_a_diagram_selects_the_node() {
    let mut r = Rig::new(&[(Kind::Para, "a")]);
    r.typ("$x$");
    r.doc
        .insert_node(
            r.id,
            1,
            myelin_core::node::NodeData::plain(Kind::Mermaid, "graph"),
        )
        .unwrap();
    let l = r.relayout();
    let o = l.objects.iter().find(|o| o.at.is_some()).unwrap().rect;
    assert!(
        !r.ed.click(&mut r.doc, [o[0] + 1.0, o[1] + 1.0], 1, false),
        "no drag follows"
    );
    assert_eq!(r.ed.nested(&r.doc).map(|n| n.kind), Some(NestKind::Inline));
    let o = l.objects.iter().find(|o| o.at.is_none()).unwrap().rect;
    r.ed.click(&mut r.doc, [o[0] + 1.0, o[1] + 1.0], 1, false);
    assert_eq!(
        r.ed.nested(&r.doc).map(|n| (n.kind, n.node)),
        Some((NestKind::Mermaid, 1))
    );
}

#[test]
fn up_and_down_enter_an_inline_formula_whose_picture_is_over_the_column() {
    let mut r = Rig::new(&[(Kind::Para, "abcdefgh"), (Kind::Para, "")]);
    r.at(1, 0);
    r.typ("ab$q$");
    r.at(0, 1);
    r.go(Dir::Down);
    assert_eq!(
        (r.ed.nested(&r.doc), r.ed.head),
        (None, at(1, 1)),
        "column 1 is over the text"
    );
    r.at(0, 2);
    r.go(Dir::Down);
    assert_eq!(
        r.ed.nested(&r.doc).map(|n| (n.kind, n.at)),
        Some((NestKind::Inline, Some(2))),
        "column 2 is over the formula"
    );
}

#[test]
fn a_code_block_language_is_picked_from_its_menu_as_its_own_undo_step() {
    let mut r = Rig::new(&[(
        Kind::Code {
            lang: String::new(),
            id: None,
        },
        "fn main() {}",
    )]);
    r.at(0, 3);
    r.ed.toggle_language(&r.doc, 0);
    let (m, node, rows) = r.ed.language_menu(&r.doc).unwrap();
    assert_eq!((node, m.pick, rows[0].1), (0, 0, ""));
    let rust = rows.iter().position(|r| r.1 == "rust").unwrap();
    r.ed.move_language(&r.doc, rust as isize);
    assert!(r.ed.pick_language(&mut r.doc, None));
    assert_eq!(
        r.kinds()[0],
        Kind::Code {
            lang: "rust".into(),
            id: None,
        }
    );
    assert!(r.ed.language_menu(&r.doc).is_none(), "the menu closes");
    assert_eq!(r.ed.head, at(0, 3));
    r.typ("x");
    r.undo();
    assert_eq!(
        r.kinds()[0],
        Kind::Code {
            lang: "rust".into(),
            id: None,
        },
        "typing after it is its own step"
    );
    r.undo();
    assert_eq!(
        r.kinds()[0],
        Kind::Code {
            lang: String::new(),
            id: None,
        }
    );
    r.ed.toggle_language(&r.doc, 0);
    r.ed.toggle_language(&r.doc, 0);
    assert!(r.ed.language_menu(&r.doc).is_none(), "the chip toggles it");
    r.ed.toggle_language(&r.doc, 0);
    r.ed.move_to(&mut r.doc, Dir::Right, false);
    assert!(r.ed.language_menu(&r.doc).is_none(), "moving closes it");
}
