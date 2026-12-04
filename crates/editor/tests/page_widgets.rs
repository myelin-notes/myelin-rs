use std::sync::Arc;

use editor::blocks::page::{
    highlight::{KEYWORD, LANGUAGES, highlight, label, options, supports},
    layout::{Geometry, Glyph, Laid, Measure, ObjKind, ShapeCache, ShapedLine, ShapedRun, Shaper, layout},
    markdown::{CALLOUT_TINT, Para, Role, Style, Widget, callout_marker, parse, parse_live},
    slash,
};

/// Eight wide per character at size 16 (inline objects take their own advance), greedy wrap at any character; mermaid and images measure fixed sizes.
struct Mono;

impl Shaper for Mono {
    fn shape(&self, text: &str, runs: &[(usize, Style)], size: f32, line_h: f32, width: f32) -> Vec<ShapedLine> {
        let style_at = |at: usize| {
            let mut end = 0;
            runs.iter().find(|(n, _)| {
                end += n;
                at < end
            })
            .map_or(Style::default(), |r| r.1)
        };
        let adv = |at: usize| match style_at(at).obj {
            0 => size / 2.0,
            q => f32::from(q) / 4.0,
        };
        let (mut lines, mut start) = (Vec::new(), 0);
        while start < text.len() {
            let (mut end, mut x) = (start, 0.0);
            for (i, c) in text[start..].char_indices() {
                let at = start + i;
                if c == '\n' || (x + adv(at) > width && end > start) {
                    break;
                }
                x += adv(at);
                end = at + c.len_utf8();
            }
            let mut x = 0.0;
            let mut stops = Vec::new();
            for (i, c) in text[start..end].char_indices() {
                stops.push((start + i, x));
                x += adv(start + i);
                let _ = c;
            }
            stops.push((end, x));
            let glyphs = stops[..stops.len() - 1].iter().map(|s| Glyph { id: 1, pos: [s.1, line_h * 0.8] }).collect();
            lines.push(ShapedLine { text: start..end, width: x, runs: vec![ShapedRun { font: 0, style: Style::default(), text: start..end, glyphs }], stops });
            start = end + usize::from(text[end..].starts_with('\n'));
        }
        lines
    }

    fn measure(&self, w: &Widget) -> Measure {
        match w {
            Widget::Mermaid(s) if s.contains("bad") => Measure::Failed,
            Widget::Mermaid(s) if s.contains("tall") => Measure::Size([100.0, 900.0]),
            Widget::Mermaid(s) if s.contains("big") => Measure::Size([100.0, 130.0]),
            Widget::Mermaid(_) => Measure::Size([100.0, 100.0]),
            Widget::Figure { src, .. } if src == "blob:missing" => Measure::Failed,
            Widget::Figure { .. } => Measure::Size([400.0, 200.0]),
            Widget::Math(_) => Measure::Pending,
        }
    }
}

fn laid(src: &str, width: f32) -> Laid {
    layout(parse(src), &[], &Geometry { width, page_h: 200.0, margin: 20.0, continuous: false }, &Mono, &mut ShapeCache::default())
}

fn objects(src: &str) -> Vec<(usize, String)> {
    parse(src).into_iter().flat_map(|p| p.objects).map(|o| (o.at, o.latex)).collect()
}

#[test]
fn inline_math_follows_the_ts_delimiter_rules() {
    let math = |s: &str| objects(s).into_iter().map(|o| o.1).collect::<Vec<_>>();
    assert_eq!(math("a $x^2$ b"), ["x^2"]);
    assert_eq!(math("$a$ and $b$"), ["a", "b"]);
    assert_eq!(math("the $*$ and $a_1$ stay math"), ["*", "a_1"]);
    // Whitespace after the opening or before the closing `$` is currency, not math.
    assert!(math("cost $5 and $10").is_empty());
    assert!(math("$ x$").is_empty());
    assert!(math("$x $").is_empty());
    assert!(math(r"price \$5 or \$6").is_empty());
    // `$$` is block syntax: mid-line it stays text.
    assert!(math("a $$x$$ b").is_empty());
    assert!(math("$a\nb$").is_empty());
    // Source that does not lay out stays visible.
    assert!(math(r"$\frac{$").is_empty());
    assert_eq!(parse(r"$\frac{$")[0].text, r"$\frac{$");
    let p = &parse("a $x$ b")[0];
    assert_eq!(p.text, "a \u{a0} b");
    assert_eq!(p.objects[0].at, 2);
}

