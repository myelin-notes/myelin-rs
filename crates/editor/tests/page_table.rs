mod common;

use common::layout;
use std::sync::Arc;

use editor::blocks::page::{
    input::{CellAt, Dir, PageEdit, TableCmd, page},
    layout::{Geometry, Glyph, Laid, ShapeCache, ShapedLine, ShapedRun, Shaper},
    markdown::{Style, parse, parse_live},
};
use myelin_core::{
    block::{BlockId, BlockKind, Page, Preset},
    doc::Document,
    table::Table,
};

struct Fake;

impl Shaper for Fake {
    fn shape(&self, text: &str, _: &[(usize, Style)], size: f32, line_h: f32, width: f32) -> Vec<ShapedLine> {
        let cw = size / 2.0;
        let per = ((width / cw) as usize).max(1);
        let mut lines = Vec::new();
        let mut start = 0;
        while start < text.len() {
            let end = (start + per).min(text.len());
            let glyphs = (0..end - start).map(|i| Glyph { id: 1, pos: [i as f32 * cw, line_h * 0.8] }).collect();
            let stops = (start..=end).map(|i| (i, (i - start) as f32 * cw)).collect();
            lines.push(ShapedLine { text: start..end, width: (end - start) as f32 * cw, runs: vec![ShapedRun { font: 0, style: Style::default(), text: start..end, glyphs }], stops });
            start = end;
        }
        lines
    }
}

const G: Geometry = Geometry { width: 200.0, page_h: 200.0, margin: 20.0, continuous: false };

fn table(rows: &[&[&str]]) -> Table {
    let row = |r: &&[&str]| r.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    Table { columns: (0..rows[0].len()).map(|i| i.to_string()).collect(), align: vec![Default::default(); rows[0].len()], header: row(&rows[0]), rows: rows[1..].iter().map(row).collect() }
}

#[test]
fn columns_split_the_width_and_rows_never_straddle_pages() {
    let src = format!("{}", myelin_core::table::EMBED);
    let t = table(&[&["a", "b"], &["1", "2"], &["3", "4"], &["5", "6"], &["7", "8"], &["9", "0"]]);
    let l = layout(parse(&src), &[t], &G, &Fake, &mut ShapeCache::default());
    let tb = &l.tables[0];
    assert_eq!((tb.x, tb.w, tb.cols), (20.0, 160.0, 2));
    let x = |c: usize| l.cells.iter().find(|c2| c2.cell.row == 1 && c2.cell.col == c).unwrap().line.pos[0];
    assert_eq!((x(0), x(1)), (20.0 + 16.0, 20.0 + 80.0 + 16.0));
    // 51 high rows, 3 per 160 tall page.
    let bands: Vec<u32> = tb.rows.iter().map(|r| r.0).collect();
    assert_eq!(bands, [0, 0, 0, 1, 1, 1]);
    assert!(tb.rows.iter().all(|&(b, y, h)| y + h <= b as f32 * 240.0 + 20.0 + 160.0 + 0.01));
    assert_eq!(l.pages, 2);
}

#[test]
fn wrapped_cell_text_grows_the_row_and_alignment_shifts_lines() {
    let mut t = table(&[&["h", "h"], &["abcdefghijkl", "x"]]);
    t.align[1] = myelin_core::table::Align::Right;
    let l = layout(parse("\u{1}"), &[t], &G, &Fake, &mut ShapeCache::default());
    assert_eq!(l.tables[0].rows[1].2, 2.0 * 26.0 + 25.0);
    let x = l.cells.iter().find(|c| c.cell.row == 1 && c.cell.col == 1).unwrap();
    assert_eq!(x.line.pos[0], 20.0 + 80.0 + 16.0 + (48.0 - 8.0));
}

struct Rig {
    doc: Document,
    id: BlockId,
    ed: PageEdit,
    cache: ShapeCache,
}

impl Rig {
    fn new(text: &str, at: usize) -> Self {
        let mut doc = Document::new();
        let l = doc.add_layer();
        let id = doc.add_block(l, [0.0; 4], BlockKind::Page(Page { text: text.into(), ..Page::preset(Preset::A4) })).unwrap();
        let ed = PageEdit::new(&doc, id, Some(at));
        let mut r = Rig { doc, id, ed, cache: ShapeCache::default() };
        r.relayout();
        r
    }

    fn relayout(&mut self) -> Arc<Laid> {
        self.ed.sync(&self.doc);
        let p = page(&self.doc, self.id).unwrap();
        let l = Arc::new(layout(parse_live(&p.text, self.ed.anchor, self.ed.head), &p.tables, &G, &Fake, &mut self.cache));
        self.ed.laid = Some(l.clone());
        l
    }

    fn mv(&mut self, d: Dir) {
        self.ed.move_to(&mut self.doc, d, false);
        self.relayout();
    }

    fn type_(&mut self, s: &str) {
        self.ed.insert(&mut self.doc, None, s);
        self.relayout();
    }

    fn tab(&mut self, back: bool) {
        self.ed.tab(&mut self.doc, back);
        self.relayout();
    }

    fn at(&self) -> Option<(usize, usize, usize)> {
        self.ed.cell.as_ref().map(|c| (c.row, c.col, c.head))
    }

    fn t(&self) -> Table {
        page(&self.doc, self.id).unwrap().tables[0].clone()
    }
}

