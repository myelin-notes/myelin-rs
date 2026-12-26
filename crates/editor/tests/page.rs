mod common;

use common::{G, Mono, layout, node, nodes, paras};
use editor::blocks::page::{
    layout::{Geometry, Laid, ShapeCache, ShapedLine, Shaper, layout_gaps, number_pages},
    paginate::{At, Item, paginate},
    para::{INDENT, Role, Style, paras as to_paras},
};
use myelin_core::{
    block::Page,
    node::{Kind, Marks, Node, Pos},
};

fn item(gap: f32, lines: &[f32]) -> Item {
    Item {
        gap,
        lines: lines.to_vec(),
        keep_next: false,
        page_break: false,
    }
}

fn pages(f: &editor::blocks::page::paginate::Flow) -> Vec<Vec<u32>> {
    f.at.iter()
        .map(|l| l.iter().map(|a| a.page).collect())
        .collect()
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
    let f = paginate(
        &[item(0.0, &[90.0]), item(10.0, &[20.0, 20.0])],
        100.0,
        true,
    );
    assert_eq!(pages(&f), [vec![0], vec![1, 1]]);
    assert_eq!(f.at[1][0].y, 0.0);
}

#[test]
fn explicit_break_starts_a_page_but_never_an_empty_one() {
    let brk = Item {
        gap: 0.0,
        lines: Vec::new(),
        keep_next: false,
        page_break: true,
    };
    let mk = |first_break: bool| {
        let mut v = Vec::new();
        if first_break {
            v.push(Item {
                gap: 0.0,
                lines: Vec::new(),
                keep_next: false,
                page_break: true,
            });
        }
        v.extend([
            item(0.0, &[10.0]),
            Item {
                gap: 0.0,
                lines: Vec::new(),
                keep_next: false,
                page_break: true,
            },
            item(8.0, &[10.0]),
        ]);
        v
    };
    assert_eq!(paginate(&mk(false), 100.0, true).pages, 2);
    assert_eq!(paginate(&mk(true), 100.0, true).pages, 2);
    let trailing = paginate(&[item(0.0, &[10.0]), brk], 100.0, true);
    assert_eq!(trailing.pages, 1);
}

#[test]
fn line_taller_than_a_page_spans_pages_and_the_next_block_follows_it() {
    let f = paginate(
        &[item(0.0, &[10.0]), item(0.0, &[250.0]), item(4.0, &[10.0])],
        100.0,
        true,
    );
    assert_eq!(f.at[1][0], At { page: 1, y: 0.0 });
    assert_eq!(f.at[2][0], At { page: 3, y: 54.0 });
    assert_eq!(f.pages, 4);
}

#[test]
fn heading_stays_with_its_first_following_line() {
    let heading = Item {
        keep_next: true,
        ..item(0.0, &[30.0])
    };
    let f = paginate(
        &[
            item(0.0, &[60.0]),
            Item {
                gap: 10.0,
                ..heading
            },
            item(5.0, &[20.0]),
        ],
        100.0,
        true,
    );
    assert_eq!(pages(&f), [vec![0], vec![1], vec![1]]);
    let fits = paginate(
        &[
            item(0.0, &[30.0]),
            Item {
                gap: 10.0,
                ..Item {
                    keep_next: true,
                    ..item(0.0, &[30.0])
                }
            },
            item(5.0, &[20.0]),
        ],
        100.0,
        true,
    );
    assert_eq!(fits.pages, 1);
}

#[test]
fn continuous_ignores_breaks_and_keeps_one_page() {
    let brk = Item {
        gap: 0.0,
        lines: Vec::new(),
        keep_next: false,
        page_break: true,
    };
    let f = paginate(
        &[item(0.0, &[60.0; 5]), brk, item(7.0, &[10.0])],
        100.0,
        false,
    );
    assert_eq!((f.pages, f.end), (1, 317.0));
}

fn at(node: usize, at: usize) -> Pos {
    Pos { node, at }
}

fn lay(nodes: &[Node], continuous: bool) -> Laid {
    layout(nodes, &Geometry { continuous, ..G }, &Mono)
}

fn marked(i: u32, kind: Kind, text: &str, marks: Vec<(usize, Marks)>) -> Node {
    Node {
        marks,
        ..node(i, kind, text)
    }
}

