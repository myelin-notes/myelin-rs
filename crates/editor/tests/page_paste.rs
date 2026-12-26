mod common;

use common::Rig;
use editor::blocks::page::input::{CellAt, Dir, Nested};
use gpui::{ClipboardEntry, ClipboardItem, ClipboardString};
use myelin_core::{
    doc::Document,
    node::{Kind, NodeData, OBJECT},
    table::Table,
};

fn clip(text: &str, html: &str) -> ClipboardItem {
    ClipboardItem {
        entries: vec![ClipboardEntry::String(ClipboardString {
            html: Some(html.into()),
            ..ClipboardString::new(text.into())
        })],
    }
}

/// 0 "top", 1 table, 2 "bottom".
fn rig(table: Table) -> Rig {
    let mut r = Rig::new(&[(Kind::Para, "top"), (Kind::Para, "bottom")]);
    r.doc
        .insert_node(r.id, 1, NodeData::new(Kind::Table(Box::new(table))))
        .unwrap();
    r.doc.page_undo_boundary(r.id);
    r.at(0, 3);
    r
}

fn texts(rows: &[&[&str]]) -> Table {
    let mut t = Table::blank(rows.len() - 1, rows[0].len());
    let own = |r: &[&str]| r.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    t.header = own(rows[0]);
    t.rows = rows[1..].iter().map(|r| own(r)).collect();
    t
}

fn table_at(d: &Document, r: &Rig, node: usize) -> Table {
    match &d.nodes(r.id)[node].kind {
        Kind::Table(t) => (**t).clone(),
        k => panic!("{k:?}"),
    }
}

fn table(r: &Rig) -> Table {
    table_at(&r.doc, r, 1)
}

fn grid(t: &Table) -> Vec<Vec<String>> {
    (0..t.row_count())
        .map(|r| {
            (0..t.columns.len())
                .map(|c| t.cell(r, c).unwrap_or_default().to_string())
                .collect()
        })
        .collect()
}

/// The page as saved bytes reopen it and as a replica that only got the update sees it.
fn copies(r: &mut Rig, f: impl FnOnce(&mut Rig)) -> [Document; 2] {
    let mut peer = Document::load(&r.doc.encode()).unwrap();
    let before = r.doc.session(Document::FORMAT).unwrap().state_vector();
    f(r);
    let update = r
        .doc
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&before);
    peer.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    [Document::load(&r.doc.encode()).unwrap(), peer]
}

#[test]
fn pasted_html_reaches_a_reload_and_a_replica_with_its_marks_spans_and_widths() {
    let html = "<p><b>bold</b> <a href='https://a.b'>link</a> <span style='color:#010203'>ink</span></p>\
        <table><tr><th colspan=2 data-colwidth='90,110'>h</th></tr>\
        <tr><td rowspan=2>a</td><td><s>b</s></td></tr><tr><td>c</td></tr></table>";
    let mut r = Rig::new(&[(Kind::Para, "")]);
    let copies = copies(&mut r, |r| {
        r.ed.paste_clipboard(&mut r.doc, &clip("bold link ink", html));
    });
    for d in std::iter::once(&r.doc).chain(&copies) {
        let nodes = d.nodes(r.id);
        let runs = nodes[0]
            .marks
            .iter()
            .map(|m| m.1.clone())
            .collect::<Vec<_>>();
        assert_eq!(nodes[0].text, "bold link ink");
        assert!(runs[0].bold);
        assert_eq!(runs[2].link(), Some("https://a.b"));
        let color = runs.last().unwrap().extra().color.unwrap();
        assert!(d.colors().contains(&(color, [1, 2, 3, 255])));
        let t = table_at(d, &r, 1);
        assert_eq!((t.span(0, 0), t.span(1, 0)), ([2, 1], [1, 2]));
        assert!(t.is_header(0, 0) && !t.is_header(1, 0));
        assert_eq!((t.width(2, 0), t.width(2, 1)), (None, Some(110)));
        assert_eq!((t.width(1, 0), t.width(0, 1)), (Some(90), Some(110)));
        assert!(t.data(1, 1).unwrap().runs[0].1.strike);
    }
}

