mod common;

use common::layout;
use editor::blocks::page::{
    keys::diff,
    layout::{Geometry, Glyph, Laid, ShapeCache, ShapedLine, ShapedRun, Shaper, number_pages},
    markdown::{INDENT, PAGE_BREAK, Para, Role, Style, Widget, parse, parse_live},
    paginate::{At, Item, paginate},
};
use myelin_core::block::Page;

fn item(gap: f32, lines: &[f32]) -> Item {
    Item { gap, lines: lines.to_vec(), keep_next: false, page_break: false }
}

fn pages(f: &editor::blocks::page::paginate::Flow) -> Vec<Vec<u32>> {
    f.at.iter().map(|l| l.iter().map(|a| a.page).collect()).collect()
}

#[test]
fn paragraph_breaks_between_lines_and_gap_is_dropped_at_the_top() {
    let f = paginate(&[item(0.0, &[10.0; 8]), item(5.0, &[10.0; 4])], 100.0, true);
    assert_eq!(pages(&f), [vec![0; 8], vec![0, 1, 1, 1]]);
    assert_eq!(f.at[1][1], At { page: 1, y: 0.0 });
    assert_eq!((f.pages, f.end), (2, 30.0));
}

#[test]
fn first_line_that_does_not_fit_moves_the_whole_block() {
    let f = paginate(&[item(0.0, &[90.0]), item(10.0, &[20.0, 20.0])], 100.0, true);
    assert_eq!(pages(&f), [vec![0], vec![1, 1]]);
    assert_eq!(f.at[1][0].y, 0.0);
}

#[test]
fn explicit_break_starts_a_page_but_never_an_empty_one() {
    let brk = Item { gap: 0.0, lines: Vec::new(), keep_next: false, page_break: true };
    let mk = |first_break: bool| {
        let mut v = Vec::new();
        if first_break {
            v.push(Item { gap: 0.0, lines: Vec::new(), keep_next: false, page_break: true });
        }
        v.extend([item(0.0, &[10.0]), Item { gap: 0.0, lines: Vec::new(), keep_next: false, page_break: true }, item(8.0, &[10.0])]);
        v
    };
    assert_eq!(paginate(&mk(false), 100.0, true).pages, 2);
    assert_eq!(paginate(&mk(true), 100.0, true).pages, 2);
    let trailing = paginate(&[item(0.0, &[10.0]), brk], 100.0, true);
    assert_eq!(trailing.pages, 1);
}

#[test]
fn line_taller_than_a_page_spans_pages_and_the_next_block_follows_it() {
    let f = paginate(&[item(0.0, &[10.0]), item(0.0, &[250.0]), item(4.0, &[10.0])], 100.0, true);
    assert_eq!(f.at[1][0], At { page: 1, y: 0.0 });
    assert_eq!(f.at[2][0], At { page: 3, y: 54.0 });
    assert_eq!(f.pages, 4);
}

#[test]
fn heading_stays_with_its_first_following_line() {
    let heading = Item { keep_next: true, ..item(0.0, &[30.0]) };
    let f = paginate(&[item(0.0, &[60.0]), Item { gap: 10.0, ..heading }, item(5.0, &[20.0])], 100.0, true);
    assert_eq!(pages(&f), [vec![0], vec![1], vec![1]]);
    let fits = paginate(&[item(0.0, &[30.0]), Item { gap: 10.0, ..Item { keep_next: true, ..item(0.0, &[30.0]) } }, item(5.0, &[20.0])], 100.0, true);
    assert_eq!(fits.pages, 1);
}

#[test]
fn continuous_ignores_breaks_and_keeps_one_page() {
    let brk = Item { gap: 0.0, lines: Vec::new(), keep_next: false, page_break: true };
    let f = paginate(&[item(0.0, &[60.0; 5]), brk, item(7.0, &[10.0])], 100.0, false);
    assert_eq!((f.pages, f.end), (1, 317.0));
}

#[test]
fn diff_is_minimal_and_char_aligned() {
    assert_eq!(diff("hello world", "hello brave world"), (6..6, "brave "));
    assert_eq!(diff("abc", "abc"), (3..3, ""));
    assert_eq!(diff("aaa", "aa"), (2..3, ""));
    // The shared lead byte of é and è must not split the character.
    assert_eq!(diff("aéb", "aèb"), (1..3, "è"));
    let (r, with) = diff("x\u{1F600}y", "x\u{1F601}y");
    assert_eq!(("x\u{1F600}y".get(r.clone()), with), (Some("\u{1F600}"), "\u{1F601}"));
}

#[test]
fn markdown_maps_rendered_text_back_to_source() {
    let src = "# Title\n\nSome **bold** and `code` text.\n\n- one\n- two\n\n1. first\n\n<!-- pagebreak -->\n\nafter\n";
    let paras = parse(src);
    let roles: Vec<_> = paras.iter().map(|p| p.role).collect();
    assert_eq!(roles, [Role::Heading(1), Role::Body, Role::Body, Role::Body, Role::Body, Role::Break, Role::Body]);
    let body = &paras[1];
    assert_eq!(body.text, "Some bold and code text.");
    assert_eq!(&src[body.source_at(5)..body.source_at(8)], "bol");
    assert_eq!(&src[body.source_at(14)..body.source_at(17)], "cod");
    assert!(body.runs.iter().any(|(len, s)| *len == 4 && s.bold) && body.runs.iter().any(|(len, s)| *len == 4 && s.mono));
    assert_eq!(paras[2].marker.as_deref(), Some("\u{2022}"));
    assert_eq!(paras[4].marker.as_deref(), Some("1."));
    assert_eq!(&src[paras[5].src.clone()], PAGE_BREAK);
    assert_eq!(&src[paras[0].src.clone()], "# Title");
    // Rendered offset 0 is the content, not the hidden `# `.
    assert_eq!(paras[0].source_at(0), 2);
    assert_eq!(paras[0].rendered_at(0), 0);
}

