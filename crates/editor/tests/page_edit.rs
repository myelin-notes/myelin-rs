use std::sync::Arc;

use editor::blocks::page::{
    input::{Dir, PageEdit, Unit, block_at},
    keys::{self, Change, Mark, enter, heading, link, tab, toggle},
    layout::{Geometry, Glyph, Laid, ShapeCache, ShapedLine, ShapedRun, Shaper, layout},
    markdown::{Role, Style, parse_live},
    slash,
    syntax::{self, Kind, prefix},
};
use myelin_core::{
    block::{BlockId, BlockKind, Page, Preset},
    doc::Document,
};

fn apply(src: &str, c: &Change) -> String {
    let mut s = src.to_owned();
    for (r, with) in c.edits.iter().rev() {
        s.replace_range(r.clone(), with);
    }
    s
}

/// Applies `c` and marks the selection with `|` (or `[` `]` when it spans text).
fn show(src: &str, c: &Change) -> String {
    let mut s = apply(src, c);
    let (a, b) = (c.sel.0.min(c.sel.1), c.sel.0.max(c.sel.1));
    if a == b {
        s.insert(a, '|');
    } else {
        s.insert(b, ']');
        s.insert(a, '[');
    }
    s
}

fn caret(s: &str) -> (String, usize) {
    let i = s.find('|').unwrap();
    (s.replacen('|', "", 1), i)
}

fn run_enter(s: &str) -> String {
    let (src, at) = caret(s);
    show(&src, &enter(&src, at..at, false))
}

#[test]
fn enter_continues_lists_quotes_and_leaves_on_an_empty_item() {
    assert_eq!(run_enter("- a|"), "- a\n- |");
    assert_eq!(run_enter("  * a|"), "  * a\n  * |");
    assert_eq!(run_enter("9. a|"), "9. a\n10. |");
    assert_eq!(run_enter("- [x] done|"), "- [x] done\n- [ ] |");
    assert_eq!(run_enter("- a|b"), "- a\n- |b");
    assert_eq!(run_enter("> a|"), "> a\n>\n> |");
    // A quote holds one line of text: what follows its bar is content, not a list.
    assert_eq!(run_enter("> - a|"), "> - a\n>\n> |");
    assert_eq!(run_enter("x\n- |"), "x\n\n|");
    assert_eq!(run_enter("- a\n\n- |"), "- a\n\n|");
    assert_eq!(run_enter("> |"), "|");
    assert_eq!(run_enter("plain|"), "plain\n\n|");
    assert_eq!(run_enter("# Head|"), "# Head\n\n|");
    assert_eq!(run_enter("|- a"), "\n\n|- a");
    assert_eq!(run_enter("```\n  code|\n```"), "```\n  code\n  |\n```");
    assert_eq!(run_enter("$$\nx|\n$$"), "$$\nx\n|\n$$");
    assert_eq!(run_enter("```\n- a|\n```"), "```\n- a\n|\n```");
}

fn run_tab(s: &str, outdent: bool) -> Option<String> {
    let (src, at) = caret(s);
    tab(&src, at..at, outdent).map(|c| show(&src, &c))
}

#[test]
fn tab_indents_and_outdents_list_items_only() {
    assert_eq!(run_tab("- a|", false).unwrap(), "  - a|");
    assert_eq!(run_tab("> 1. a|", false), None);
    assert_eq!(run_tab("    - a|", true).unwrap(), "  - a|");
    assert_eq!(run_tab(" - a|", true).unwrap(), "- a|");
    assert_eq!(run_tab("- a|", true), None);
    assert_eq!(run_tab("plain|", false), None);
    assert_eq!(run_tab("```\n- a|\n```", false).unwrap(), "```\n- a  |\n```");
    let src = "- a\n- b\n- c";
    let c = tab(src, 2..6, false).unwrap();
    assert_eq!(apply(src, &c), "  - a\n  - b\n- c");
    let max = "        - a";
    assert_eq!(tab(max, 9..9, false), None);
}