#[test]
fn nodes_become_paras_with_runs_markers_and_numbers() {
    let bold = Marks {
        bold: true,
        ..Marks::default()
    };
    let code = Marks {
        code: true,
        ..Marks::default()
    };
    let link = Marks { ..Marks::default() }.with(|e| e.link = Some("u".into()));
    let ns = vec![
        node(0, Kind::Heading(1), "Title"),
        marked(
            1,
            Kind::Para,
            "Some bold and code!",
            vec![
                (5, Marks::default()),
                (4, bold.clone()),
                (5, Marks::default()),
                (4, code),
                (1, link),
            ],
        ),
        node(2, Kind::Bullet { level: 0 }, "one"),
        node(3, Kind::Bullet { level: 1 }, "two"),
        node(4, Kind::Ordered { level: 0, start: 1 }, "a"),
        node(5, Kind::Ordered { level: 0, start: 1 }, "b"),
        node(6, Kind::Ordered { level: 1, start: 1 }, "x"),
        node(7, Kind::Ordered { level: 1, start: 1 }, "y"),
        node(8, Kind::Ordered { level: 0, start: 1 }, "c"),
        node(9, Kind::Para, "p"),
        node(10, Kind::Ordered { level: 0, start: 1 }, "d"),
        node(
            11,
            Kind::Task {
                level: 0,
                checked: true,
            },
            "t",
        ),
        node(
            12,
            Kind::Task {
                level: 0,
                checked: false,
            },
            "u",
        ),
    ];
    let ps = to_paras(&ns);
    assert_eq!(ps.len(), ns.len());
    assert_eq!(
        (
            ps[0].role,
            ps[0].text.as_str(),
            ps[0].runs.iter().all(|r| r.1.display && !r.1.bold)
        ),
        (Role::Heading(1), "Title", true)
    );
    assert!(ps[0].size > ps[1].size);
    let runs: Vec<_> = ps[1]
        .runs
        .iter()
        .map(|(n, s)| (*n, s.bold, s.mono, s.link))
        .collect();
    assert_eq!(
        runs,
        [
            (5, false, false, false),
            (4, true, false, false),
            (5, false, false, false),
            (4, false, true, false),
            (1, false, false, true)
        ]
    );
    let markers: Vec<_> = ps.iter().map(|p| p.marker.as_deref()).collect();
    let (dot, box_on, box_off) = (Some("\u{2022}"), Some("\u{2611}"), Some("\u{2610}"));
    assert_eq!(
        markers,
        [
            None,
            None,
            dot,
            dot,
            Some("1."),
            Some("2."),
            Some("1."),
            Some("2."),
            Some("3."),
            None,
            Some("1."),
            box_on,
            box_off
        ]
    );
    assert_eq!((ps[2].indent, ps[3].indent), (INDENT, 2.0 * INDENT));
    // Items sit close together; the last one of a run spaces like a paragraph.
    assert!(
        ps[2].bottom < ps[1].bottom
            && ps[8].bottom == ps[1].bottom
            && ps[11].bottom < ps[12].bottom
    );
}

#[test]
fn an_inline_formula_is_one_object_byte_in_the_text_and_its_own_run() {
    let n = Node {
        objects: vec![(1, "x".into())],
        ..marked(0, Kind::Para, "a\u{1}b", vec![(3, Marks::default())])
    };
    let p = &to_paras(&[n])[0];
    assert_eq!(p.text, "a\u{1}b");
    assert_eq!(
        p.runs.iter().map(|r| (r.0, r.1.obj)).collect::<Vec<_>>(),
        [(1, 0), (1, 1), (1, 0)]
    );
    assert_eq!((p.objects[0].at, p.objects[0].latex.as_str()), (1, "x"));
}

#[test]
fn plain_quote_nodes_share_a_bar_and_callouts_stay_apart() {
    let q = |i, callout: Option<&str>| {
        node(
            i,
            Kind::Quote {
                callout: callout.map(Into::into),
            },
            "q",
        )
    };
    let ps = to_paras(&[
        q(0, None),
        q(1, None),
        q(2, Some("warning")),
        q(3, Some("warning")),
        node(4, Kind::Para, "p"),
    ]);
    assert_eq!(
        (
            ps[0].bottom,
            ps[1].bottom == ps[4].bottom,
            ps[2].bottom == ps[4].bottom
        ),
        (0.0, true, true)
    );
    assert_eq!(
        (ps[2].callout, ps[0].callout, ps[0].quote),
        (Some(3), None, 1)
    );
}