#[test]
fn task_markers_replace_the_bullet_in_tight_and_loose_lists() {
    for src in ["- [ ] a\n- [x] b\n", "- [ ] a\n\n- [x] b\n"] {
        let items: Vec<_> = parse(src).into_iter().map(|p| (p.marker, p.text)).collect();
        assert_eq!(items, [(Some("\u{2610}".into()), "a".into()), (Some("\u{2611}".into()), "b".into())], "{src:?}");
    }
}

/// Monospace shaper: 8 wide per char at size 16, wraps at spaces-free char boundaries, one run per line.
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

fn laid(src: &str, continuous: bool) -> Laid {
    layout(parse(src), &[], &Geometry { width: 200.0, page_h: 200.0, margin: 20.0, continuous }, &Fake, &mut ShapeCache::default())
}

#[test]
fn layout_paginates_wrapped_lines_and_keeps_source_ranges() {
    // 160 wide content / 8 per char = 20 chars per line; 160 tall content / 26 per line = 6 lines per page.
    let src = format!("{}\n\n{}\n", "a".repeat(20 * 5), "b".repeat(20 * 3));
    let l = laid(&src, false);
    assert_eq!(l.pages, 2);
    assert_eq!(l.lines.len(), 8);
    let pages: Vec<u32> = l.lines.iter().map(|l| l.band).collect();
    assert_eq!(pages, [0, 0, 0, 0, 0, 1, 1, 1]);
    assert_eq!(l.height, 2.0 * 200.0 + Page::GAP);
    assert_eq!(l.lines[5].pos, [20.0, 200.0 + Page::GAP + 20.0]);
    for line in &l.lines {
        let s = &src[line.src.clone()];
        assert!(!s.is_empty() && (s.chars().all(|c| c == 'a') || s.chars().all(|c| c == 'b')), "{s:?}");
    }
    assert_eq!(l.bands, [0..5, 5..8]);
}

#[test]
fn layout_page_break_and_continuous_height() {
    let src = format!("first\n\n{PAGE_BREAK}\n\nsecond\n");
    let l = laid(&src, false);
    assert_eq!((l.pages, l.lines.iter().map(|l| l.band).collect::<Vec<_>>()), (2, vec![0, 1]));
    assert_eq!(&src[l.lines[1].src.clone()], "second");
    let c = laid(&src, true);
    assert_eq!(c.pages, 1);
    assert!(c.lines.iter().all(|l| l.pos[1] < 200.0));
    let long = laid(&["word"; 30].join("\n\n"), true);
    assert!(long.height > 200.0 && long.lines.len() == 30);
}

fn live(src: &str, anchor: usize, head: usize, cache: &mut ShapeCache) -> Laid {
    layout(parse_live(src, anchor, head), &[], &Geometry { width: 200.0, page_h: 200.0, margin: 20.0, continuous: false }, &Fake, cache)
}

#[test]
fn only_paragraphs_touching_the_selection_show_their_syntax() {
    let src = "# Title\n\nSome **bold** text\n\n- item\n";
    let hidden = parse(src);
    assert_eq!(hidden[1].text, "Some bold text");
    let caret = src.find("bold").unwrap() + 2;
    let l = live(src, caret, caret, &mut ShapeCache::default());
    let texts: Vec<_> = l.paras.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(texts, ["Title", "Some **bold** text", "item"]);
    let marker_runs: Vec<_> = l.paras[1].runs.iter().map(|(n, s)| (*n, s.dim, s.bold)).collect();
    assert_eq!(marker_runs, [(5, false, false), (2, true, false), (4, false, true), (2, true, false), (5, false, false)]);
    let all = live(src, 0, src.len() - 1, &mut ShapeCache::default());
    let texts: Vec<_> = all.paras.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(texts, ["Title", "Some **bold** text", "item"]);
    // Revealing keeps what the block prefix stands for.
    assert_eq!((all.paras[0].role, all.paras[0].size), (Role::Heading(1), hidden[0].size));
    assert_eq!((all.paras[2].marker.as_deref(), all.paras[2].indent), (Some("\u{2022}"), hidden[2].indent));
}