#[test]
fn backspace_after_a_marker_removes_the_marker() {
    let run = |s: &str| {
        let (src, at) = caret(s);
        keys::backspace(&src, at).map(|c| show(&src, &c))
    };
    assert_eq!(run("- |a").unwrap(), "|a");
    assert_eq!(run("  1. |a").unwrap(), "|a");
    assert_eq!(run("- [ ] |a").unwrap(), "|a");
    assert_eq!(run("## |x").unwrap(), "|x");
    assert_eq!(run("> |x").unwrap(), "|x");
    assert_eq!(run("> > |x"), None);
    // The later line of a quote or callout joins the one above; the first line only loses its bar.
    assert_eq!(run("> a\n> |b").unwrap(), "> a|b");
    assert_eq!(run("> [!note] T\n> |body").unwrap(), "> [!note] T|body");
    assert_eq!(run("> a\n> |").unwrap(), "> a|");
    assert_eq!(run("> a\n\n> |b").unwrap(), "> a\n\n|b");
    assert_eq!(run("- a\n> |b").unwrap(), "- a\n|b");
    // Nothing inside a fence is a block marker.
    assert_eq!(run("```\n- |a\n```"), None);
    assert_eq!(run("```\n## |a\n```"), None);
    assert_eq!(run("$$\n> |a\n$$"), None);
    assert_eq!(run("-| a"), None);
    assert_eq!(run("plain|"), None);
    assert_eq!(run("a #|"), None);
}

#[test]
fn a_prefix_is_one_flat_block_syntax_whatever_follows_it() {
    let k = |l: &str| {
        let p = prefix(l);
        (p.kind, p.len, p.level, p.number, p.checked)
    };
    assert_eq!(k("> - a"), (Kind::Quote, 2, 0, 0, false));
    assert_eq!(k(">> a"), (Kind::Quote, 1, 0, 0, false));
    assert_eq!(k("   >a"), (Kind::Quote, 4, 0, 0, false));
    assert_eq!(k("      - [X] a"), (Kind::Task, 12, 3, 0, true));
    assert_eq!(k("12) a"), (Kind::Ordered, 4, 0, 12, false));
    assert_eq!(k("## a"), (Kind::Heading, 3, 2, 0, false));
    assert_eq!(k("                    - a").2, 4);
    for plain in ["    > a", "1234567890. a", " # a", "#a", "-a", "-", "####### a", "a - b"] {
        assert_eq!(prefix(plain).kind, Kind::Plain, "{plain:?}");
    }
    assert_eq!(prefix("- [ ]x").kind, Kind::Bullet);
}

#[test]
fn typing_a_block_prefix_leaves_an_empty_block_with_the_caret_in_it() {
    for typed in ["# ", "> ", "- ", "1. ", "- [ ] ", "> [!note] "] {
        let mut r = Rig::new("", 0);
        r.type_(typed);
        let l = r.relayout();
        assert_eq!((l.paras.len(), l.lines.len()), (1, 1), "{typed:?}");
        let c = l.caret(r.ed.head, false).unwrap();
        assert_eq!((c.line, c.h), (0, l.paras[0].line_h), "{typed:?}");
        r.type_("x");
        let l = r.relayout();
        assert!(l.paras.len() == 1 && l.paras[0].text.ends_with('x'), "{typed:?}");
    }
    let mut r = Rig::new("", 0);
    r.type_("# ");
    assert_eq!(r.relayout().paras[0].role, Role::Heading(1));
}

fn at_caret(r: &Rig) -> String {
    let mut s = r.text();
    s.insert(r.ed.head, '|');
    s
}

fn go(s: &str, d: Dir) -> String {
    let (src, at) = caret(s);
    let mut r = Rig::new(&src, at);
    r.mv(d, false);
    at_caret(&r)
}