#[test]
fn layout_paginates_wrapped_lines_and_keeps_spans() {
    // 160 wide content / 8 per char = 20 chars per line; 160 tall content / 26 per line = 6 lines per page.
    let (a, b) = ("a".repeat(20 * 5), "b".repeat(20 * 3));
    let l = lay(&paras(&[&a, &b]), false);
    assert_eq!(l.pages, 2);
    assert_eq!(l.lines.len(), 8);
    let pages: Vec<u32> = l.lines.iter().map(|l| l.band).collect();
    assert_eq!(pages, [0, 0, 0, 0, 0, 1, 1, 1]);
    assert_eq!(l.height, 2.0 * 200.0 + Page::GAP);
    assert_eq!(l.lines[5].pos, [20.0, 200.0 + Page::GAP + 20.0]);
    assert_eq!(
        l.lines
            .iter()
            .map(|x| (x.para, x.span.len()))
            .collect::<Vec<_>>(),
        [vec![(0, 20); 5], vec![(1, 20); 3]].concat()
    );
    assert_eq!(l.bands, [0..5, 5..8]);
}

#[test]
fn layout_page_break_and_continuous_height() {
    let ns = nodes(&[
        (Kind::Para, "first"),
        (Kind::Break, ""),
        (Kind::Para, "second"),
    ]);
    let l = lay(&ns, false);
    assert_eq!(
        (
            l.pages,
            l.lines.iter().map(|l| (l.band, l.para)).collect::<Vec<_>>()
        ),
        (2, vec![(0, 0), (1, 2)])
    );
    let c = lay(&ns, true);
    assert_eq!(c.pages, 1);
    assert!(c.lines.iter().all(|l| l.pos[1] < 200.0));
    let long = lay(&paras(&["word"; 30]), true);
    assert!(long.height > 200.0 && long.lines.len() == 30);
}

#[test]
fn an_empty_node_still_lays_out_a_line_for_the_caret() {
    let l = lay(&paras(&["a", "", "b"]), false);
    assert_eq!(
        l.lines
            .iter()
            .map(|x| (x.para, x.span.clone()))
            .collect::<Vec<_>>(),
        [(0, 0..1), (1, 0..0), (2, 0..1)]
    );
}