#[test]
fn live_syntax_is_inline_only_for_every_scanner_block() {
    let src = "## a **b**\n\n  1. c *d*\n\n- [x] `e`\n\n> f ~~g~~\n> h\n";
    let l = live(src, 0, src.len() - 1, &mut ShapeCache::default());
    let texts: Vec<_> = l.paras.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(texts, ["a **b**", "c *d*", "`e`", "f ~~g~~\nh"]);
    let dim = |p: &Para| p.runs.iter().filter(|r| r.1.dim).map(|r| r.0).sum::<usize>();
    assert_eq!(l.paras.iter().map(dim).collect::<Vec<_>>(), [4, 2, 2, 4]);
    assert_eq!(l.paras[2].marker.as_deref(), Some("\u{2611}"));
    // Each text line of the quote is one visual line, and the source offsets skip the `> `.
    let q = &l.paras[3];
    let at = src.find("h\n").unwrap();
    assert_eq!((l.lines.iter().filter(|x| x.para == 3).count(), &src[q.source_at(8)..q.source_at(9)]), (2, "h"));
    assert_eq!(l.caret(at, false).unwrap().x, 24.0 + 20.0);
}

fn one(src: &str) -> Para {
    let mut ps = parse(src);
    assert_eq!(ps.len(), 1, "{src:?}");
    ps.remove(0)
}

#[test]
fn a_bare_block_prefix_is_an_empty_block_of_its_own() {
    let h = one("### ");
    assert_eq!((h.role, h.text.as_str(), h.src.clone(), h.source_at(0)), (Role::Heading(3), "", 0..4, 4));
    let q = one("> ");
    assert_eq!((q.quote, q.callout, q.text.as_str(), q.marker.clone()), (1, None, "", None));
    let c = one("> [!note] ");
    assert_eq!((c.quote, c.callout, c.text.as_str()), (1, Some(0), "[!note]"));
    assert_eq!(c.runs.iter().map(|r| (r.0, r.1.tint != 0)).collect::<Vec<_>>(), [(7, true)]);
    for (src, marker) in [("- ", "\u{2022}"), ("7. ", "7."), ("- [ ] ", "\u{2610}"), ("* [x] ", "\u{2611}")] {
        let p = one(src);
        assert_eq!((p.role, p.text.as_str(), p.marker.as_deref(), p.src.clone()), (Role::Body, "", Some(marker), 0..src.len()), "{src:?}");
    }
    // Between other blocks it neither merges nor leaves extra empties.
    let roles: Vec<_> = parse("a\n\n# \n\nb").iter().map(|p| p.role).collect();
    assert_eq!(roles, [Role::Body, Role::Heading(1), Role::Body]);
    let l = laid("# ", false);
    assert_eq!((l.lines.len(), l.lines[0].h), (1, l.paras[0].line_h));
}

#[test]
fn list_items_are_flat_and_each_carries_its_own_indent() {
    let src = "    - first\n- second\n      3) deep\n                    - capped\n\ntext\n";
    let ps = parse(src);
    let marks: Vec<_> = ps.iter().map(|p| (p.marker.clone().unwrap_or_default(), p.indent / INDENT)).collect();
    assert_eq!(marks, [("\u{2022}".into(), 3.0), ("\u{2022}".into(), 1.0), ("3.".into(), 4.0), ("\u{2022}".into(), 5.0), (String::new(), 0.0)]);
    assert_eq!(ps[0].text, "first");
    assert_eq!(&src[ps[0].src.clone()], "    - first");
    assert_eq!(ps[0].source_at(0), 6);
    // Items sit close together; the last one of a run spaces like a paragraph.
    assert!(ps[0].bottom < ps[3].bottom && ps[3].bottom == ps[4].bottom);
    let tail = parse("- a\n");
    assert_eq!(tail[0].bottom, ps[4].bottom);
}

#[test]
fn block_syntax_inside_a_line_stays_literal() {
    let src = "- - a\n- # b\n- 1. c\n-     d\n- <div>x</div>\n- $$x$$\n- ![a](blob:1)\n- ***\n- see ![a](b) and **c**\n";
    let texts: Vec<_> = parse(src).iter().map(|p| p.text.clone()).collect();
    assert_eq!(texts, ["- a", "# b", "1. c", "d", "<div>x</div>", "$$x$$", "![a](blob:1)", "***", "see a and c"]);
    let literal = &parse("- - a")[0];
    assert_eq!((literal.runs.len(), literal.source_at(2)), (1, 4));
    let mixed = &parse("> a $x$ b\n> [l](u)\n")[0];
    assert_eq!(mixed.text, "a \u{a0} b l");
    assert_eq!(mixed.objects.iter().map(|o| (o.at, o.latex.as_str(), o.src.clone())).collect::<Vec<_>>(), [(2, "x", 4..7)]);
    assert!(mixed.runs.iter().any(|(n, s)| *n == 1 && s.link));
}

#[test]
fn objects_of_a_later_line_are_offset_into_the_joined_text() {
    let p = &parse("> [!note] a\n> $x$ b\n")[0];
    assert_eq!(p.text, "[!note] a\n\u{a0} b");
    assert_eq!(p.objects.iter().map(|o| (o.at, o.latex.as_str(), o.src.clone())).collect::<Vec<_>>(), [(10, "x", 14..17)]);
}