fn del(s: &str, back: bool, unit: Unit) -> String {
    let (src, at) = caret(s);
    let mut r = Rig::new(&src, at);
    r.ed.delete(&mut r.doc, back, unit);
    r.relayout();
    at_caret(&r)
}

#[test]
fn a_hidden_prefix_is_part_of_the_block_boundary_for_arrows_and_words() {
    let cases = [
        ("- a|\n- b", Dir::Right, "- a\n- |b"),
        ("- a\n- |b", Dir::Left, "- a|\n- b"),
        ("a\n\n## |b", Dir::Left, "a|\n\n## b"),
        ("a|\n\n## b", Dir::Right, "a\n\n## |b"),
        ("x|\n1. y", Dir::Right, "x\n1. |y"),
        ("x\n1. |y", Dir::Left, "x|\n1. y"),
        ("- [ ] a|\n> b", Dir::Right, "- [ ] a\n> |b"),
        ("> b\n- [x] |a", Dir::Left, "> b|\n- [x] a"),
        ("> [!note] T|\n> body", Dir::Right, "> [!note] T\n> |body"),
        ("> [!note] T\n> |body", Dir::Left, "> [!note] T|\n> body"),
        ("## |T", Dir::Left, "## |T"),
        ("# T|", Dir::DocStart, "# |T"),
        ("1. |a", Dir::WordLeft, "1. |a"),
        ("x\n\n1. |a", Dir::WordLeft, "x|\n\n1. a"),
        ("a|\n1. b", Dir::WordRight, "a\n1. |b"),
        ("```\n- a|\n```", Dir::Right, "```\n- a\n|```"),
        ("```\n- |a\n```", Dir::Left, "```\n-| a\n```"),
        ("```\nc\n```|\n- b", Dir::Right, "```\nc\n```\n- |b"),
        ("$$\nx|\n$$\n\n# h", Dir::Right, "$$\nx\n|$$\n\n# h"),
    ];
    for (from, dir, to) in cases {
        assert_eq!(go(from, dir), to, "{from:?} {dir:?}");
    }
    // Up on the first line goes to the start of the text, not into the prefix.
    assert_eq!(go("# T|", Dir::Up), "# |T");
    assert_eq!(go("a\n\n- b|", Dir::LineStart), "a\n\n- |b");
}

#[test]
fn deleting_across_a_block_boundary_takes_the_hidden_prefix_of_the_block_it_pulls_in() {
    use Unit::{Grapheme as G, Line, Word};
    let cases = [
        ("- a|\n- b", false, G, "- a|b"),
        ("x|\n\n## y", false, G, "x|y"),
        ("> a|\n> b", false, G, "> a|b"),
        ("x\n\n|y", true, G, "x|y"),
        ("- x\n\n|y", true, G, "- x|y"),
        ("> x\n\n|y", true, G, "> x|y"),
        ("- a\n|b", true, G, "- a|b"),
        // At the start of a block's text Backspace clears its formatting.
        ("- a\n- |b", true, G, "- a\n|b"),
        ("x\n\n## |y", true, G, "x\n\n|y"),
        ("x\n\n> |a", true, G, "x\n\n|a"),
        // But a later line of a quote joins the line above.
        ("> a\n> |b", true, G, "> a|b"),
        ("> [!note] T\n> |body", true, G, "> [!note] T|body"),
        ("> a\n> |", true, G, "> a|"),
        // Word deletes end where the arrows would.
        ("- a\n- |b", true, Word, "- |b"),
        ("x\n\n1. |a", true, Word, "x|a"),
        ("a|\n1. b", false, Word, "a|b"),
        ("1. |a", true, Word, "1. |a"),
        ("- ab|", true, Line, "- |"),
        ("- |ab", false, Line, "- |"),
        // Code and math lines have no prefix to protect or take.
        ("```\n- |a\n```", true, G, "```\n-|a\n```"),
        ("```\n## |a\n```", true, G, "```\n##|a\n```"),
        ("```\n- a|\n- b\n```", false, G, "```\n- a|- b\n```"),
        ("$$\n- a|\n- b\n$$", false, G, "$$\n- a|- b\n$$"),
    ];
    for (from, back, unit, to) in cases {
        assert_eq!(del(from, back, unit), to, "{from:?} back={back} {unit:?}");
    }
}