#[test]
fn inline_math_is_an_object_of_measured_width_that_wraps_with_the_text() {
    let src = "aaaaaaaaaa $x^2+y^2=z^2$ b";
    let wide = laid(src, 440.0);
    assert_eq!(wide.lines.len(), 1);
    let obj = &wide.objects[0];
    let ObjKind::Math { display, .. } = &obj.kind else { panic!() };
    assert!(!display);
    let q = wide.paras[0].runs.iter().find(|r| r.1.obj != 0).unwrap().1.obj;
    assert!((obj.rect[2] - f32::from(q) / 4.0).abs() <= 0.25 && obj.rect[2] > 20.0);
    // It sits where its placeholder's caret stop is: ten letters and a space (8 each) in.
    assert_eq!(obj.rect[0], wide.lines[0].pos[0] + 88.0);
    // Narrow: the 88px of text fits, the formula does not, so it starts the next line.
    let narrow = laid(src, 140.0);
    assert!(narrow.lines.len() >= 2);
    let obj = &narrow.objects[0];
    assert_eq!(obj.rect[0], narrow.lines[1].pos[0]);
    assert!(obj.rect[1] > narrow.lines[0].pos[1] && obj.rect[1] < narrow.lines[1].pos[1] + narrow.lines[1].h);
    // The wrapped line's source range still covers the whole formula.
    assert!(src[narrow.lines[1].src.clone()].starts_with("$x^2"));
}

#[test]
fn figures_show_their_source_while_the_selection_touches_them_and_formulas_and_diagrams_never_do() {
    let src = "intro\n\n$$\nx^2\n$$\n\n![cat](blob:1-0 \"A cat\")\n\n```mermaid\ngraph TD\n```\n\nouter\n";
    let roles = |ps: &[Para]| ps.iter().map(|p| p.role).collect::<Vec<_>>();
    assert_eq!(roles(&parse(src)), [Role::Body, Role::Widget, Role::Widget, Role::Widget, Role::Body]);
    // A caret in the formula's source is a popover's: the page still draws the formula.
    let inside = src.find("x^2").unwrap() + 1;
    let live = parse_live(src, inside, inside);
    assert_eq!(roles(&live), [Role::Body, Role::Widget, Role::Widget, Role::Widget, Role::Body]);
    assert_eq!(live[1].widget, Some(Widget::Math("x^2".into())));
    // A caret just before a widget's first line, or after its last, touches it too.
    let at_fig = src.find("![cat]").unwrap();
    let live = parse_live(src, at_fig, at_fig);
    assert_eq!(live[2].text, "![cat](blob:1-0 \"A cat\")");
    // So is a diagram, with the caret in its source.
    let at_graph = src.find("graph").unwrap();
    let live = parse_live(src, at_graph, at_graph);
    assert_eq!((roles(&live), live[3].widget.clone()), ([Role::Body, Role::Widget, Role::Widget, Role::Widget, Role::Body].to_vec(), Some(Widget::Mermaid("graph TD".into()))));
    // Selecting across the whole page reveals every widget but formulas and diagrams.
    let all = parse_live(src, 0, src.len());
    assert_eq!(all.iter().filter_map(|p| p.widget.clone()).collect::<Vec<_>>(), [Widget::Math("x^2".into()), Widget::Mermaid("graph TD".into())]);
    // Inline formulas stay pictures in a paragraph that shows its syntax, with the rest of its markup visible.
    let src = "a $x$ **b**\n\nc $y$ d\n";
    let live = parse_live(src, 3, 3);
    assert_eq!((live[0].text.as_str(), live[0].objects.len(), live[1].objects.len()), ("a \u{a0} **b**", 1, 1));
    assert_eq!((live[0].objects[0].at, live[0].objects[0].src.clone()), (2, 2..5));
    assert_eq!(&src[live[0].source_at(2)..live[0].source_at(4)], "$x$");
    assert!(live[0].runs.iter().any(|r| r.1.obj != 0) && live[0].runs.iter().any(|r| r.1.dim));
}