#[test]
fn the_scanner_leaves_fences_math_rules_and_embeds_to_pulldown() {
    let roles = |src: &str| parse(src).iter().map(|p| (p.role, p.marker.is_some())).collect::<Vec<_>>();
    let code = "```\n- a\n# b\n> c\n```\n\n$$\nx^2\n$$\n\n~~~\n1. y\n~~~\n\n````\n```\n- z\n````\n";
    let ps = parse(code);
    assert_eq!(ps.iter().map(|p| p.role).collect::<Vec<_>>(), [Role::Code, Role::Widget, Role::Code, Role::Code]);
    assert_eq!(ps[0].text, "- a\n# b\n> c");
    assert_eq!(ps[3].text, "```\n- z");
    // An unclosed fence is plain text, and so is an unclosed `$$`: the lines after them stay what they are.
    assert_eq!(roles("```\n- a"), [(Role::Body, false), (Role::Body, true)]);
    assert_eq!(roles("$$\n- a"), [(Role::Body, false), (Role::Body, true)]);
    assert_eq!(roles("---\n***\n___\n- - -\n * * *\n").iter().filter(|r| r.0 == Role::Rule).count(), 5);
    // An indented block is text, as in the TS parser.
    assert_eq!(parse("    foo\n    bar").iter().map(|p| (p.role, p.text.as_str())).collect::<Vec<_>>(), [(Role::Body, "foo\nbar")]);
    // Block syntax ends a paragraph, as in the TS parser.
    assert_eq!(roles("text\n- a\nmore\n"), [(Role::Body, false), (Role::Body, true), (Role::Body, false)]);
    // Table embeds keep their page-wide numbering around scanner lines.
    let t: Vec<_> = parse("- a\n\u{1}\n- b\n\n\u{1}\n").iter().map(|p| p.role).collect();
    assert_eq!(t, [Role::Body, Role::Table(0), Role::Body, Role::Table(1)]);
    let crlf: Vec<_> = parse("- a\r\n> b\r\n").iter().map(|p| (p.text.clone(), p.src.clone())).collect();
    assert_eq!(crlf, [("a".into(), 0..3), ("b".into(), 5..8)]);
}

/// The non-blank lines of `src` as source ranges.
fn lines(src: &str) -> Vec<std::ops::Range<usize>> {
    let mut at = 0;
    src.split('\n')
        .map(|l| {
            let r = at..at + l.len();
            at += l.len() + 1;
            r
        })
        .filter(|r| !src[r.clone()].trim().is_empty())
        .collect()
}

/// Every non-blank line lies in some paragraph, so nothing typed is ever invisible; a hidden fence row or embed byte lies in its block's or table's.
fn assert_covered(src: &str, paras: &[Para], what: &str) {
    for l in lines(src) {
        assert!(paras.iter().any(|p| p.src.start < l.end && l.start < p.src.end), "{src:?} {what}: line {:?} is in no paragraph, which are {:?}", &src[l.clone()], paras.iter().map(|p| (p.text.as_str(), p.src.clone())).collect::<Vec<_>>());
    }
}

#[test]
fn a_bare_block_marker_or_other_markup_without_text_shows_as_typed() {
    let shown = |src: &str| parse(src).iter().map(|p| (p.role, p.text.clone())).collect::<Vec<_>>();
    for bare in ["#", "##", "######", "-", "*", "+", "1.", "1)", "-\t", "#\t", "[a]: http://x", "===", "  #", "#hash"] {
        assert_eq!(shown(bare), [(Role::Body, bare.to_owned())], "{bare:?}");
        let live = parse_live(bare, bare.len(), bare.len());
        assert_eq!(live.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), [bare], "{bare:?} with the caret on it has no blank line of its own");
        assert_eq!(shown(&format!("a\n\n{bare}\n\nb")).iter().map(|p| p.1.as_str()).collect::<Vec<_>>(), ["a", bare, "b"], "{bare:?} between paragraphs");
    }
    // A setext underline is its own plain paragraph below the text; the TS parser has no setext headings.
    assert_eq!(shown("Title\n==="), [(Role::Body, "Title".into()), (Role::Body, "===".into())]);
    assert_eq!(shown("Title\n---"), [(Role::Body, "Title".into()), (Role::Body, "---".into())]);
    // A bare `>` is still a quote line and `---` a rule.
    assert_eq!(parse("> a\n>\n> b").len(), 1);
    assert_eq!(shown("---"), [(Role::Rule, String::new())]);
}

#[test]
fn every_non_blank_line_is_in_some_paragraph_whatever_the_lines_around_it() {
    let tricky = [
        "a", "#", "##", "-", "*", "+", "1.", "1)", "-\t", "#\t", "[a]: http://x", "===", "---", ">", "> a", "# h", "- i", "1. n", "- [ ] t", "$$", "$$x$$", "```", "```js", "<!-- c -->", "<div>", "    code", "| a | b |", "|---|---|", "\u{1}", "***", "  - x", "![a](b)", "<u>", "\\",
    ];
    let check = |src: &str| {
        assert_covered(src, &parse(src), "parsed");
        for head in [0, src.len()] {
            assert_covered(src, &parse_live(src, head, head), "live");
        }
    };
    for a in tricky {
        for sep in ["\n", "\n\n"] {
            for b in tricky {
                check(&format!("{a}{sep}{b}"));
                check(&format!("{a}{sep}{b}\n"));
            }
        }
    }
    for a in &tricky[..14] {
        for b in &tricky[..14] {
            for c in &tricky[..14] {
                check(&format!("{a}\n{b}\n{c}"));
                check(&format!("{a}\n\n{b}\n{c}\n\n"));
            }
        }
    }
    // With the caret on a plain line the live page adds no paragraph of its own.
    for a in ["#", "##", "-", "1.", "-\t", "[a]: http://x", "===", "a"] {
        for src in [a.to_owned(), format!("x\n\n{a}\n\ny")] {
            let at = src.find(a).unwrap();
            for head in [at, at + a.len()] {
                assert_eq!(parse_live(&src, head, head).len(), parse(&src).len(), "{src:?} at {head}");
            }
        }
    }
}