#[test]
fn a_collapsed_caret_never_rests_in_a_hidden_prefix_but_ranges_keep_their_ends() {
    let mut r = Rig::new("- a\n\n> b", 0);
    assert_eq!(r.ed.head, 2, "a caret placed in the prefix goes to the text");
    r.ed.select(&mut r.doc, 0, 4);
    assert_eq!(r.ed.sel(), 0..4);
    r.ed.select(&mut r.doc, 5, 5);
    assert_eq!(r.ed.head, 7);

    // An edit that leaves the caret at the start of a block, and a remote edit that turns its line into one.
    let mut r = Rig::new("z\n- a", 0);
    r.ed.select(&mut r.doc, 0, 2);
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!((r.text().as_str(), r.ed.head), ("- a", 2));
    let mut r = Rig::new("x", 0);
    let mut other = Document::new();
    other.apply_update(&r.doc.encode()).unwrap();
    other.edit_page_text(r.id, 0..0, "## ");
    r.doc.apply_update(&other.encode()).unwrap();
    r.relayout();
    assert_eq!((r.text().as_str(), r.ed.head), ("## x", 3));
}

#[test]
fn no_key_leaves_a_collapsed_caret_inside_a_hidden_prefix() {
    let src = "# Head\n\npara\n- a\n  - b\n1. c\n- [ ] d\n> q1\n> q2\n\n> [!note] T\n> body\n> \n\n```\n- x\n# y\n```\n$$\n- z\n$$\n\ntail\n";
    let rests = |r: &Rig| {
        let t = r.text();
        let row = syntax::row_at(&t, r.ed.head);
        r.ed.head >= row.at.start + row.pre.len
    };
    let offsets: Vec<_> = (0..=src.len()).filter(|o| src.is_char_boundary(*o)).collect();
    let mut hidden = 0;
    let mut r = Rig::new(src, 0);
    for &o in &offsets {
        hidden += usize::from(syntax::row_at(src, o).pre.len > 0);
        for dir in [Dir::Left, Dir::Right, Dir::WordLeft, Dir::WordRight, Dir::Up, Dir::Down, Dir::PageUp, Dir::PageDown, Dir::LineStart, Dir::LineEnd, Dir::DocStart, Dir::DocEnd] {
            r.ed.select(&mut r.doc, o, o);
            r.relayout();
            r.mv(dir, false);
            assert!(rests(&r), "{dir:?} from {o}: head {}", r.ed.head);
            r.ed.select(&mut r.doc, o, o);
            r.mv(dir, true);
            assert!(rests(&r), "extending {dir:?} from {o}: head {}", r.ed.head);
        }
        for (back, unit) in [(true, Unit::Grapheme), (false, Unit::Grapheme), (true, Unit::Word), (false, Unit::Word), (true, Unit::Line), (false, Unit::Line)] {
            let mut d = Rig::new(src, o);
            d.ed.delete(&mut d.doc, back, unit);
            assert!(rests(&d), "delete back={back} {unit:?} at {o}");
        }
    }
    assert!(hidden > 20, "the document has prefixes to test");
}


