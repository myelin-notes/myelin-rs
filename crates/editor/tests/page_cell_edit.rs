mod common;

use common::Rig;
use editor::blocks::page::{
    export::{Item, PT, sheets},
    input::{CellAt, Dir, NestKind, Unit},
    layout::{ObjKind, ShapeCache, layout_gaps, number_pages},
};
use editor::palette::Palette;
use myelin_core::{
    block::BlockKind,
    doc::{Document, ElementHandle},
    node::{Kind, NodeData},
    table::Table,
};

/// 0 "top", 1 a table with one empty column pair, 2 "bottom"; the caret is in its first cell.
fn rig(table: Table) -> Rig {
    let mut r = Rig::new(&[(Kind::Para, "top"), (Kind::Para, "bottom")]);
    r.doc
        .insert_node(r.id, 1, NodeData::new(Kind::Table(Box::new(table))))
        .unwrap();
    r.doc.page_undo_boundary(r.id);
    r.relayout();
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::End);
    r.relayout();
    r
}

fn empty() -> Rig {
    rig(Table::blank(1, 2))
}

fn table_of(doc: &Document, r: &Rig) -> Table {
    match &doc.nodes(r.id)[1].kind {
        Kind::Table(t) => (**t).clone(),
        k => panic!("{k:?}"),
    }
}

fn table(r: &Rig) -> Table {
    table_of(&r.doc, r)
}

fn blocks(r: &Rig) -> Vec<(Kind, String)> {
    let blocks = table(r).blocks(0, 0);
    blocks.into_iter().map(|b| (b.kind, b.text)).collect()
}

fn enter(r: &mut Rig) {
    r.ed.enter(&mut r.doc, false);
    r.relayout();
}

#[test]
fn inline_shortcuts_mark_cell_text_and_one_undo_gives_back_what_was_typed() {
    for (typed, text, bold, italic, code, strike) in [
        ("**ab**", "ab", true, false, false, false),
        ("*ab*", "ab", false, true, false, false),
        ("_ab_", "ab", false, true, false, false),
        ("`ab`", "ab", false, false, true, false),
        ("~~ab~~", "ab", false, false, false, true),
    ] {
        let mut r = empty();
        r.typ("x ");
        r.typ(typed);
        let content = table(&r).content(0, 0);
        assert_eq!(content.text, format!("x {text}"), "{typed}");
        let m = &content.runs()[1].1;
        assert_eq!(
            (m.bold, m.italic, m.code, m.strike),
            (bold, italic, code, strike),
            "{typed}"
        );
        r.typ("z");
        assert_eq!(
            table(&r).content(0, 0).runs().last().unwrap().1,
            Default::default(),
            "{typed}: typing after it is plain"
        );
        r.undo();
        r.undo();
        assert_eq!(table(&r).cell(0, 0), Some(format!("x {typed}").as_str()));
    }
    let mut r = empty();
    r.typ("a $x^2$");
    assert_eq!(table(&r).plain_text(0, 0), "a x^2");
    assert_eq!(table(&r).data(0, 0).unwrap().objects, [(2, "x^2".into())]);
    r.undo();
    assert_eq!(table(&r).cell(0, 0), Some("a $x^2$"));
}

#[test]
fn block_prefixes_retype_the_cell_block_they_start() {
    let task = |checked| Kind::Task { level: 0, checked };
    for (typed, kind) in [
        ("# ", Kind::Heading(1)),
        ("> ", Kind::Quote { callout: None }),
        ("- ", Kind::Bullet { level: 0 }),
        ("3. ", Kind::Ordered { level: 0, start: 3 }),
    ] {
        let mut r = empty();
        r.typ(typed);
        assert_eq!(blocks(&r), [(kind, String::new())], "{typed}");
        r.typ("t");
        r.undo();
        r.undo();
        assert_eq!(table(&r).cell(0, 0), Some(typed), "{typed}");
        assert_eq!(table(&r).data(0, 0), None);
    }
    let mut r = empty();
    r.typ("- [x] done");
    assert_eq!(blocks(&r), [(task(true), "done".into())]);

    // A later block of the cell is retyped on its own, and only at its start.
    let mut r = empty();
    r.ed.paste(&mut r.doc, "one\ntwo");
    r.relayout();
    r.typ(" - ");
    assert_eq!(blocks(&r)[1], (Kind::Para, "two - ".into()));
    r.ed.move_to(&mut r.doc, Dir::LineStart, false);
    r.typ("## ");
    assert_eq!(
        blocks(&r),
        [
            (Kind::Para, "one".into()),
            (Kind::Heading(2), "two - ".into())
        ]
    );
}