/// "top", a table (2 columns, header + 1 row), "bottom".
fn rig() -> Rig {
    let mut r = Rig::new("top\n\nbottom", 3);
    let off = r.doc.insert_page_table(r.id, 4..4, 1, 2).unwrap();
    r.ed = PageEdit::new(&r.doc, r.id, Some(0));
    r.relayout();
    assert!(r.ed.enter_cell(&mut r.doc, off, 0, 0, CellAt::Start));
    r.relayout();
    r
}

#[test]
fn typing_edits_the_cell_text_and_tab_walks_the_cells_adding_a_row_at_the_end() {
    let mut r = rig();
    r.type_("ab");
    r.tab(false);
    r.type_("cd");
    assert_eq!(r.at(), Some((0, 1, 2)));
    r.tab(false);
    r.type_("e");
    r.tab(false);
    assert_eq!(r.at(), Some((1, 1, 0)));
    r.tab(false);
    assert_eq!(r.at(), Some((2, 0, 0)), "tab in the last cell adds a row");
    assert_eq!(r.t().rows.len(), 2);
    r.tab(true);
    assert_eq!(r.at(), Some((1, 1, 0)));
    r.ed.enter(&mut r.doc, false);
    assert_eq!(r.at(), Some((2, 1, 0)), "enter goes down");
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.t().rows.len(), r.at().map(|a| (a.0, a.1))), (3, Some((3, 1))), "enter on the last row adds one");
    assert_eq!((r.t().header, r.t().rows[0].clone()), (vec!["ab".into(), "cd".into()], vec!["e".into(), String::new()]));
    assert!(page(&r.doc, r.id).unwrap().text.starts_with("top"));
}

#[test]
fn arrows_cross_cells_and_leave_the_table_at_its_edges() {
    let mut r = rig();
    r.type_("ab");
    r.mv(Dir::Right);
    assert_eq!(r.at(), Some((0, 1, 0)));
    r.mv(Dir::Left);
    assert_eq!(r.at(), Some((0, 0, 2)), "left from a cell start lands at the end of the previous cell");
    r.mv(Dir::Down);
    assert_eq!(r.at().map(|a| a.0), Some(1));
    r.mv(Dir::Up);
    r.mv(Dir::Up);
    assert!(r.ed.cell.is_none());
    assert_eq!(r.ed.head, 3, "above the table: the end of the line before it");
    r.mv(Dir::Down);
    assert_eq!(r.at().map(|a| (a.0, a.1)), Some((0, 0)), "down from the paragraph above enters the header");
    r.mv(Dir::Down);
    r.mv(Dir::Down);
    assert!(r.ed.cell.is_none());
    let p = page(&r.doc, r.id).unwrap();
    assert_eq!(&p.text[r.ed.head..], "bottom");
    r.mv(Dir::Left);
    assert_eq!(r.at().map(|a| (a.0, a.1)), Some((1, 1)), "left from the next line enters the last cell");
}

#[test]
fn undo_reverts_cell_edits_and_copy_yields_gfm() {
    let mut r = rig();
    r.type_("hi");
    r.tab(false);
    r.ed.undo(&mut r.doc, false);
    assert_eq!(r.t().header, ["", ""]);
    r.ed.undo(&mut r.doc, true);
    assert_eq!(r.t().header[0], "hi");
    r.ed.select_all(&mut r.doc);
    let md = r.ed.selected(&r.doc);
    assert_eq!(md, "top\n\n| hi |  |\n| --- | --- |\n|  |  |\n\nbottom");
}

#[test]
fn pasting_gfm_makes_a_table_and_commands_restructure_it() {
    let mut r = Rig::new("x", 1);
    r.ed.paste(&mut r.doc, "\n\n| a | b |\n|:-:|---|\n| 1 | 2 |\n");
    r.relayout();
    assert_eq!(r.t().header, ["a", "b"]);
    assert_eq!(r.t().align[0], myelin_core::table::Align::Center);
    let off = page(&r.doc, r.id).unwrap().table_offset(0).unwrap();
    r.ed.enter_cell(&mut r.doc, off, 1, 1, CellAt::End);
    r.ed.table_cmd(&mut r.doc, TableCmd::AddCol { right: true });
    r.ed.table_cmd(&mut r.doc, TableCmd::RemoveRow);
    assert_eq!((r.t().columns.len(), r.t().rows.len()), (3, 0));
    r.ed.table_cmd(&mut r.doc, TableCmd::RemoveRow);
    assert!(page(&r.doc, r.id).unwrap().tables.is_empty() && r.ed.cell.is_none());
}

#[test]
fn a_remote_edit_before_the_table_keeps_the_caret_in_its_cell() {
    let mut r = rig();
    r.type_("ab");
    let mut b = Document::new();
    b.apply_update(&r.doc.encode()).unwrap();
    b.edit_page_text(r.id, 0..0, ">>> ");
    r.doc.apply_update(&b.encode()).unwrap();
    r.relayout();
    let off = page(&r.doc, r.id).unwrap().table_offset(0).unwrap();
    assert_eq!((r.ed.cell.as_ref().map(|c| c.off), r.at().map(|a| a.2)), (Some(off), Some(2)));
    r.type_("!");
    assert_eq!(r.t().header[0], "ab!");
}