#[test]
fn toggling_marks_wraps_unwraps_and_keeps_bold_and_italic_apart() {
    let t = |src: &str, a: usize, b: usize, m: Mark| show(src, &toggle(src, a..b, m));
    assert_eq!(t("a word b", 2, 6, Mark::Bold), "a **[word]** b");
    assert_eq!(t("a **word** b", 4, 8, Mark::Bold), "a [word] b");
    assert_eq!(t("a **word** b", 4, 8, Mark::Italic), "a ***[word]*** b");
    assert_eq!(t("a ***word*** b", 5, 9, Mark::Bold), "a *[word]* b");
    assert_eq!(t("a ***word*** b", 5, 9, Mark::Italic), "a **[word]** b");
    assert_eq!(t("a `x` b", 3, 4, Mark::Code), "a [x] b");
    assert_eq!(t("a ~~x~~ b", 2, 7, Mark::Strike), "a [x] b");
    assert_eq!(t("ab", 1, 1, Mark::Bold), "a**|**b");
    assert_eq!(t("a****b", 3, 3, Mark::Bold), "a|b");
    assert_eq!(t("é ü", 0, 2, Mark::Italic), "*[é]* ü");
}

#[test]
fn links_and_headings_edit_the_line() {
    let l = |src: &str, a: usize, b: usize| show(src, &link(src, a..b));
    assert_eq!(l("see here", 4, 8), "see [here](|)");
    assert_eq!(l("see ", 4, 4), "see [](|)");
    assert_eq!(l("[a](http://x)", 0, 13), "[a]");
    assert_eq!(l("http://x", 0, 8), "[|](http://x)");
    let h = |src: &str, at: usize, n: usize| show(src, &heading(src, at, n));
    assert_eq!(h("title", 2, 2), "## ti|tle");
    assert_eq!(h("# title", 4, 2), "## ti|tle");
    assert_eq!(h("## title", 5, 2), "ti|tle");
    assert_eq!(prefix("- [ ] x").len, 6);
}

#[test]
fn slash_menu_finds_filters_and_transforms() {
    let find = |s: &str| {
        let (src, at) = caret(s);
        slash::find(&src, at).map(|a| (src[a.range.clone()].to_owned(), a.block))
    };
    assert_eq!(find("/|"), Some(("/".into(), true)));
    assert_eq!(find("- /bo|"), Some(("/bo".into(), true)));
    assert_eq!(find("a /bo|"), Some(("/bo".into(), false)));
    assert_eq!(find("a/b|"), None);
    assert_eq!(find("/a b|"), None);
    assert_eq!(find("```\n/|\n```"), None);
    assert_eq!(find("$$\n/|\n$$"), None);
    assert_eq!(find("```\n- /|\n```"), None);
    assert_eq!(find("> /|"), Some(("/".into(), true)));
    let titles = |s: &str| {
        let (src, at) = caret(s);
        slash::filter(&slash::find(&src, at).unwrap()).iter().map(|i| i.title).collect::<Vec<_>>()
    };
    assert!(titles("/|").contains(&"Table") && titles("/|").contains(&"Bold"));
    assert!(!titles("a /|").contains(&"Table") && titles("a /|").contains(&"Bold"));
    assert_eq!(titles("/chec|"), ["Checklist"]);
    let run = |s: &str, title: &str| {
        let (src, at) = caret(s);
        let a = slash::find(&src, at).unwrap();
        let item = slash::ITEMS.iter().find(|i| i.title == title).unwrap();
        show(&src, &slash::apply(&src, &a, item))
    };
    assert_eq!(run("- /h2|", "Heading 2"), "## |");
    assert_eq!(run("text /bol|", "Bold"), "text **|**");
    assert_eq!(run("/code|", "Code block"), "```\n|\n```");
    assert_eq!(run("a\n\n/link|", "Link"), "a\n\n[|]()");
    assert_eq!(run("/par|", "Paragraph"), "|");
    assert_eq!(slash::date_text(1_700_000_000, 0, true), "November 14, 2023 at 22:13 UTC");
    assert_eq!(slash::date_text(1_709_164_800, 1, false), "March 1, 2024");
}

struct Fake;

