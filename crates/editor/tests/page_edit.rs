mod common;

use common::{Rig, new_page, node};
use editor::blocks::page::input::{Dir, PageEdit, doc_end, seed_marks};
use myelin_core::{
    doc::Document,
    node::{Kind, Marks, Node, NodeData, Pos},
};

fn at(node: usize, at: usize) -> Pos {
    Pos { node, at }
}

fn fig() -> Kind {
    Kind::Figure {
        src: "s".into(),
        alt: String::new(),
        width: None,
        aspect: None,
        caption: String::new().into(),
    }
}

/// 0 "top", 1 table, 2 figure, 3 rule, 4 page break, 5 "bottom".
fn mixed() -> Rig {
    let (mut doc, id) = new_page(&[
        (Kind::Para, "top"),
        (fig(), ""),
        (Kind::Rule, ""),
        (Kind::Break, ""),
        (Kind::Para, "bottom"),
    ]);
    doc.insert_table(id, 1, 1, 2).unwrap();
    doc.page_undo_boundary(id);
    Rig::open(doc, id, Some(at(0, 3)))
}

impl Rig {
    fn go(&mut self, d: Dir) -> (Pos, Pos) {
        self.ed.move_to(&mut self.doc, d, false);
        self.relayout();
        (self.ed.anchor, self.ed.head)
    }

    fn extend(&mut self, d: Dir) {
        self.ed.move_to(&mut self.doc, d, true);
        self.relayout();
    }
}

#[test]
fn arrows_walk_the_text_then_cross_into_the_next_node() {
    let mut r = Rig::new(&[(Kind::Para, "ab"), (Kind::Para, "c\u{e9}")]);
    assert_eq!(
        r.ed.head,
        at(1, 3),
        "a page opens with the caret at its end"
    );
    r.go(Dir::DocStart);
    assert_eq!(r.ed.head, at(0, 0));
    assert_eq!(
        [r.go(Dir::Right).1, r.go(Dir::Right).1, r.go(Dir::Right).1],
        [at(0, 1), at(0, 2), at(1, 0)]
    );
    assert_eq!(
        [
            r.go(Dir::Left).1,
            r.go(Dir::Right).1,
            r.go(Dir::Right).1,
            r.go(Dir::Right).1,
            r.go(Dir::Right).1
        ],
        [at(0, 2), at(1, 0), at(1, 1), at(1, 3), at(1, 3)]
    );
    r.go(Dir::DocStart);
    assert_eq!(r.go(Dir::WordRight).1, at(0, 2));
    assert_eq!(
        r.go(Dir::WordRight).1,
        at(1, 0),
        "a word step at a node's end crosses to the next node"
    );
    assert_eq!(r.go(Dir::WordLeft).1, at(0, 2));
    assert_eq!(r.go(Dir::DocEnd).1, at(1, 3));
}

#[test]
fn the_caret_walks_the_cells_of_a_table_stops_on_each_picture_and_skips_page_breaks() {
    let mut r = mixed();
    let stops: Vec<_> = (0..9).map(|_| r.go(Dir::Right).1).collect();
    assert_eq!(
        stops,
        [
            at(1, 0),
            at(1, 0),
            at(1, 0),
            at(1, 0),
            at(2, 0),
            at(3, 0),
            at(5, 0),
            at(5, 1),
            at(5, 2)
        ],
        "the four cells each take a step"
    );
    assert!(r.ed.cell.is_none());
    r.go(Dir::DocEnd);
    let back: Vec<_> = (0..6).map(|_| r.go(Dir::Left).1).collect();
    assert_eq!(
        back,
        [at(5, 5), at(5, 4), at(5, 3), at(5, 2), at(5, 1), at(5, 0)]
    );
    let out: Vec<_> = (0..7).map(|_| r.go(Dir::Left).1).collect();
    assert_eq!(
        out,
        [
            at(3, 0),
            at(2, 0),
            at(1, 0),
            at(1, 0),
            at(1, 0),
            at(1, 0),
            at(0, 3)
        ]
    );
}