#[test]
fn a_typed_pipe_table_shows_its_rows_and_the_delimiter_row_hides_in_the_head() {
    let src = "| a | b |\n|---|---|\n| 1 | 2 |";
    let ps = parse(src);
    assert_eq!(ps.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), ["a | b", "1 | 2"]);
    assert_eq!(ps.iter().map(|p| p.src.clone()).collect::<Vec<_>>(), [0..19, 20..29], "the head covers the delimiter line");
    assert_covered(src, &ps, "parsed");
    // The caret on the delimiter line is in the head, which shows its source then; nowhere does the page add a paragraph for it.
    for head in [0, 14, 19, 20, src.len()] {
        let live = parse_live(src, head, head);
        assert_eq!(live.len(), 2, "caret at {head}");
        assert_covered(src, &live, "live");
    }
    assert_eq!(parse_live(src, 15, 15)[0].text, "| a | b |\n|---|---|");
}

#[test]
fn display_math_is_a_widget_with_hidden_delimiters_only_when_it_closes() {
    let math = |src: &str| {
        let p = &parse(src)[0];
        let Some(Widget::Math(m)) = &p.widget else { panic!("{src:?} is not display math") };
        (m.clone(), src[p.source_at(0)..p.src.end - p.trail].to_owned())
    };
    assert_eq!(math("$$\nx^2\n$$"), ("x^2".into(), "x^2".into()));
    assert_eq!(math("$$\na\n\nb\n$$"), ("a\n\nb".into(), "a\n\nb".into()), "a display body keeps its blank lines");
    assert_eq!(math("$$\n- a\n$$"), ("- a".into(), "- a".into()), "and is no block syntax");
    assert_eq!(math("$$x^2$$"), ("x^2".into(), "x^2".into()));
    assert_eq!(math("  $$ x $$  "), (" x ".into(), " x ".into()), "the single-line form keeps the body's spaces");
    assert_eq!(math("$$\n\n$$"), (String::new(), String::new()));
    // Unclosed, or not alone on its row, `$$` is text.
    for src in ["$$\nx", "$$ x\n$$", "a $$x$$ b", "$$\nx\n$$ y"] {
        assert!(parse(src).iter().all(|p| p.widget.is_none()), "{src:?}");
    }
    // A formula ends the paragraph before it and the one after it starts anew.
    assert_eq!(parse("a\n$$\nx\n$$\nb").iter().map(|p| p.role).collect::<Vec<_>>(), [Role::Body, Role::Widget, Role::Body]);
    // A pair starts at the first row and ends at the next; the third is text.
    assert_eq!(parse("$$\nx\n$$\n$$\ny").iter().map(|p| p.role).collect::<Vec<_>>(), [Role::Widget, Role::Body]);
}

#[test]
fn a_closed_mermaid_fence_is_a_widget_with_hidden_fences_that_is_never_revealed() {
    for (src, body) in [("```mermaid\ngraph TD\n  A-->B\n```", "graph TD\n  A-->B"), ("~~~mermaid\nx\n~~~", "x"), ("```mermaid\n\n```", ""), ("  ```mermaid title\nx\n```", "x"), ("```mermaid\n```", "")] {
        let ps = parse(src);
        let p = &ps[0];
        assert_eq!((ps.len(), p.role, p.widget.clone()), (1, Role::Widget, Some(Widget::Mermaid(body.into()))), "{src:?}");
        assert_eq!(&src[p.source_at(0)..p.src.end - p.trail], body, "{src:?}");
        assert!(p.lead > 0 && p.trail > 0 && p.src == (0..src.len()), "{src:?}");
        // The caret in the body or before the block leaves the picture alone, and so does a selection across it (its head being the fence-less start).
        let inside = p.source_at(0)..p.src.end - p.trail;
        for head in [0, inside.start, inside.end] {
            let live = parse_live(src, head, head);
            assert_eq!((live[0].role, live[0].widget.clone(), live[0].text.as_str()), (Role::Widget, p.widget.clone(), ""), "{src:?} at {head}");
        }
        assert_eq!(parse_live(src, src.len(), 0)[0].widget, p.widget);
    }
    // Unclosed, or closed by another kind of fence, it is text.
    for src in ["```mermaid\nx", "```mermaid\nx\n~~~", "~~~mermaid\nx\n```", "```mermaidx\nx\n```"] {
        assert!(parse(src).iter().all(|p| !matches!(p.widget, Some(Widget::Mermaid(_)))), "{src:?}");
    }
    // It is a block next to code and formulas, and rows in it are never block syntax.
    let ps = parse("```js\na\n```\n```mermaid\n- b\n# c\n```\n$$\nx\n$$");
    assert_eq!(ps.iter().map(|p| (p.role, p.widget.clone())).collect::<Vec<_>>(), [(Role::Code, None), (Role::Widget, Some(Widget::Mermaid("- b\n# c".into()))), (Role::Widget, Some(Widget::Math("x".into())))]);
}