impl Shaper for Fake {
    fn shape(&self, text: &str, _: &[(usize, Style)], size: f32, line_h: f32, width: f32) -> Vec<ShapedLine> {
        let cw = size / 2.0;
        let per = ((width / cw) as usize).max(1);
        let mut lines = Vec::new();
        let mut start = 0;
        while start < text.len() {
            let mut end = start;
            for (n, (i, c)) in text[start..].char_indices().enumerate() {
                if n == per || c == '\n' {
                    break;
                }
                end = start + i + c.len_utf8();
            }
            let glyphs = text[start..end].chars().enumerate().map(|(i, _)| Glyph { id: 1, pos: [i as f32 * cw, line_h * 0.8] }).collect();
            let stops = text[start..end].char_indices().map(|(i, _)| (start + i, i as f32 * cw)).chain([(end, (end - start) as f32 * cw)]).collect();
            lines.push(ShapedLine { text: start..end, width: (end - start) as f32 * cw, runs: vec![ShapedRun { font: 0, style: Style::default(), text: start..end, glyphs }], stops });
            start = end + text[end..].starts_with('\n') as usize;
        }
        lines
    }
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
        let id = doc.add_block(l, [0.0, 0.0, 200.0, 200.0], BlockKind::Page(Page { text: text.into(), ..Page::preset(Preset::A4) })).unwrap();
        let ed = PageEdit::new(&doc, id, Some(at));
        let mut r = Rig { doc, id, ed, cache: ShapeCache::default() };
        r.relayout();
        r
    }

    /// What the renderer does each frame.
    fn relayout(&mut self) -> Arc<Laid> {
        self.ed.sync(&self.doc);
        let t = self.ed.text(&self.doc);
        let g = Geometry { width: 200.0, page_h: 200.0, margin: 20.0, continuous: false };
        let l = Arc::new(layout(parse_live(t, self.ed.anchor, self.ed.head), &[], &g, &Fake, &mut self.cache));
        self.ed.laid = Some(l.clone());
        self.ed.page_h = 160.0;
        l
    }

    fn text(&self) -> String {
        self.ed.text(&self.doc).to_owned()
    }

    fn mv(&mut self, d: Dir, extend: bool) {
        self.ed.move_to(&mut self.doc, d, extend);
        self.relayout();
    }

    fn type_(&mut self, s: &str) {
        self.ed.insert(&mut self.doc, None, s);
        self.relayout();
    }
}

#[test]
fn vertical_movement_keeps_the_column_across_short_lines_and_pages() {
    // Paragraphs are 8 wide per char; a page holds 6 lines of 26.
    let src = "abcdefgh\n\nab\n\nabcdefgh\n\nx\n\nx\n\nabcdefgh";
    let mut r = Rig::new(src, 6);
    let down = |r: &mut Rig| {
        r.mv(Dir::Down, false);
        r.ed.head
    };
    assert_eq!(down(&mut r), 12, "short line: end of `ab`");
    assert_eq!(down(&mut r), 20, "back at column 6");
    assert_eq!(down(&mut r), 25);
    let band = |r: &Rig| r.ed.laid.as_ref().unwrap().caret(r.ed.head, false).unwrap().band;
    assert_eq!(band(&r), 0);
    assert_eq!(down(&mut r), 28);
    assert_eq!(band(&r), 1, "crossed to the next page");
    assert_eq!(down(&mut r), 36);
    assert_eq!(down(&mut r), src.len(), "last line ends at the document end");
    r.mv(Dir::Up, false);
    assert_eq!(r.ed.head, 28, "up from the end lands on the previous line");
    r.mv(Dir::DocStart, false);
    r.mv(Dir::Up, false);
    assert_eq!(r.ed.head, 0);
}