#[test]
fn a_paragraph_that_is_only_an_image_is_a_figure() {
    let ps = parse("![a cat](blob:1-0 \"She said \\\"hi\\\"\")\n");
    assert_eq!(ps.len(), 1);
    assert_eq!(ps[0].widget, Some(Widget::Figure { src: "blob:1-0".into(), alt: "a cat".into(), caption: "She said \"hi\"".into() }));
    let bare = parse("![](/tmp/x.png)");
    assert_eq!(bare[0].widget, Some(Widget::Figure { src: "/tmp/x.png".into(), alt: String::new(), caption: String::new() }));
    // With other text it is link-styled alt text, not a figure.
    let mixed = parse("see ![a cat](blob:1-0) here");
    assert!(mixed[0].widget.is_none());
    assert_eq!(mixed[0].text, "see a cat here");
    assert!(mixed[0].runs.iter().any(|(_, s)| s.link));
    // Text on the next line of the same paragraph is its own paragraph.
    let after = parse("![a](blob:1-0)\nmore text");
    assert_eq!((after.len(), after[0].widget.is_some(), after[1].text.as_str()), (2, true, "more text"));
    assert_eq!(&"![a](blob:1-0)\nmore text"[after[0].src.clone()], "![a](blob:1-0)");
}

#[test]
fn a_callout_is_one_paragraph_with_its_blank_lines_and_a_tinted_marker_and_title() {
    let src = "> [!warning] Heads up\n> first line\n>\n> second\n\n> plain quote\n";
    let ps = parse(src);
    assert_eq!(ps.len(), 2);
    assert_eq!(ps[0].text, "[!warning] Heads up\nfirst line\n\nsecond");
    let tint = CALLOUT_TINT + 3;
    let runs: Vec<_> = ps[0].runs.iter().map(|(n, s)| (*n, s.tint, s.dim, s.bold)).collect();
    assert_eq!(runs, [(10, tint, true, false), (9, tint, false, true), (19, 0, false, false)]);
    assert_eq!((ps[0].callout, ps[0].quote), (Some(3), 1));
    assert_eq!((ps[1].callout, ps[1].quote, ps[1].text.as_str()), (None, 1, "plain quote"));
    assert_eq!(callout_marker("[!tip]- Folded"), Some(("tip", 7)));
    assert_eq!(callout_marker("[!my-type_2]"), Some(("my-type_2", 12)));
    assert_eq!(callout_marker("[!] x"), None);
    assert_eq!(callout_marker("[ !note]"), None);
    // The callout survives its paragraph being revealed, one source line per text line and no `> `.
    let live = parse_live(src, 5, 5);
    assert_eq!(live[0].callout, Some(3));
    assert_eq!(live[0].text, "[!warning] Heads up\nfirst line\n\nsecond");
    assert_eq!(live[1].text, "plain quote");
}

#[test]
fn plain_quote_lines_join_with_a_space_and_the_prefix_is_never_part_of_the_text() {
    let src = ">a\n>   b\n> c\n";
    let p = &parse(src)[0];
    assert_eq!(p.text, "a b c");
    assert_eq!((p.src.clone(), p.source_at(0)), (0..src.len() - 1, 1));
    // Offsets in a continuation line land in that line's content, not on a neighbour.
    assert_eq!(&src[p.source_at(2)..p.source_at(3)], "b");
    assert_eq!(&src[p.source_at(4)..p.source_at(5)], "c");
    // The hidden prefix of line 2 maps to the start of its text.
    assert_eq!(p.rendered_at(src.find(">   b").unwrap()), 2);
}