#[test]
fn up_and_down_step_through_every_kind_of_node() {
    let mut r = mixed();
    r.go(Dir::DocStart);
    r.go(Dir::Right);
    let down: Vec<_> = (0..6).map(|_| r.go(Dir::Down).1.node).collect();
    assert_eq!(
        down,
        [1, 1, 2, 3, 5, 5],
        "two table rows, then the last step finds no line below and goes to the end"
    );
    assert_eq!(r.ed.head, doc_end(r.doc.nodes(r.id)));
    let up: Vec<_> = (0..6).map(|_| r.go(Dir::Up).1.node).collect();
    assert_eq!(up, [3, 2, 1, 1, 0, 0]);
    assert_eq!(
        r.ed.head,
        at(0, 0),
        "past the first line it goes to the start"
    );
}

#[test]
fn vertical_movement_keeps_its_column_through_a_shorter_line() {
    let mut r = Rig::new(&[
        (Kind::Para, "abcdef"),
        (Kind::Para, "x"),
        (Kind::Para, "abcdef"),
    ]);
    r.go(Dir::DocStart);
    r.go(Dir::Right);
    r.go(Dir::Right);
    r.go(Dir::Right);
    assert_eq!(
        [
            r.go(Dir::Down).1,
            r.go(Dir::Down).1,
            r.go(Dir::Up).1,
            r.go(Dir::Up).1
        ],
        [at(1, 1), at(2, 3), at(1, 1), at(0, 3)]
    );
}

#[test]
fn line_start_and_end_stay_in_the_node_and_wrapped_lines_split_it() {
    let mut r = Rig::new(&[(Kind::Para, "a"), (Kind::Para, &"w".repeat(30))]);
    r.ed.select(&mut r.doc, at(1, 5), at(1, 5));
    assert_eq!(r.go(Dir::LineEnd).1, at(1, 20));
    assert!(r.ed.end, "the caret at a wrap is at the end of its line");
    assert_eq!(r.go(Dir::LineStart).1, at(1, 0));
    r.ed.select(&mut r.doc, at(1, 25), at(1, 25));
    assert_eq!(r.go(Dir::LineStart).1, at(1, 20));
}

#[test]
fn shift_extends_across_nodes_and_an_arrow_collapses_to_the_selections_edge() {
    let mut r = Rig::new(&[(Kind::Para, "abc"), (Kind::Para, "def")]);
    r.go(Dir::DocStart);
    r.go(Dir::Right);
    r.extend(Dir::Down);
    assert_eq!((r.ed.anchor, r.ed.head), (at(0, 1), at(1, 1)));
    r.extend(Dir::Right);
    assert_eq!(r.ed.sel(), (at(0, 1), at(1, 2)));
    r.go(Dir::Left);
    assert_eq!(
        (r.ed.anchor, r.ed.head),
        (at(0, 1), at(0, 1)),
        "left collapses to the start"
    );
    r.extend(Dir::DocEnd);
    r.go(Dir::Right);
    assert_eq!(r.ed.head, at(1, 3));
    // A backwards selection reports its ends in order.
    r.go(Dir::DocEnd);
    r.extend(Dir::DocStart);
    assert_eq!((r.ed.head, r.ed.sel()), (at(0, 0), (at(0, 0), at(1, 3))));
}

#[test]
fn select_all_takes_the_page_or_only_the_code_the_caret_is_in() {
    let mut r = Rig::new(&[
        (Kind::Para, "a"),
        (
            Kind::Code {
                lang: String::new(),
                id: None,
            },
            "x\ny",
        ),
        (Kind::Para, "b"),
    ]);
    r.ed.select(&mut r.doc, at(2, 1), at(2, 1));
    r.ed.select_all(&mut r.doc);
    assert_eq!(r.ed.sel(), (at(0, 0), at(2, 1)));
    r.ed.select(&mut r.doc, at(1, 1), at(1, 1));
    r.ed.select_all(&mut r.doc);
    assert_eq!(r.ed.sel(), (at(1, 0), at(1, 3)));
    // A page that ends on a picture ends the selection at it.
    let mut r = Rig::new(&[(Kind::Para, "a"), (fig(), "")]);
    r.ed.select_all(&mut r.doc);
    assert_eq!(r.ed.sel(), (at(0, 0), at(1, 0)));
}