#[test]
fn an_inline_formula_that_does_not_lay_out_is_an_object_only_while_the_caret_is_in_it() {
    let src = r"a $\nosuchcmd$ b";
    let body = src.find('\\').unwrap()..src.rfind('$').unwrap();
    let (plain, edited, outside) = (parse(src), parse_live(src, body.start + 3, body.start + 3), parse_live(src, 0, 0));
    assert_eq!((plain[0].objects.len(), plain[0].text.as_str()), (0, src));
    assert_eq!((outside[0].objects.len(), outside[0].text.as_str()), (0, src));
    assert_eq!(edited[0].objects.iter().map(|o| (o.body(), o.latex.as_str())).collect::<Vec<_>>(), [(body.clone(), r"\nosuchcmd")]);
    // The caret right outside the `$`s is not in it.
    let before = parse_live(src, body.start - 1, body.start - 1);
    assert!(before[0].objects.is_empty());
}

#[test]
fn a_fence_makes_a_code_block_only_when_it_closes_and_hides_its_fences() {
    let src = "```js\nlet a = 1;\n```";
    let p = one(src);
    assert_eq!((p.role, p.text.as_str(), p.lang.as_deref(), p.src.clone()), (Role::Code, "let a = 1;", Some("js"), 0..src.len()));
    // Rendered offset 0 and the end of the text are the body bounds, not the fences.
    assert_eq!((p.lead, p.trail, p.source_at(0), p.source_at(p.text.len())), (6, 4, 6, 16));
    assert_eq!(&src[p.source_at(4)..p.source_at(7)], "a =");
    assert!(p.runs.iter().all(|r| r.1.mono));

    for (src, text, lang) in [("~~~\nx\n~~~", "x", None), ("``` rust  extra\nx\n```", "x", Some("rust")), ("```\nx\n````", "x", None), ("```\n- a\n# b\n> c\n```", "- a\n# b\n> c", None), ("```\n\n```", "", None), ("```\n```", "", None), ("```\n\n\n```", "\n", None)] {
        let p = one(src);
        assert_eq!((p.role, p.text.as_str(), p.lang.as_deref()), (Role::Code, text, lang), "{src:?}");
        assert!(p.source_at(0) <= p.source_at(p.text.len()) && p.source_at(p.text.len()) <= p.src.end, "{src:?}");
    }
    // An empty body sits between the fences, or at the closing fence when there is no line between them.
    let (blank, bare) = (one("```\n\n```"), one("```\n```"));
    assert_eq!((blank.source_at(0), blank.trail, bare.source_at(0), bare.trail), (4, 4, 4, 3));
    // A fence that never closes, or closes with another kind, is text, and so is everything after it.
    for src in ["```js\n- a\n\nb", "```\nx\n~~~", "````\nx\n```", "~~~\nx\n```"] {
        let ps = parse(src);
        assert!(ps.iter().all(|p| p.role != Role::Code), "{src:?}");
        assert!(ps[0].text.starts_with(&src[..3]), "{src:?}");
    }
    let ps = parse("```js\n- a\n\nb");
    assert_eq!((ps[0].text.as_str(), ps[1].marker.as_deref(), ps[2].text.as_str()), ("```js", Some("\u{2022}"), "b"));
    // Blocks next to each other and between paragraphs.
    let roles: Vec<_> = parse("x\n\n```\na\n```\n```\nb\n```\n\ny").iter().map(|p| p.role).collect();
    assert_eq!(roles, [Role::Body, Role::Code, Role::Code, Role::Body]);
}

#[test]
fn a_code_block_never_shows_its_fences_and_the_caret_is_in_the_body() {
    let src = "a\n\n```\nlet\n  x\n```\n\nb";
    let body = src.find("let").unwrap();
    for caret in [body, body + 2, src.find("x\n```").unwrap() + 1] {
        let l = live(src, caret, caret, &mut ShapeCache::default());
        let code = &l.paras[1];
        assert_eq!((code.role, code.text.as_str()), (Role::Code, "let\n  x"));
        assert!(code.runs.iter().all(|r| !r.1.dim));
        let c = l.caret(caret, false).unwrap();
        assert_eq!(l.lines[c.line].para, 1);
    }
    // Both ends of the body are carets on its first and last line, and the lines above and below are other paragraphs.
    let l = live(src, body, body, &mut ShapeCache::default());
    let (first, last) = (l.caret(body, false).unwrap(), l.caret(src.find("x\n```").unwrap() + 1, false).unwrap());
    assert_eq!((first.line, last.line), (last.line - 1, last.line));
    assert_eq!((l.lines[first.line].src.start, l.lines[last.line].src.end), (body, src.rfind("\n```").unwrap()));
}

#[test]
fn the_line_holding_the_caret_is_never_a_fence() {
    // Typing a fence above a closed block must not pair it with that block's fence.
    let src = "a\n\n```\n\n```js\nx\n```\n";
    let typed = 6;
    let live_roles = |hold: usize| parse_live(src, hold, hold).iter().map(|p| (p.role, p.text.clone())).collect::<Vec<_>>();
    let with = live_roles(typed);
    assert_eq!(with.iter().filter(|p| p.0 == Role::Code).collect::<Vec<_>>(), [&(Role::Code, "x".into())]);
    assert!(with.iter().any(|p| p.0 == Role::Body && p.1 == "```"));
    assert!(with.iter().any(|p| p.0 == Role::Code && p.1 == "x"));
    // With the caret elsewhere it pairs, as a plain fence does.
    let without = parse(src);
    let code: Vec<_> = without.iter().filter(|p| p.role == Role::Code).map(|p| p.text.as_str()).collect();
    assert_eq!(code, ["\n```js\nx"]);
    // The same line is a fence for a caret at its start, or on another line.
    assert_eq!(parse_live(src, 3, 3).iter().filter(|p| p.role == Role::Code).count(), 1);
    assert_eq!(parse_live(src, 0, 0).iter().filter(|p| p.role == Role::Code).count(), 1);
}