#[test]
fn a_code_block_has_a_language_chip_in_its_header_that_is_found_by_a_point() {
    let code = |i, lang: &str, t| {
        node(
            i,
            Kind::Code {
                lang: lang.into(),
                id: None,
            },
            t,
        )
    };
    let ns = vec![
        code(0, "javascript", "let a;\nlet b;"),
        code(1, "py", "x"),
        code(2, "", "y"),
        node(3, Kind::Mermaid, "m"),
        node(4, Kind::Para, "plain"),
    ];
    let l = lay(&ns, false);
    // Every code block has one, whatever its language, and nothing else does.
    assert_eq!(
        l.chips.iter().map(|c| c.para).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    // It names the language by its label, an alias as written, and none as plain text.
    let label = |c: &editor::blocks::page::layout::Chip| {
        l.lines
            .iter()
            .find(|x| x.para == c.para)
            .unwrap()
            .runs
            .last()
            .unwrap()
            .text
            .clone()
    };
    assert_eq!(
        l.chips.iter().map(label).collect::<Vec<_>>(),
        ["JavaScript", "py", "Plain text"]
    );
    for c in &l.chips {
        // In the header above the block's first line, inside the block's left edge, and in the frame band of that line.
        let line = l.lines.iter().find(|x| x.para == c.para).unwrap();
        assert!(
            c.rect[1] + c.rect[3] <= line.pos[1] && c.rect[1] >= line.pos[1] - 40.0,
            "{c:?} {:?}",
            line.pos
        );
        assert!(c.rect[0] > 20.0 && c.rect[0] < 40.0);
        assert_eq!(c.band, line.band);
        let mid = [c.rect[0] + c.rect[2] / 2.0, c.rect[1] + c.rect[3] / 2.0];
        assert_eq!(l.chip_at(mid).map(|h| h.para), Some(c.para));
        // Just outside misses, on each side.
        for miss in [
            [c.rect[0] - 1.0, mid[1]],
            [mid[0], c.rect[1] - 1.0],
            [c.rect[0] + c.rect[2], mid[1]],
            [mid[0], c.rect[1] + c.rect[3]],
        ] {
            assert!(l.chip_at(miss).is_none(), "{miss:?}");
        }
    }
    // A chip takes no room: the lines of a block with and without one are where plain paragraphs of the same size would put them.
    let (bare, js) = (
        lay(&[code(0, "", "let a;\nlet b;")], false),
        lay(&[code(0, "js", "let a;\nlet b;")], false),
    );
    assert_eq!(
        bare.lines.iter().map(|x| x.pos[1]).collect::<Vec<_>>(),
        js.lines.iter().map(|x| x.pos[1]).collect::<Vec<_>>()
    );
    assert_eq!(bare.height, js.height);
}

#[test]
fn a_code_block_is_one_box_per_page_with_its_header_kept_at_the_top_of_a_page() {
    let src = (0..12)
        .map(|i| format!("l{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let l = lay(
        &[node(
            0,
            Kind::Code {
                lang: "rust".into(),
                id: None,
            },
            &src,
        )],
        false,
    );
    let boxes: Vec<_> = l
        .decos
        .iter()
        .filter(|d| d.tint == editor::blocks::page::para::CODE_BG)
        .collect();
    let lines: Vec<_> = l.lines.iter().filter(|x| x.para == 0).collect();
    assert!(l.pages > 1);
    assert_eq!(
        boxes.iter().map(|d| d.band).collect::<Vec<_>>(),
        (0..l.pages).collect::<Vec<_>>()
    );
    // The first page's box starts at the content top, its header above the first line rather than dropped like a gap.
    assert_eq!(boxes[0].rect[1], 20.0);
    assert!(lines[0].pos[1] > boxes[0].rect[1] + 30.0);
    for x in &lines {
        let b = boxes.iter().find(|d| d.band == x.band).unwrap();
        assert!(
            b.rect[1] <= x.pos[1] && x.pos[1] + x.h <= b.rect[1] + b.rect[3],
            "{:?} {:?}",
            x.pos,
            b.rect
        );
    }
    let (last, b) = (lines.last().unwrap(), boxes.last().unwrap());
    assert!(
        b.rect[1] + b.rect[3] > last.pos[1] + last.h,
        "bottom padding"
    );
}

#[test]
fn caret_and_hit_round_trip_on_every_offset_across_pages() {
    let long = "word ".repeat(120);
    let ns = nodes(&[
        (Kind::Heading(1), "Head"),
        (Kind::Para, &long),
        (Kind::Bullet { level: 0 }, "a b c"),
        (Kind::Bullet { level: 0 }, "second"),
        (Kind::Break, ""),
        (Kind::Quote { callout: None }, "quoted code"),
        (
            Kind::Code {
                lang: "rs".into(),
                id: None,
            },
            "let x;\n  y",
        ),
        (Kind::Para, ""),
    ]);
    let l = lay(&ns, false);
    assert!(l.pages > 1);
    for (i, n) in ns.iter().enumerate().filter(|(_, n)| n.kind != Kind::Break) {
        for o in (0..=n.text.len()).filter(|o| n.text.is_char_boundary(*o)) {
            let c = l.caret(at(i, o), false).unwrap();
            let hit = l.hit([c.x + 0.5, c.y + c.h / 2.0]);
            assert_eq!(hit.pos, at(i, o), "offset {o} in {:?}", n.text);
        }
    }
}

#[test]
fn a_wrapped_lines_end_and_the_next_lines_start_are_one_offset_and_the_hit_says_which_side() {
    let l = lay(&paras(&[&"a".repeat(30)]), false);
    let end = l.hit([1000.0, l.lines[0].pos[1] + 1.0]);
    assert_eq!((end.pos, end.end), (at(0, 20), true));
    assert_eq!(l.caret(at(0, 20), true).unwrap().line, 0);
    assert_eq!(l.caret(at(0, 20), false).unwrap().line, 1);
}

#[test]
fn rects_cover_a_selection_across_lines_nodes_and_pages() {
    let l = lay(&paras(&[&"a".repeat(20 * 6), &"b".repeat(10)]), false);
    let r = l.rects(at(0, 5), at(1, 7));
    assert_eq!(r.len(), l.lines.len());
    assert_eq!(r[0].1[0], 20.0 + 5.0 * 8.0);
    assert_eq!(
        r.iter().map(|r| r.0).collect::<Vec<_>>(),
        l.lines.iter().map(|l| l.band).collect::<Vec<_>>()
    );
    assert!(l.rects(at(0, 5), at(0, 5)).is_empty());
}

#[test]
fn a_selection_covers_a_picture_or_table_once_it_starts_on_it_or_passes_it() {
    let ns = nodes(&[
        (Kind::Para, "x"),
        (
            Kind::Figure {
                src: "s".into(),
                alt: String::new(),
                width: None,
                aspect: None,
                caption: String::new().into(),
            },
            "",
        ),
        (Kind::Para, "y"),
    ]);
    let l = lay(&ns, false);
    let picture = l.objects[0].rect;
    let covers = |a: Pos, b: Pos| l.rects(a, b).iter().any(|r| r.1 == picture);
    assert!(covers(at(0, 0), at(2, 1)));
    assert!(
        covers(at(1, 0), at(1, 0)),
        "the caret on a picture is the picture selected"
    );
    assert!(covers(at(1, 0), at(2, 0)));
    assert!(
        !covers(at(0, 0), at(1, 0)),
        "a range that only reaches the picture's start leaves it out"
    );
}

#[test]
fn vertical_steps_cross_nodes_and_stop_at_pictures_but_skip_page_breaks() {
    let fig = Kind::Figure {
        src: "s".into(),
        alt: String::new(),
        width: None,
        aspect: None,
        caption: String::new().into(),
    };
    let ns = nodes(&[
        (Kind::Para, &"a".repeat(30)),
        (fig, ""),
        (Kind::Break, ""),
        (Kind::Para, "bb"),
    ]);
    let l = lay(&ns, false);
    // Inside a wrapped node the next line comes first.
    assert_eq!(
        l.step_line(at(0, 3), false, 44.0, false).unwrap().pos,
        at(0, 23)
    );
    // Past the last line: the picture as a whole, then the text after the break at the goal x.
    assert_eq!(
        l.step_line(at(0, 23), false, 44.0, false).unwrap().pos,
        at(1, 0)
    );
    assert_eq!(
        l.step_line(at(1, 0), false, 44.0, false).unwrap().pos,
        at(3, 2)
    );
    assert_eq!(
        l.step_line(at(3, 1), false, 20.0, true).unwrap().pos,
        at(1, 0)
    );
    assert_eq!(
        l.step_line(at(1, 0), false, 20.0, true).unwrap().pos,
        at(0, 20)
    );
    assert!(
        l.step_line(at(0, 3), false, 20.0, true).is_none()
            && l.step_line(at(3, 1), false, 20.0, false).is_none()
    );
}

#[test]
fn an_edit_reshapes_only_the_node_it_changed() {
    use std::cell::Cell;
    struct Count(Cell<usize>);
    impl Shaper for Count {
        fn shape(
            &self,
            t: &str,
            r: &[(usize, Style)],
            s: f32,
            h: f32,
            w: f32,
        ) -> Vec<ShapedLine> {
            self.0.set(self.0.get() + 1);
            Mono.shape(t, r, s, h, w)
        }
    }
    let (shaper, mut cache) = (Count(Cell::new(0)), ShapeCache::default());
    let mut ns = paras(&["one", "two", "three"]);
    let mut run = |ns: &[Node], g: &Geometry| {
        layout_gaps(ns, g, &[], &shaper, &mut cache);
        shaper.0.take()
    };
    assert_eq!(run(&ns, &G), 3);
    assert_eq!(run(&ns, &G), 0, "unchanged nodes are not shaped again");
    (ns[1].text, ns[1].rev) = ("twox".into(), 2);
    assert_eq!(run(&ns, &G), 1, "the edited node only");
    ns.insert(0, node(9, Kind::Para, "new"));
    assert_eq!(run(&ns, &G), 1, "a node that moved keeps its shape");
    assert_eq!(
        run(&ns, &Geometry { width: 300.0, ..G }),
        4,
        "a new width shapes everything"
    );
    ns.remove(0);
    assert_eq!(
        run(&ns, &Geometry { width: 300.0, ..G }),
        0,
        "removing a node shapes nothing"
    );
}

#[test]
fn page_numbers_sit_centred_on_the_bottom_margin_baseline_of_each_sheet() {
    let ns = nodes(&[(Kind::Para, "a"), (Kind::Break, ""), (Kind::Para, "b")]);
    let mut l = layout(&ns, &G, &Mono);
    number_pages(&mut l, &G, &Mono);
    let nums: Vec<_> = l
        .numbers
        .iter()
        .map(|n| {
            (
                n.band,
                n.runs[0].text.as_str(),
                n.pos[0],
                n.pos[1] + n.runs[0].glyphs[0].pos[1],
            )
        })
        .collect();
    assert_eq!(
        nums,
        [
            (0, "1", 97.0, 190.0),
            (1, "2", 97.0, 190.0 + 200.0 + Page::GAP)
        ]
    );
    let g = Geometry {
        continuous: true,
        ..G
    };
    let mut c = layout(&ns, &g, &Mono);
    number_pages(&mut c, &g, &Mono);
    assert!(c.numbers.is_empty());
}