#[test]
fn markdown_in_the_text_wins_over_html_and_html_over_plain_lines() {
    let paste = |text: &str, html: &str| {
        let mut r = Rig::new(&[(Kind::Para, "")]);
        r.ed.paste_clipboard(&mut r.doc, &clip(text, html));
        (r.kinds()[0].clone(), r.texts()[0].clone())
    };
    let html = "<h2>rich</h2>";
    assert_eq!(paste("# md", html), (Kind::Heading(1), "md".into()));
    assert_eq!(paste("plain", html), (Kind::Heading(2), "rich".into()));
    assert_eq!(paste("", html), (Kind::Heading(2), "rich".into()));
    assert_eq!(paste("plain", "<img src=x>"), (Kind::Para, "plain".into()));

    // An own copy is taken whole, whatever its text looks like.
    let mut r = Rig::new(&[(Kind::Para, "# not a heading")]);
    r.ed.select_all(&mut r.doc);
    let item = r.ed.selected(&r.doc).unwrap();
    let mut other = Rig::new(&[(Kind::Para, "")]);
    other.ed.paste_clipboard(&mut other.doc, &item);
    assert_eq!(other.texts(), ["# not a heading"]);

    // Code takes the text as it is.
    let code = Kind::Code {
        lang: "rs".into(),
        id: None,
    };
    let mut r = Rig::new(&[(code.clone(), "")]);
    r.ed.paste_clipboard(&mut r.doc, &clip("# md", html));
    assert_eq!((r.kinds(), r.texts()), (vec![code], vec!["# md".into()]));
}

#[test]
fn html_cells_pasted_in_a_table_grow_it_and_split_the_merged_cells_they_cross() {
    // "M" covers the lower two rows of the first two columns.
    let mut t = texts(&[&["a", "b", "c"], &["M", "", "f"], &["", "", "i"]]);
    t.data_mut(1, 0).span = [2, 2];
    let mut r = rig(t);
    r.ed.enter_cell(&mut r.doc, 1, 2, 2, CellAt::Start);
    let html = "<table><tr><td rowspan=2>x</td><td data-colwidth=70>y</td></tr><tr><td>z</td></tr></table>";
    let before = table(&r);
    let copies = copies(&mut r, |r| {
        r.ed.paste_clipboard(&mut r.doc, &clip("x y z", html));
        r.relayout();
    });
    for d in std::iter::once(&r.doc).chain(&copies) {
        let t = table_at(d, &r, 1);
        assert_eq!((t.row_count(), t.columns.len()), (4, 4));
        assert_eq!(
            grid(&t),
            [
                ["a", "b", "c", ""],
                ["M", "", "f", ""],
                ["", "", "x", "y"],
                ["", "", "", "z"]
            ]
        );
        assert_eq!((t.span(1, 0), t.span(2, 2)), ([2, 2], [1, 2]));
        // The header row grows as headers.
        assert!(t.is_header(0, 3) && !t.is_header(2, 3));
        assert_eq!(t.width(3, 3), Some(70));
    }
    r.undo();
    assert_eq!(table(&r), before, "one step");

    // From inside the merged cell's area the cut pieces stay as cells of their own.
    r.ed.enter_cell(&mut r.doc, 1, 0, 1, CellAt::Start);
    r.ed.paste_clipboard(
        &mut r.doc,
        &clip("", "<table><tr><td>1</td></tr><tr><td>2</td></tr></table>"),
    );
    let t = table(&r);
    assert_eq!(grid(&t)[..2], [["a", "1", "c"], ["M", "2", "f"]]);
    // Cut below the paste first, then beside it: what was under it stays one merged cell.
    assert_eq!(
        (t.span(1, 0), t.span(1, 1), t.span(2, 0)),
        ([1, 1], [1, 1], [2, 1])
    );
}