#[test]
fn a_code_block_has_a_language_chip_in_its_corner_that_is_found_by_a_point() {
    let src = "```javascript\nlet a;\nlet b;\n```\n\n```py\nx\n```\n\n```\ny\n```\n\n```mermaid\nm\n```\n\nplain\n";
    let l = laid(src, false);
    // Every code block has one, whatever its language, and nothing else does.
    let codes: Vec<_> = l.paras.iter().enumerate().filter(|p| p.1.role == Role::Code).map(|p| p.0).collect();
    assert_eq!(l.chips.iter().map(|c| c.para).collect::<Vec<_>>(), codes);
    assert_eq!(codes.len(), 3);
    // It names the language by its label, an alias as written, and none as plain text.
    let label = |c: &editor::blocks::page::layout::Chip| l.lines.iter().find(|x| x.para == c.para).unwrap().runs.last().unwrap().text.clone();
    assert_eq!(l.chips.iter().map(label).collect::<Vec<_>>(), ["JavaScript", "py", "Plain text"]);
    for c in &l.chips {
        // On the first line of its block, inside the block's right edge, and in the frame band of that line.
        let line = l.lines.iter().find(|x| x.para == c.para).unwrap();
        assert!(c.rect[1] >= line.pos[1] && c.rect[1] + c.rect[3] <= line.pos[1] + line.h, "{c:?} {:?}", line.pos);
        assert!(c.rect[0] + c.rect[2] <= 20.0 + 160.0 && c.rect[0] > 20.0);
        assert_eq!(c.band, line.band);
        let mid = [c.rect[0] + c.rect[2] / 2.0, c.rect[1] + c.rect[3] / 2.0];
        assert_eq!(l.chip_at(mid).map(|h| h.para), Some(c.para));
        // Just outside misses, on each side.
        for miss in [[c.rect[0] - 1.0, mid[1]], [mid[0], c.rect[1] - 1.0], [c.rect[0] + c.rect[2], mid[1]], [mid[0], c.rect[1] + c.rect[3]]] {
            assert!(l.chip_at(miss).is_none(), "{miss:?}");
        }
    }
    // A chip takes no room: the lines of a block with and without one are where plain paragraphs of the same size would put them.
    let bare = laid("```\nlet a;\nlet b;\n```\n", false);
    assert_eq!(bare.lines.iter().map(|x| x.pos[1]).collect::<Vec<_>>(), laid("```js\nlet a;\nlet b;\n```\n", false).lines.iter().map(|x| x.pos[1]).collect::<Vec<_>>());
    assert_eq!(bare.height, laid("```js\nlet a;\nlet b;\n```\n", false).height);
    // The label is drawn text on the chip, dim and mono.
    struct Styled;
    impl Shaper for Styled {
        fn shape(&self, t: &str, r: &[(usize, Style)], s: f32, h: f32, w: f32) -> Vec<ShapedLine> {
            let mut lines = Fake.shape(t, r, s, h, w);
            lines.iter_mut().flat_map(|l| l.runs.iter_mut()).for_each(|x| x.style = r[0].1);
            lines
        }
    }
    let rust = layout(parse("```rust\nx\n```"), &[], &Geometry { width: 200.0, page_h: 200.0, margin: 20.0, continuous: false }, &Styled, &mut ShapeCache::default());
    let run = rust.lines[0].runs.last().unwrap();
    assert_eq!((run.text.as_str(), run.style.dim, run.style.mono), ("Rust", true, true));
}

#[test]
fn caret_and_hit_round_trip_on_every_offset_across_pages() {
    let src = format!("# Head\n\n{}\n\n- a **b** c\n- second\n\n{PAGE_BREAK}\n\n> quoted `code`\n\n```rs\nlet x;\n  y\n```\n", "word ".repeat(120));
    let l = live(&src, 0, src.len(), &mut ShapeCache::default());
    assert!(l.pages > 1);
    for p in &l.paras {
        // A closing fence is no place for a caret and belongs to no line.
        for o in (p.src.start..p.src.end - p.trail.min(p.src.end - p.src.start)).filter(|o| src.is_char_boundary(*o)) {
            let c = l.caret(o, false).unwrap();
            let hit = l.hit([c.x + 0.5, c.y + c.h / 2.0]);
            // Inside a hidden prefix or opening fence the caret sits at the text.
            let want = o.max(p.src.start + p.lead);
            assert_eq!(hit.off, want, "offset {o} in {:?}", p.text);
        }
    }
}