#[test]
fn enter_after_a_fence_or_dollars_makes_the_block_and_verbatim_blocks_take_no_shortcuts() {
    let mut r = empty();
    r.typ("```rs");
    enter(&mut r);
    assert_eq!(
        blocks(&r),
        [(
            Kind::Code {
                lang: "rs".into(),
                id: None
            },
            String::new()
        )]
    );
    r.typ("**a** ");
    assert_eq!(table(&r).cell(0, 0), Some("**a** "));
    r.undo();
    r.undo();
    assert_eq!(blocks(&r), [(Kind::Para, "```rs".into())]);

    for (typed, kind, nest) in [
        ("$$", Kind::Math, NestKind::Display),
        ("```mermaid", Kind::Mermaid, NestKind::Mermaid),
    ] {
        let mut r = empty();
        r.typ(typed);
        enter(&mut r);
        assert_eq!(blocks(&r), [(kind, String::new())]);
        assert_eq!(r.ed.nested(&r.doc).unwrap().kind, nest);
    }
}

#[test]
fn a_cell_link_is_edited_in_the_popover_as_one_undo() {
    let mut r = empty();
    r.typ("see this");
    r.ed.move_to(&mut r.doc, Dir::WordLeft, true);
    r.ed.link(&mut r.doc);
    let n = r.ed.nested(&r.doc).unwrap();
    assert_eq!((n.kind, n.text.as_str()), (NestKind::Link, ""));
    for url in ["h", "https://a.example"] {
        r.ed.nested_replace(&mut r.doc, url);
    }
    r.ed.nested_exit(&mut r.doc);
    r.relayout();
    let runs = table(&r).content(0, 0).runs();
    assert_eq!(
        (runs[1].0, runs[1].1.link()),
        (4, Some("https://a.example"))
    );
    assert!(r.ed.nested(&r.doc).is_none());
    assert_eq!(r.ed.cell_sel(), 8..8);
    assert_eq!(r.ed.link_here(&r.doc), None);
    r.undo();
    assert_eq!(table(&r).data(0, 0), None);
    assert_eq!(table(&r).cell(0, 0), Some("see this"));
}

/// A heading-less cell holding a task, and one holding a paragraph and a formula block.
fn mixed() -> Table {
    let mut t = Table::blank(1, 2);
    t.header = vec!["todo\nmore".into(), "p\nx^2".into()];
    let task = Kind::Task {
        level: 0,
        checked: false,
    };
    let d = t.data_mut(0, 0);
    (d.kind, d.breaks) = (Some(task.clone()), vec![(4, task)]);
    t.data_mut(0, 1).breaks = vec![(1, Kind::Math)];
    t
}

#[test]
fn clicking_a_checkbox_in_a_cell_ticks_that_block_and_leaves_the_caret() {
    let mut r = rig(mixed());
    r.ed.enter_cell(&mut r.doc, 1, 0, 1, CellAt::Start);
    let caret = r.ed.cell.clone();
    let laid = r.relayout();
    let second = &laid
        .cells
        .iter()
        .find(|c| c.line.span.start == 5)
        .unwrap()
        .line;
    let p = [second.pos[0] - 8.0, second.pos[1] + second.h / 2.0];
    assert!(!r.ed.click(&mut r.doc, p, 1, false));
    r.relayout();
    let checked = |r: &Rig| {
        table(r)
            .blocks(0, 0)
            .iter()
            .map(|b| matches!(b.kind, Kind::Task { checked: true, .. }))
            .collect::<Vec<_>>()
    };
    assert_eq!(checked(&r), [false, true]);
    assert_eq!(r.ed.cell, caret);
    r.undo();
    assert_eq!(checked(&r), [false, false]);
}

