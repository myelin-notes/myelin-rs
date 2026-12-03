use editor::blocks::page::{
    edit::diff,
    layout::{Geometry, Glyph, Laid, ShapeCache, ShapedLine, ShapedRun, Shaper, layout, number_pages},
    markdown::{PAGE_BREAK, Role, Style, parse, parse_live},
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
    assert_eq!(texts, ["# Title", "Some **bold** text", "- item"]);
}

#[test]
fn caret_and_hit_round_trip_on_every_offset_across_pages() {
    let src = format!("# Head\n\n{}\n\n- a **b** c\n- second\n\n{PAGE_BREAK}\n\n> quoted `code`\n", "word ".repeat(120));
    let l = live(&src, 0, src.len(), &mut ShapeCache::default());
    assert!(l.pages > 1);
    for p in &l.paras {
        for o in p.src.clone().filter(|o| src.is_char_boundary(*o)) {
            let c = l.caret(o, false).unwrap();
            let hit = l.hit([c.x + 0.5, c.y + c.h / 2.0]);
            assert_eq!(hit.off, o, "offset {o} in {:?}", p.text);
        }
    }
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