#[test]
fn a_callout_with_a_trailing_empty_line_still_lays_out_a_line_for_the_caret() {
    let src = "> [!note]\n> body\n> ";
    let ps = parse(src);
    assert_eq!((ps.len(), ps[0].text.as_str(), ps[0].src.clone()), (1, "[!note]\nbody\n", 0..src.len()));
    let l = laid(src, 200.0);
    assert_eq!(l.lines.len(), 3);
    assert_eq!(l.lines[2].src, src.len()..src.len());
    // The caret on the empty last line, and not on the line above it.
    let c = l.caret(src.len(), false).unwrap();
    assert_eq!((c.line, c.y), (2, l.lines[2].pos[1]));
    let live = parse_live(src, src.len(), src.len());
    assert_eq!(live[0].text, "[!note]\nbody\n");
}

#[test]
fn underline_marks_pair_up_within_a_paragraph_only() {
    let p = &parse("a <u>under</u> b")[0];
    assert_eq!(p.text, "a under b");
    let runs: Vec<_> = p.runs.iter().map(|(n, s)| (*n, s.underline)).collect();
    assert_eq!(runs, [(2, false), (5, true), (2, false)]);
    let ps = parse("<u>open\n\nnext");
    assert!(ps[1].runs.iter().all(|(_, s)| !s.underline));
    let src = "x <u>y</u> z";
    let live = &parse_live(src, 3, 3)[0];
    assert_eq!(live.text, src);
    assert_eq!(live.runs.iter().filter(|(_, s)| s.underline).map(|r| r.0).sum::<usize>(), 1);
    assert!(live.runs.iter().any(|(n, s)| *n == 3 && s.dim));
}

#[test]
fn every_language_the_chip_lists_is_one_the_tokenizer_knows_and_the_menu_never_rewrites_a_fence() {
    // A digit is a token in every language that is not plain text.
    for (name, value) in LANGUAGES {
        assert!(supports(value) && highlight(value, "1").iter().any(|s| s.1 != 0), "{name}: {value}");
        assert_eq!(label(value), *name);
    }
    assert!(!supports("whatever") && highlight("whatever", "1").iter().all(|s| s.1 == 0));
    let sorted: Vec<_> = LANGUAGES.iter().map(|l| l.0.to_ascii_lowercase()).collect();
    assert!(sorted.windows(2).all(|w| w[0] < w[1]), "by label, once each");
    let mut values: Vec<_> = LANGUAGES.iter().map(|l| l.1).collect();
    values.sort_unstable();
    values.dedup();
    assert_eq!(values.len(), LANGUAGES.len());

    // Plain text first, Mermaid in its place by label, and a value the list does not have (an alias, an unknown language) last.
    let rows = options("");
    let labels: Vec<_> = rows.iter().map(|r| r.0).collect();
    assert_eq!((labels[0], rows[0].1), ("Plain text", ""));
    let at = labels.iter().position(|l| *l == "Mermaid").unwrap();
    assert_eq!((labels[at - 1], labels[at + 1], rows[at].1), ("Lua", "Objective-C", "mermaid"));
    assert_eq!(rows.len(), LANGUAGES.len() + 2);
    for current in ["py", "Python", "klingon"] {
        let rows = options(current);
        assert_eq!((rows.len(), rows.last().copied()), (LANGUAGES.len() + 3, Some((current, current))));
        assert_eq!(label(current), current);
    }
    assert_eq!(options("rust").len(), LANGUAGES.len() + 2);
    assert_eq!((label(""), label("rust")), ("Plain text", "Rust"));
}

#[test]
fn highlight_is_cached_per_language_and_source() {
    let src = "fn main() {\n    let x = 1; // done\n}\n";
    let a = highlight("rust", src);
    assert!(Arc::ptr_eq(&a, &highlight("rust", src)));
    assert!(!Arc::ptr_eq(&a, &highlight("rust", &format!("{src} "))));
    assert!(!Arc::ptr_eq(&a, &highlight("js", src)));
    assert_eq!(a.iter().map(|s| s.0).sum::<usize>(), src.len());
    assert_eq!(a[0], (2, KEYWORD));
    // Highlighting survives into the parsed code block and drops with the fence into a widget for mermaid.
    let p = &parse("```rust\nfn a() {}\n```\n")[0];
    assert_eq!((p.role, p.lang.as_deref(), p.text.as_str()), (Role::Code, Some("rust"), "fn a() {}"));
    assert_eq!(p.runs[0].1.tint, KEYWORD);
    assert_eq!(p.runs.iter().map(|r| r.0).sum::<usize>(), p.text.len());
}