#[test]
fn line_and_page_moves_and_extending_selections() {
    let long = "a".repeat(45);
    let src = format!("{long}\n\nsecond");
    let mut r = Rig::new(&src, 25);
    r.mv(Dir::LineStart, false);
    assert_eq!(r.ed.head, 20);
    r.mv(Dir::LineEnd, true);
    assert_eq!((r.ed.sel(), r.ed.end), (20..40, true));
    r.mv(Dir::Right, false);
    assert_eq!(r.ed.sel(), 40..40, "right collapses to the selection end");
    r.mv(Dir::DocStart, false);
    r.mv(Dir::PageDown, false);
    assert!(r.ed.head > 0);
    r.mv(Dir::DocEnd, true);
    assert_eq!(r.ed.head, src.len());
    assert!(r.ed.anchor < r.ed.head);
}

#[test]
fn clicks_select_words_paragraphs_and_extend_by_drag() {
    let src = "hello brave world\n\nsecond one";
    let mut r = Rig::new(src, 0);
    let laid = r.relayout();
    let at = |o: usize| {
        let c = laid.caret(o, false).unwrap();
        [c.x + 1.0, c.y + c.h / 2.0]
    };
    r.ed.click(&mut r.doc, at(8), 1, false);
    assert_eq!(r.ed.sel(), 8..8);
    r.ed.click(&mut r.doc, at(8), 2, false);
    assert_eq!(&src[r.ed.sel()], "brave");
    r.ed.drag(&mut r.doc, at(14));
    assert_eq!(&src[r.ed.sel()], "brave world");
    r.ed.drag(&mut r.doc, at(1));
    assert_eq!(&src[r.ed.sel()], "hello brave");
    r.ed.click(&mut r.doc, at(2), 3, false);
    assert_eq!(&src[r.ed.sel()], "hello brave world");
    r.ed.click(&mut r.doc, at(22), 1, true);
    assert_eq!(r.ed.sel(), 0..r.ed.head.max(22));
    assert_eq!((block_at(src, 20), block_at(src, 18)), (19..29, 18..18));
}

#[test]
fn typing_groups_into_one_undo_and_remote_edits_are_never_undone() {
    let mut r = Rig::new("hello world", 5);
    r.type_(",");
    r.type_(" big");
    assert_eq!(r.text(), "hello, big world");
    let mut other = Document::new();
    other.apply_update(&r.doc.encode()).unwrap();
    other.edit_page_text(r.id, 0..0, "# ");
    other.edit_page_text(r.id, 18..18, "!");
    r.doc.apply_update(&other.encode()).unwrap();
    r.relayout();
    assert_eq!((r.text().as_str(), r.ed.head), ("# hello, big world!", 12), "caret follows the remote insert before it");
    r.ed.undo(&mut r.doc, false);
    assert_eq!(r.text(), "# hello world!");
    assert_eq!(r.ed.head, 7);
    r.ed.undo(&mut r.doc, false);
    assert_eq!(r.text(), "# hello world!", "nothing of mine left to undo");
    r.ed.undo(&mut r.doc, true);
    assert_eq!(r.text(), "# hello, big world!");
}

#[test]
fn selection_survives_a_remote_edit_inside_it() {
    let mut r = Rig::new("abcdef", 1);
    r.ed.select(&mut r.doc, 1, 5);
    let mut other = Document::new();
    other.apply_update(&r.doc.encode()).unwrap();
    other.edit_page_text(r.id, 3..3, "XY");
    other.edit_page_text(r.id, 0..0, "..");
    r.doc.apply_update(&other.encode()).unwrap();
    r.relayout();
    assert_eq!(&r.text()[r.ed.sel()], "bcXYde");
}