fn click(r: &mut Rig, node: usize, at_x: f32, count: usize, shift: bool) {
    let l = r.relayout();
    let line = &l.lines[l.node_lines(node).start];
    r.ed.click(
        &mut r.doc,
        [line.pos[0] + at_x, line.pos[1] + 2.0],
        count,
        shift,
    );
    r.relayout();
}

#[test]
fn clicks_place_the_caret_pick_words_and_nodes_and_drag_grows_by_the_same_unit() {
    let mut r = Rig::new(&[(Kind::Para, "one two three"), (Kind::Para, "four")]);
    click(&mut r, 0, 8.0 * 5.0 + 1.0, 1, false);
    assert_eq!(r.ed.head, at(0, 5));
    click(&mut r, 0, 8.0 * 9.0, 1, true);
    assert_eq!(
        (r.ed.anchor, r.ed.head),
        (at(0, 5), at(0, 9)),
        "shift extends"
    );
    click(&mut r, 0, 8.0 * 5.0, 2, false);
    assert_eq!(
        r.ed.sel(),
        (at(0, 4), at(0, 7)),
        "a double click picks the word"
    );
    let l = r.relayout();
    let end_of_three = [20.0 + 8.0 * 12.0, l.lines[0].pos[1] + 2.0];
    r.ed.drag(&mut r.doc, end_of_three);
    assert_eq!(
        r.ed.sel(),
        (at(0, 4), at(0, 13)),
        "dragging adds whole words"
    );
    r.ed.drag(&mut r.doc, [20.0, l.lines[0].pos[1] + 2.0]);
    assert_eq!(
        r.ed.sel(),
        (at(0, 0), at(0, 7)),
        "and back before the first one"
    );
    click(&mut r, 0, 8.0 * 5.0, 3, false);
    assert_eq!(
        r.ed.sel(),
        (at(0, 0), at(0, 13)),
        "a triple click picks the node"
    );
    let l = r.relayout();
    r.ed.drag(&mut r.doc, [20.0, l.lines[1].pos[1] + 2.0]);
    assert_eq!(r.ed.sel(), (at(0, 0), at(1, 4)));
}

#[test]
fn a_click_on_a_picture_or_table_selects_that_node_as_a_whole() {
    let mut r = mixed();
    let l = r.relayout();
    let t = l.table_box(1).unwrap();
    r.ed.click(&mut r.doc, [t.x + 5.0, t.rows[0].1 + 3.0], 1, false);
    assert_eq!((r.ed.anchor, r.ed.head), (at(1, 0), at(1, 0)));
    let o = &l.objects.iter().find(|o| o.node == 2).unwrap().rect;
    r.ed.click(&mut r.doc, [o[0] + 1.0, o[1] + 1.0], 1, false);
    assert_eq!(r.ed.head, at(2, 0));
    let covered: Vec<_> = l
        .rects(r.ed.anchor, r.ed.head)
        .into_iter()
        .map(|x| x.1)
        .collect();
    assert_eq!(covered, [*o]);
}

fn marked(text: &str, runs: &[(usize, Marks)]) -> Node {
    Node {
        marks: runs.to_vec(),
        ..node(0, Kind::Para, text)
    }
}