#[test]
fn a_diagram_that_does_not_render_keeps_its_stand_in_and_its_source_hidden_with_the_caret_in_it() {
    let src = "a\n\n```mermaid\nbad\n```\n";
    let body = src.find("bad").unwrap()..src.find("bad").unwrap() + 3;
    for head in [0, body.start + 1] {
        let l = layout(parse_live(src, head, head), &[], &Geometry { width: 200.0, page_h: 200.0, margin: 20.0, continuous: false }, &Mono, &mut ShapeCache::default());
        let o = l.objects.iter().find(|o| o.edit.is_some()).unwrap();
        assert_eq!((o.kind.clone(), o.edit.clone()), (ObjKind::Missing, Some(body.clone())), "caret at {head}");
        assert!(l.paras.iter().all(|p| !p.text.contains("```") && !p.text.contains("bad")), "caret at {head}");
        // The picture's line is the body, where the caret of its popover is; it is found there and the popover is the diagram's.
        assert!(l.lines.iter().any(|x| x.src == body));
        assert_eq!(l.picture_at([o.rect[0] + 1.0, o.rect[1] + 1.0]), Some(body.clone()));
    }
}

#[test]
fn widgets_are_unbreakable_blocks_scaled_to_a_page() {
    // Content is 160 x 160. A line of text, then a 130-tall diagram: 8 + 130 + 8 does not fit in the 120 left, so it moves whole.
    let l = laid("text\n\n```mermaid\nbig\n```\n\nafter\n", 200.0);
    let diagram = &l.objects[0];
    assert_eq!((l.pages, diagram.band), (3, 1));
    assert_eq!(diagram.rect[1], 200.0 + editor_gap() + 20.0 + 8.0);
    // The text stays on page one and `after` does not fit under the diagram.
    assert_eq!((l.lines[0].band, l.lines[2].band), (0, 2));
    // Taller than a page it is scaled down to fit instead of spanning pages.
    let tall = laid("```mermaid\ntall\n```\n", 200.0);
    assert_eq!(tall.pages, 1);
    assert!(tall.objects[0].rect[3] <= 160.0 - 16.0 + 0.01);
    let [w, h] = [tall.objects[0].rect[2], tall.objects[0].rect[3]];
    assert!((w / h - 100.0 / 900.0).abs() < 1e-3);
    // Figures fill the column up to the page's content height, with the caption below.
    let fig = laid("![a](/tmp/a.png \"cap\")\n", 400.0);
    let o = &fig.objects[0];
    assert!(o.rect[2] <= 360.0 && (o.rect[2] / o.rect[3] - 2.0).abs() < 1e-3);
    assert!(fig.lines[0].h > o.rect[3] && !fig.lines[0].runs.is_empty());
    // A missing blob is a placeholder, not a collapsed block.
    let missing = laid("![a](blob:missing)\n", 200.0);
    assert_eq!(missing.objects[0].kind, ObjKind::Missing);
}

fn editor_gap() -> f32 {
    myelin_core::block::Page::GAP
}

#[test]
fn slash_commands_insert_source_the_renderer_recognizes() {
    let typed = |title: &str, content: &str| {
        let item = slash::ITEMS.iter().find(|i| i.title == title).unwrap();
        let change = slash::apply("/", &slash::find("/", 1).unwrap(), item);
        let mut s = "/".to_owned();
        for (r, with) in change.edits.iter().rev() {
            s.replace_range(r.clone(), with);
        }
        s.insert_str(change.sel.0, content);
        s
    };
    assert_eq!(parse(&typed("Math block", "x^2"))[0].widget, Some(Widget::Math("x^2".into())));
    let code = &parse(&typed("Code block", "let a = 1;"))[0];
    assert_eq!((code.role, code.text.as_str()), (Role::Code, "let a = 1;"));
    assert!(parse(&typed("Callout", "Title"))[0].callout.is_some());
    assert!(matches!(parse(&typed("Image", "cat"))[0].widget, Some(Widget::Figure { .. })));
}
