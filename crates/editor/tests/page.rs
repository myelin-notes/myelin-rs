use editor::blocks::page::{
    edit::{diff, map_caret},
    layout::{Geometry, Glyph, Laid, ShapedLine, ShapedRun, Shaper, layout},
    markdown::{PAGE_BREAK, Role, Style, parse},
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
fn caret_follows_edits_around_it() {
    let old = "hello world";
    assert_eq!(map_caret(old, "hello big world", 11), 15);
    assert_eq!(map_caret(old, "hello big world", 3), 3);
    assert_eq!(map_caret(old, "hello big world", 6), 6);
    // Inside a replaced region the caret lands after the new text.
    assert_eq!(map_caret(old, "hello there", 8), 11);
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
            lines.push(ShapedLine { text: start..end, width: (end - start) as f32 * cw, runs: vec![ShapedRun { font: 0, text: start..end, glyphs }] });
            start = end + text[end..].starts_with('\n') as usize;
        }
        lines
    }
}

fn laid(src: &str, continuous: bool) -> Laid {
    layout(&parse(src), &Geometry { width: 200.0, page_h: 200.0, margin: 20.0, continuous }, &Fake)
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
    let long = laid(&"word\n\n".repeat(30), true);
    assert!(long.height > 200.0 && long.lines.len() == 30);
}