#[test]
fn typing_takes_the_marks_before_the_caret_but_a_link_or_code_does_not_continue_past_its_end() {
    let bold = Marks {
        bold: true,
        ..Marks::default()
    };
    let link = Marks { ..Marks::default() }.with(|e| e.link = Some("u".into()));
    let code = Marks {
        code: true,
        bold: true,
        ..Marks::default()
    };
    let none = Marks::default();
    let n = marked(
        "ab cd ef",
        &[
            (2, bold.clone()),
            (3, none.clone()),
            (2, link.clone()),
            (1, none.clone()),
        ],
    );
    assert_eq!(seed_marks(&n, 0), none, "nothing before the start");
    assert_eq!(
        (seed_marks(&n, 1), seed_marks(&n, 2)),
        (bold.clone(), bold.clone()),
        "bold continues, even at its end"
    );
    assert_eq!(
        (seed_marks(&n, 3), seed_marks(&n, 5)),
        (none.clone(), none.clone())
    );
    assert_eq!(seed_marks(&n, 6), link, "inside a link");
    assert_eq!(seed_marks(&n, 7), none, "after the link's last character");
    let c = marked("xy", &[(2, code.clone())]);
    assert_eq!(
        (seed_marks(&c, 1), seed_marks(&c, 2)),
        (
            code.clone(),
            Marks {
                bold: true,
                ..Marks::default()
            }
        ),
        "code ends with the run, bold stays"
    );
    // A node without marks (a heading's plain text, code) seeds none.
    assert_eq!(seed_marks(&marked("x", &[]), 1), none);
}

#[test]
fn moving_the_caret_reseeds_the_stored_marks() {
    let (mut doc, id) = new_page(&[(Kind::Para, "")]);
    let bold = Marks {
        bold: true,
        ..Marks::default()
    };
    doc.insert(id, at(0, 0), "ab", &bold).unwrap();
    doc.insert(id, at(0, 2), "cd", &Marks::default()).unwrap();
    doc.page_undo_boundary(id);
    let mut ed = PageEdit::new(&mut doc, id, Some(at(0, 2)));
    assert_eq!(ed.marks, bold);
    ed.move_to(&mut doc, Dir::Right, false);
    assert_eq!(ed.marks, Marks::default());
    ed.move_to(&mut doc, Dir::Left, false);
    ed.move_to(&mut doc, Dir::Left, false);
    assert_eq!(ed.marks, bold);
}

fn remote(doc: &mut Document, f: impl FnOnce(&mut Document)) {
    let mut other = Document::new();
    other.apply_snapshot(&doc.encode()).unwrap();
    f(&mut other);
    doc.apply_snapshot(&other.encode()).unwrap();
}

#[test]
fn the_selection_stays_on_its_nodes_when_someone_else_edits_the_page() {
    let (mut doc, id) = new_page(&[
        (Kind::Para, "one"),
        (Kind::Para, "two"),
        (Kind::Para, "three"),
    ]);
    let mut ed = PageEdit::new(&mut doc, id, Some(at(1, 2)));
    ed.select(&mut doc, at(0, 1), at(1, 2));
    remote(&mut doc, |d| {
        d.insert_node(id, 0, NodeData::plain(Kind::Para, "new"))
            .unwrap();
        d.insert_node(id, 0, NodeData::plain(Kind::Para, "newer"))
            .unwrap();
    });
    ed.sync(&doc);
    assert_eq!((ed.anchor, ed.head), (at(2, 1), at(3, 2)));
    // The caret's node shortened under it: the offset clamps to the text.
    remote(&mut doc, |d| {
        d.delete(id, at(3, 0), at(3, 2)).unwrap();
    });
    ed.sync(&doc);
    assert_eq!(ed.head, at(3, 1));
    // Its node deleted: the caret stays where the node was.
    remote(&mut doc, |d| {
        d.remove_node(id, 3).unwrap();
    });
    ed.sync(&doc);
    assert_eq!(ed.head.node, 3);
    assert_eq!(ed.text(&doc), "three");
}

#[test]
fn an_empty_page_gets_a_paragraph_for_the_caret() {
    let (mut doc, id) = new_page(&[]);
    let ed = PageEdit::new(&mut doc, id, None);
    assert_eq!(
        (doc.nodes(id).len(), doc.nodes(id)[0].kind.clone(), ed.head),
        (1, Kind::Para, at(0, 0))
    );
}