#[test]
fn caret_and_hit_round_trip_through_multi_line_quotes_and_callouts() {
    let src = "> [!tip] Ti **t**\n>\n> body *x*\n> \n\n> a\n>b\n";
    let l = live(src, 0, src.len(), &mut ShapeCache::default());
    let prefix = |o: usize| {
        let ls = src[..o].rfind('\n').map_or(0, |i| i + 1);
        o < ls + editor::blocks::page::syntax::prefix(&src[ls..src[ls..].find('\n').map_or(src.len(), |i| ls + i)]).len
    };
    for p in &l.paras {
        for o in p.src.clone().filter(|o| !prefix(*o)) {
            let c = l.caret(o, false).unwrap();
            assert_eq!(l.hit([c.x + 0.5, c.y + c.h / 2.0]).off, o, "offset {o} in {:?}", p.text);
        }
    }
    // The empty trailing line of the callout is where the caret goes at its end.
    let end = src.find("\n\n").unwrap();
    let c = l.caret(end, false).unwrap();
    assert_eq!(l.lines[c.line].src, end..end);
}

#[test]
fn clicking_hidden_text_lands_inside_the_styled_source() {
    let src = "plain **bold** end";
    let l = live(src, src.len(), src.len(), &mut ShapeCache::default());
    assert_eq!(l.paras[0].text, src, "caret at the end reveals the paragraph");
    let hidden = laid(src, false);
    assert_eq!(hidden.paras[0].text, "plain bold end");
    // 8 per char: x = margin 20 + 8 * 8 puts the point inside "bold".
    let off = hidden.hit([20.0 + 8.0 * 8.0 + 1.0, 30.0]).off;
    assert_eq!(&src[off..], "ld** end");
    // A wrapped line's end and the next line's start are the same offset; the hit says which side was clicked.
    let long = format!("{}\n", "a".repeat(30));
    let w = laid(&long, false);
    let end = w.hit([1000.0, w.lines[0].pos[1] + 1.0]);
    assert_eq!((end.off, end.end), (20, true));
    assert_eq!(w.caret(20, true).unwrap().line, 0);
    assert_eq!(w.caret(20, false).unwrap().line, 1);
}

#[test]
fn a_caret_between_paragraphs_gets_a_blank_line_to_sit_on() {
    let src = "one\n\n\n\ntwo\n";
    let l = live(src, 5, 5, &mut ShapeCache::default());
    assert_eq!(l.paras.len(), 3);
    let c = l.caret(5, false).unwrap();
    assert!(c.y > l.lines[0].pos[1] && c.y < l.lines[2].pos[1]);
    let empty = live("", 0, 0, &mut ShapeCache::default());
    assert_eq!(empty.lines.len(), 1);
}

#[test]
fn rects_cover_a_selection_across_lines_and_pages() {
    let src = format!("{}\n\n{}\n", "a".repeat(20 * 6), "b".repeat(10));
    let l = live(&src, 0, src.len() - 1, &mut ShapeCache::default());
    let r = l.rects(5..src.len() - 3);
    assert_eq!(r.len(), l.lines.len());
    assert_eq!(r[0].1[0], 20.0 + 5.0 * 8.0);
    assert_eq!(r.iter().map(|r| r.0).collect::<Vec<_>>(), l.lines.iter().map(|l| l.band).collect::<Vec<_>>());
    assert!(l.rects(5..5).is_empty());
}

#[test]
fn a_keystroke_reshapes_only_the_edited_paragraph() {
    use std::cell::Cell;
    struct Count(Cell<usize>);
    impl Shaper for Count {
        fn shape(&self, t: &str, r: &[(usize, Style)], s: f32, h: f32, w: f32) -> Vec<ShapedLine> {
            self.0.set(self.0.get() + 1);
            Fake.shape(t, r, s, h, w)
        }
    }
    let g = Geometry { width: 200.0, page_h: 200.0, margin: 20.0, continuous: false };
    let (shaper, mut cache) = (Count(Cell::new(0)), ShapeCache::default());
    let a = "one\n\ntwo\n\nthree\n";
    layout(parse_live(a, 0, 0), &[], &g, &shaper, &mut cache);
    assert_eq!(shaper.0.get(), 3);
    let b = "one\n\ntwox\n\nthree\n";
    layout(parse_live(b, 8, 8), &[], &g, &shaper, &mut cache);
    assert_eq!(shaper.0.get(), 4);
    layout(parse_live(b, 8, 8), &[], &g, &shaper, &mut cache);
    assert_eq!(shaper.0.get(), 4);
}

#[test]
fn page_numbers_sit_centred_on_the_bottom_margin_baseline_of_each_sheet() {
    let src = format!("{}\n\n{PAGE_BREAK}\n\nb\n", "a");
    let g = Geometry { width: 200.0, page_h: 200.0, margin: 20.0, continuous: false };
    let mut l = layout(parse(&src), &[], &g, &Fake, &mut ShapeCache::default());
    number_pages(&mut l, &g, &Fake);
    let nums: Vec<_> = l.numbers.iter().map(|n| (n.band, n.runs[0].text.as_str(), n.pos[0], n.pos[1] + n.runs[0].glyphs[0].pos[1])).collect();
    assert_eq!(nums, [(0, "1", 97.0, 190.0), (1, "2", 97.0, 190.0 + 200.0 + Page::GAP)]);
    let mut c = layout(parse(&src), &[], &Geometry { continuous: true, ..g }, &Fake, &mut ShapeCache::default());
    number_pages(&mut c, &Geometry { continuous: true, ..g }, &Fake);
    assert!(c.numbers.is_empty());
}