#[test]
fn a_formula_block_in_a_cell_is_a_picture_edited_in_the_popover() {
    let mut r = rig(mixed());
    let laid = r.relayout();
    let o = &laid.objects[0];
    assert!(matches!(&o.kind, ObjKind::Math { display: true, src } if src == "x^2"));
    let (_, [x, y, w, h]) = laid.table_box(1).unwrap().cell_box(0, 1).unwrap();
    assert!(o.rect[0] >= x && o.rect[0] + o.rect[2] <= x + w);
    assert!(o.rect[1] >= y && o.rect[1] + o.rect[3] <= y + h);

    let mid = [o.rect[0] + o.rect[2] / 2.0, o.rect[1] + o.rect[3] / 2.0];
    r.ed.click(&mut r.doc, mid, 1, false);
    let n = r.ed.nested(&r.doc).unwrap();
    assert_eq!((n.kind, n.text.as_str()), (NestKind::Display, "x^2"));
    r.doc.page_undo_boundary(r.id);
    r.ed.nested_replace(&mut r.doc, "x^2+y\n=1");
    assert_eq!(table(&r).cell(0, 1), Some("p\nx^2+y\n=1"));
    r.undo();
    assert_eq!(table(&r).cell(0, 1), Some("p\nx^2"));

    // Leaving a block that ends its cell gives the caret a paragraph to go to.
    r.ed.enter_cell(&mut r.doc, 1, 0, 1, CellAt::End);
    r.ed.nested_exit(&mut r.doc);
    r.relayout();
    assert_eq!(table(&r).blocks(0, 1).len(), 3);
    assert!(r.ed.nested(&r.doc).is_none());
    // Backspace there removes the empty paragraph; in a written one it steps into the formula.
    r.typ("q");
    r.ed.move_to(&mut r.doc, Dir::Left, false);
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!(table(&r).cell(0, 1), Some("p\nx^2\nq"));
    assert_eq!(r.ed.nested(&r.doc).map(|n| n.text), Some("x^2".into()));

    r.ed.nested_replace(&mut r.doc, "");
    r.ed.nested_delete(&mut r.doc);
    assert_eq!(table(&r).blocks(0, 1)[1].kind, Kind::Para);
}

#[test]
fn pasted_blocks_keep_their_kind_at_a_block_start_and_join_the_text_inside_it() {
    let item = {
        let mut src = empty();
        src.typ("- a");
        src.ed.enter_cell(&mut src.doc, 1, 0, 0, CellAt::Start);
        src.ed.move_to(&mut src.doc, Dir::LineEnd, true);
        src.ed.selected(&src.doc).unwrap()
    };
    // Mid-block the pasted text takes the kind it lands in; the tail stays joined to it.
    let mut r = empty();
    r.typ("# head");
    r.ed.move_to(&mut r.doc, Dir::Left, false);
    r.ed.paste_clipboard(&mut r.doc, &item);
    assert_eq!(blocks(&r), [(Kind::Heading(1), "heaad".into())]);
    // At its start the pasted block stays what it was.
    let mut r = empty();
    r.typ("tail");
    r.ed.move_to(&mut r.doc, Dir::LineStart, false);
    r.ed.paste_clipboard(&mut r.doc, &item);
    assert_eq!(blocks(&r), [(Kind::Bullet { level: 0 }, "atail".into())]);
    r.undo();
    assert_eq!(table(&r).cell(0, 0), Some("tail"));
}

#[test]
fn a_locked_page_refuses_every_cell_edit() {
    let mut r = rig(mixed());
    let laid = r.relayout();
    let task = &laid.cells[0].line;
    let tick = [task.pos[0] - 8.0, task.pos[1] + task.h / 2.0];
    assert!(r.doc.set_locked(&ElementHandle::Block(r.id), true));
    let before = r.doc.encode();
    r.ed.click(&mut r.doc, tick, 1, false);
    r.ed.enter_cell(&mut r.doc, 1, 1, 0, CellAt::Start);
    r.typ("**a** - $x$ ");
    enter(&mut r);
    r.ed.paste(&mut r.doc, "a\nb");
    r.ed.enter_cell(&mut r.doc, 1, 0, 1, CellAt::End);
    r.ed.nested_replace(&mut r.doc, "z");
    r.ed.nested_exit(&mut r.doc);
    r.ed.enter_cell(&mut r.doc, 1, 0, 1, CellAt::End);
    r.ed.nested_delete(&mut r.doc);
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::Start);
    r.ed.move_to(&mut r.doc, Dir::LineEnd, true);
    r.ed.link(&mut r.doc);
    r.ed.nested_replace(&mut r.doc, "https://a.example");
    assert_eq!(r.doc.encode(), before);
}