#[test]
fn own_merged_cells_keep_their_spans_and_fill_or_are_cut_to_a_selection() {
    let mut t = texts(&[&["a", "b", "c"], &["M", "", "f"], &["", "", "i"]]);
    t.data_mut(1, 0).span = [2, 2];
    let mut r = rig(t);
    r.ed.enter_cell(&mut r.doc, 1, 1, 0, CellAt::End);
    r.ed.move_to(&mut r.doc, Dir::Right, true);
    let merged = r.ed.selected(&r.doc).unwrap();

    r.ed.enter_cell(&mut r.doc, 1, 0, 1, CellAt::Start);
    let copies = copies(&mut r, |r| r.ed.paste_clipboard(&mut r.doc, &merged));
    for d in std::iter::once(&r.doc).chain(&copies) {
        let t = table_at(d, &r, 1);
        assert_eq!(t.span(0, 1), [2, 2]);
        assert_eq!(t.cell(0, 1), Some("M"));
    }

    // One cell's text goes to every selected cell.
    let mut r = rig(texts(&[&["a", "b"], &["c", "d"]]));
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::End);
    r.ed.move_to(&mut r.doc, Dir::Down, true);
    r.ed.paste_clipboard(&mut r.doc, &ClipboardItem::new_string("q".into()));
    assert_eq!(grid(&table(&r)), [["q", "b"], ["q", "d"]]);

    // A wider source is cut to the selection, its merged cell with it.
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::End);
    r.ed.move_to(&mut r.doc, Dir::Right, true);
    let wide = "<table><tr><td colspan=3>w</td></tr></table>";
    r.ed.paste_clipboard(&mut r.doc, &clip("", wide));
    let t = table(&r);
    assert_eq!(
        (t.row_count(), t.columns.len(), t.span(0, 0)),
        (2, 2, [2, 1])
    );
    assert_eq!(grid(&t), [["w", ""], ["q", "d"]]);
}

#[test]
fn a_table_too_large_to_grow_is_left_alone_and_a_large_one_pastes_quickly() {
    let cells = |n: usize, per: usize| {
        format!(
            "<table>{}</table>",
            format!("<tr>{}</tr>", "<td>x".repeat(per)).repeat(n)
        )
    };
    let mut r = rig(texts(&[&["a"]]));
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::Start);
    r.ed.paste_clipboard(&mut r.doc, &clip("", &cells(200, 60)));
    assert_eq!(table(&r).row_count(), 1);
    let started = std::time::Instant::now();
    r.ed.paste_clipboard(&mut r.doc, &clip("", &cells(100, 50)));
    assert_eq!((table(&r).row_count(), table(&r).columns.len()), (100, 50));
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
}

fn formula_cell() -> Table {
    let mut t = texts(&[&["", "z"]]);
    let data = t.data_mut(0, 0);
    data.objects = vec![(1, "x^2".into())];
    data.runs = vec![(2 + OBJECT.len_utf8(), Default::default())];
    t.header[0] = format!("a{OBJECT}b");
    t
}

fn open(r: &Rig) -> Option<Nested> {
    r.ed.nested(&r.doc)
}

#[test]
fn an_inline_formula_in_a_cell_opens_from_either_side_and_a_click_and_is_edited() {
    let mut r = rig(formula_cell());
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::Off(1));
    r.relayout();
    r.ed.move_to(&mut r.doc, Dir::Right, false);
    assert_eq!(open(&r).map(|n| n.text), Some("x^2".into()));
    r.ed.nested_exit(&mut r.doc);
    assert!(open(&r).is_none());
    r.ed.move_to(&mut r.doc, Dir::Left, false);
    assert!(open(&r).is_some());

    let laid = r.relayout();
    let [x, y, w, h] = laid.objects.iter().find(|o| o.at.is_some()).unwrap().rect;
    r.ed.enter_cell(&mut r.doc, 1, 0, 1, CellAt::Start);
    r.ed.click(&mut r.doc, [x + w / 2.0, y + h / 2.0], 1, false);
    assert_eq!(open(&r).map(|n| n.text), Some("x^2".into()));

    let copies = copies(&mut r, |r| r.ed.nested_replace(&mut r.doc, "y_1"));
    for d in std::iter::once(&r.doc).chain(&copies) {
        let t = table_at(d, &r, 1);
        assert_eq!(t.content(0, 0).objects, [(1, "y_1".to_string())]);
        assert_eq!(t.cell(0, 0), Some(format!("a{OBJECT}b").as_str()));
    }
    assert_eq!(open(&r).map(|n| n.text), Some("y_1".into()));
    r.undo();
    assert_eq!(table(&r).content(0, 0).objects[0].1, "x^2");

    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::Off(1));
    r.ed.move_to(&mut r.doc, Dir::Right, false);
    r.ed.nested_replace(&mut r.doc, "  ");
    assert!(open(&r).is_none());
    assert_eq!(table(&r).cell(0, 0), Some("ab"));
    assert!(table(&r).content(0, 0).objects.is_empty());
}