#[test]
fn editing_commands_go_through_the_document() {
    let mut r = Rig::new("- one", 5);
    r.ed.enter(&mut r.doc, false);
    r.type_("two");
    r.ed.tab(&mut r.doc, false);
    assert_eq!(r.text(), "- one\n  - two");
    r.ed.enter(&mut r.doc, false);
    r.ed.enter(&mut r.doc, false);
    assert_eq!(r.text(), "- one\n  - two\n\n");
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!(r.text(), "- one\n  - two");
    r.ed.select_all(&mut r.doc);
    r.ed.toggle(&mut r.doc, Mark::Bold);
    assert_eq!(r.text(), "**- one\n  - two**");
    r.ed.undo(&mut r.doc, false);
    assert_eq!(r.text(), "- one\n  - two");
    r.ed.select(&mut r.doc, 0, 0);
    r.ed.delete(&mut r.doc, false, Unit::Word);
    assert_eq!(r.text(), "- \n  - two");
    r.ed.move_to(&mut r.doc, Dir::DocEnd, false);
    r.ed.delete(&mut r.doc, true, Unit::Line);
    assert_eq!(r.text(), "- \n  - ");
    r.type_("é😀");
    assert_eq!(r.ed.text(&r.doc), "- \n  - é😀");
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!(r.text(), "- \n  - é");
}

#[test]
fn ime_composition_replaces_the_marked_range() {
    let mut r = Rig::new("ab", 1);
    r.ed.mark(&mut r.doc, None, "ni", Some(2..2));
    assert_eq!((r.text().as_str(), r.ed.marked.clone()), ("anib", Some(1..3)));
    r.ed.mark(&mut r.doc, None, "你", None);
    assert_eq!((r.text().as_str(), r.ed.marked.clone()), ("a你b", Some(1..4)));
    r.type_("你好");
    assert_eq!((r.text().as_str(), r.ed.marked.clone()), ("a你好b", None));
}

#[test]
fn pasted_images_become_blob_figure_paragraphs_and_non_images_are_ignored() {
    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0];
    let mut r = Rig::new("before after", 6);
    r.ed.paste_image(&mut r.doc, "my [pic]", PNG.into());
    let text = r.text();
    let id = text.split("blob:").nth(1).and_then(|s| s.split(')').next()).unwrap();
    assert_eq!(text, format!("before\n\n![my pic](blob:{id})\n\n after"));
    assert_eq!(r.doc.blobs.get(id).as_deref(), Some(PNG));
    r.ed.paste_image(&mut r.doc, "x", b"not an image"[..].into());
    assert_eq!(r.text(), text);
    // On a blank line it needs no extra separation, and the caret ends up below the figure rather than inside it.
    let mut r = Rig::new("a\n\n", 3);
    r.ed.paste_image(&mut r.doc, "p", PNG.into());
    assert!(r.text().starts_with("a\n\n![p](blob:") && r.text().ends_with(")\n\n"));
    assert_eq!(r.ed.head, r.text().len());
}

#[test]
fn paragraph_breaks_are_one_unit_for_enter_backspace_and_arrows() {
    let mut r = Rig::new("abc", 3);
    for _ in 0..3 {
        r.ed.enter(&mut r.doc, false);
        r.relayout();
    }
    assert_eq!((r.text().as_str(), r.ed.head), ("abc\n\n\n\n\n\n", 9));
    let l = r.relayout();
    assert_eq!(l.lines.len(), 4);
    assert_eq!(l.caret(r.ed.head, false).unwrap().line, 3);
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!((r.text().as_str(), r.ed.head), ("abc\n\n\n\n", 7));
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!((r.text().as_str(), r.ed.head), ("abc", 3));

    let mut r = Rig::new("abc\n\ndef", 5);
    r.mv(Dir::Left, false);
    assert_eq!(r.ed.head, 3);
    r.mv(Dir::Right, false);
    assert_eq!(r.ed.head, 5);
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!((r.text().as_str(), r.ed.head), ("abcdef", 3));
    r.ed.delete(&mut r.doc, false, Unit::Grapheme);
    assert_eq!(r.text(), "abcef");

    let mut r = Rig::new("---\n\nabc", 5);
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!((r.text().as_str(), r.ed.head), ("---\n\nabc", 3));
}