#[test]
fn what_cells_were_given_is_read_back_from_the_saved_bytes() {
    let mut r = rig(mixed());
    r.ed.enter_cell(&mut r.doc, 1, 1, 0, CellAt::Start);
    r.typ("- [ ] **b** `c` $d$");
    r.ed.enter_cell(&mut r.doc, 1, 1, 1, CellAt::Start);
    r.typ("$$");
    enter(&mut r);
    r.ed.nested_replace(&mut r.doc, "e=1");
    let loaded = Document::load(&r.doc.encode()).unwrap();
    assert!(matches!(
        loaded.find_block(r.id).unwrap().1.kind,
        BlockKind::Page(_)
    ));
    assert_eq!(table_of(&loaded, &r), table(&r));
    let t = table_of(&loaded, &r);
    assert_eq!(t.plain_text(1, 0), "b c d");
    assert_eq!(
        (t.cell(1, 1), &t.blocks(1, 1)[0].kind),
        (Some("e=1"), &Kind::Math)
    );
}

#[test]
fn merged_cells_and_their_formula_blocks_reach_the_exported_sheets() {
    let mut t = Table::blank(1, 2);
    t.header = vec!["wide\nx^2".into(), String::new()];
    t.rows = vec![vec!["left".into(), "right".into()]];
    let d = t.data_mut(0, 0);
    (d.span, d.breaks) = ([2, 1], vec![(4, Kind::Math)]);
    let r = rig(t);
    let g = common::G;
    let mut laid = layout_gaps(
        r.doc.nodes(r.id),
        &g,
        &[],
        &common::Mono,
        &mut ShapeCache::default(),
    );
    number_pages(&mut laid, &g, &common::Mono);
    let tb = laid.table_box(1).unwrap();
    assert_eq!(tb.merged, [[0, 0, 2, 1]]);
    let edge = (tb.x + tb.edges[1]) * PT;
    let out = sheets(&laid, &g, &[], &[], &Palette::default(), &common::Mono);
    let items = &out[0].items;
    assert!(
        items
            .iter()
            .any(|i| matches!(i, Item::Text { text, .. } if text == "wide"))
    );
    assert!(items.iter().any(
        |i| matches!(i, Item::Picture { kind: ObjKind::Math { src, .. }, .. } if src == "x^2")
    ));
    let row0 = tb.rows[0];
    let crossing = items.iter().any(|i| {
        matches!(i, Item::Rect { rect, .. }
            if (rect[0] - edge).abs() < 0.1 && rect[1] < (row0.1 + 1.0) * PT)
    });
    assert!(!crossing, "no border runs through the merged cell");
}

#[test]
fn the_caret_and_the_popover_stay_in_their_cell_when_rows_and_columns_come_and_go() {
    let mut r = rig(Table::blank(3, 2));
    r.ed.enter_cell(&mut r.doc, 1, 1, 0, CellAt::End);
    r.typ("mine");
    let mut peer = Document::load(&r.doc.encode()).unwrap();
    let mut remote = |r: &mut Rig, edit: &dyn Fn(&mut Document)| {
        let seen = r.doc.session(Document::FORMAT).unwrap().state_vector();
        let back = peer.session(Document::FORMAT).unwrap().state_vector();
        let up = r.doc.session(Document::FORMAT).unwrap();
        let up = up.update_since(&back);
        peer.session(Document::FORMAT)
            .unwrap()
            .apply_update(&up)
            .unwrap();
        edit(&mut peer);
        let down = peer.session(Document::FORMAT).unwrap().update_since(&seen);
        r.doc
            .session(Document::FORMAT)
            .unwrap()
            .apply_update(&down)
            .unwrap();
        r.ed.sync(&r.doc);
        r.relayout();
    };
    let id = r.id;
    remote(&mut r, &|d| {
        d.table_add_row(id, 1, 1).unwrap();
        d.table_add_col(id, 1, 0).unwrap();
    });
    r.typ("!");
    assert_eq!(table(&r).cell(2, 1), Some("mine!"));
    assert_eq!(table(&r).cell(1, 0), Some(""));

    // The open link popover's cell is deleted: its address goes nowhere.
    r.ed.cell.as_mut().unwrap().anchor = 0;
    r.ed.link(&mut r.doc);
    assert!(r.ed.nested(&r.doc).is_some());
    remote(&mut r, &|d| {
        d.table_remove_row(id, 1, 2).unwrap();
    });
    assert!(r.ed.nested(&r.doc).is_none());
}
