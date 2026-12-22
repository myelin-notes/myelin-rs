mod common;

use std::sync::Arc;

use common::{G, Mono, layout, node, nodes};
use editor::blocks::page::{
    highlight::{KEYWORD, LANGUAGES, highlight, label, options, supports},
    layout::{Geometry, Laid, Measure, ObjKind, diagram_size},
    para::{CALLOUT_TINT, Role, Widget, paras},
};
use myelin_core::node::{Kind, Marks, Node};

fn laid(ns: &[Node], width: f32) -> Laid {
    layout(ns, &Geometry { width, ..G }, &Mono)
}

fn with_math(text: &str, objects: &[(usize, &str)]) -> Node {
    Node {
        marks: vec![(text.len(), Marks::default())],
        objects: objects.iter().map(|(a, l)| (*a, l.to_string())).collect(),
        ..node(0, Kind::Para, text)
    }
}

#[test]
fn inline_math_is_an_object_of_measured_width_that_wraps_with_the_text() {
    let n = [with_math("aaaaaaaaaa \u{1} b", &[(11, "x^2+y^2=z^2")])];
    let wide = laid(&n, 440.0);
    assert_eq!(wide.lines.len(), 1);
    let obj = &wide.objects[0];
    let ObjKind::Math { display, .. } = &obj.kind else {
        panic!()
    };
    assert!(!display);
    assert_eq!((obj.node, obj.at), (0, Some(11)));
    let q = wide.paras[0]
        .runs
        .iter()
        .find(|r| r.1.obj != 0)
        .unwrap()
        .1
        .obj;
    assert!((obj.rect[2] - f32::from(q) / 4.0).abs() <= 0.25 && obj.rect[2] > 20.0);
    // It sits where its placeholder's caret stop is: ten letters and a space (8 each) in.
    assert_eq!(obj.rect[0], wide.lines[0].pos[0] + 88.0);
    // Narrow: the 88px of text fits, the formula does not, so it starts the next line.
    let narrow = laid(&n, 140.0);
    assert!(narrow.lines.len() >= 2);
    let obj = &narrow.objects[0];
    assert_eq!(obj.rect[0], narrow.lines[1].pos[0]);
    assert!(
        obj.rect[1] > narrow.lines[0].pos[1]
            && obj.rect[1] < narrow.lines[1].pos[1] + narrow.lines[1].h
    );
    // The wrapped line's span still covers the whole formula.
    assert!(narrow.lines[1].span.contains(&11));
}

#[test]
fn formulas_that_do_not_lay_out_are_missing_boxes_that_keep_their_offset() {
    let l = laid(&[with_math("a \u{1} b", &[(2, r"\nosuchcmd")])], 200.0);
    assert_eq!(
        (l.objects[0].kind.clone(), l.objects[0].at),
        (ObjKind::Missing, Some(2))
    );
}

#[test]
fn a_diagram_whose_source_does_not_parse_keeps_its_last_size_even_if_an_older_render_of_it_is_known()
 {
    let (older, shown) = (Some([10.0, 20.0]), Some([30.0, 40.0]));
    assert!(matches!(diagram_size(older, false, shown), Measure::Size(s) if Some(s) == shown));
}

#[test]
fn nodes_that_are_pictures_become_widgets() {
    let fig = Kind::Figure {
        src: "blob:1-0".into(),
        alt: "cat".into(),
        width: None,
        aspect: None,
        caption: "A cat".into(),
    };
    let ps = paras(&nodes(&[
        (Kind::Math, "x^2"),
        (fig, ""),
        (Kind::Mermaid, "graph TD"),
        (Kind::Para, "t"),
    ]));
    assert_eq!(
        ps.iter().map(|p| p.role).collect::<Vec<_>>(),
        [Role::Widget, Role::Widget, Role::Widget, Role::Body]
    );
    assert_eq!(ps[0].widget, Some(Widget::Math("x^2".into())));
    let Some(Widget::Figure {
        src,
        alt,
        width,
        caption,
        ..
    }) = &ps[1].widget
    else {
        panic!()
    };
    assert_eq!(
        (&**src, &**alt, *width, &*caption.text),
        ("blob:1-0", "cat", 1.0, "A cat")
    );
    assert_eq!(ps[2].widget, Some(Widget::Mermaid("graph TD".into())));
    assert!(ps[..3].iter().all(|p| p.text.is_empty()));
}

#[test]
fn a_callout_is_a_tinted_bar_and_background_over_its_node() {
    let q = |c: Option<&str>| {
        laid(
            &[node(
                0,
                Kind::Quote {
                    callout: c.map(Into::into),
                },
                "hi",
            )],
            200.0,
        )
    };
    let tinted = |l: &Laid| {
        l.decos
            .iter()
            .filter(|d| d.tint == CALLOUT_TINT + 3)
            .count()
    };
    assert_eq!(
        (
            tinted(&q(Some("warning"))),
            tinted(&q(None)),
            q(None).decos.len()
        ),
        (2, 0, 1)
    );
}

#[test]
fn every_language_the_chip_lists_is_one_the_tokenizer_knows_and_the_menu_never_rewrites_a_fence()
 {
    // A digit is a token in every language that is not plain text.
    for (name, value) in LANGUAGES {
        assert!(
            supports(value) && highlight(value, "1").iter().any(|s| s.1 != 0),
            "{name}: {value}"
        );
        assert_eq!(label(value), *name);
    }
    assert!(!supports("whatever") && highlight("whatever", "1").iter().all(|s| s.1 == 0));
    let sorted: Vec<_> = LANGUAGES.iter().map(|l| l.0.to_ascii_lowercase()).collect();
    assert!(
        sorted.windows(2).all(|w| w[0] < w[1]),
        "by label, once each"
    );
    let mut values: Vec<_> = LANGUAGES.iter().map(|l| l.1).collect();
    values.sort_unstable();
    values.dedup();
    assert_eq!(values.len(), LANGUAGES.len());

    // Plain text first, and a value the list does not have (an alias, an unknown language) last.
    let rows = options("");
    assert_eq!(
        (rows[0], rows.len()),
        (("Plain text", ""), LANGUAGES.len() + 1)
    );
    assert!(rows.iter().all(|r| r.1 != "mermaid"));
    for current in ["py", "Python", "klingon"] {
        let rows = options(current);
        assert_eq!(
            (rows.len(), rows.last().copied()),
            (LANGUAGES.len() + 2, Some((current, current)))
        );
        assert_eq!(label(current), current);
    }
    assert_eq!(options("rust").len(), LANGUAGES.len() + 1);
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
    // The tokens become the runs of the node's para.
    let p = &paras(&[node(
        0,
        Kind::Code {
            lang: "rust".into(),
            id: None,
        },
        "fn a() {}",
    )])[0];
    assert_eq!(
        (p.role, p.lang.as_deref(), p.text.as_str()),
        (Role::Code, Some("rust"), "fn a() {}")
    );
    assert_eq!(p.runs[0].1.tint, KEYWORD);
    assert_eq!(p.runs.iter().map(|r| r.0).sum::<usize>(), p.text.len());
}

#[test]
fn a_diagram_that_does_not_render_keeps_its_stand_in() {
    let ns = nodes(&[(Kind::Para, "a"), (Kind::Mermaid, "bad")]);
    let l = laid(&ns, 200.0);
    let o = &l.objects[0];
    assert_eq!((o.kind.clone(), o.node, o.at), (ObjKind::Missing, 1, None));
    // The picture's line is the node's, and it is found by a point on the picture.
    assert!(l.lines.iter().any(|x| x.para == 1));
    assert_eq!(
        l.picture_at([o.rect[0] + 1.0, o.rect[1] + 1.0])
            .map(|p| p.node),
        Some(1)
    );
}

#[test]
fn widgets_are_unbreakable_blocks_scaled_to_a_page() {
    // Content is 160 x 160. A line of text, then a 130-tall diagram: 8 + 130 + 8 does not fit in the 120 left, so it moves whole.
    let l = laid(
        &nodes(&[
            (Kind::Para, "text"),
            (Kind::Mermaid, "big"),
            (Kind::Para, "after"),
        ]),
        200.0,
    );
    let diagram = &l.objects[0];
    assert_eq!((l.pages, diagram.band), (3, 1));
    assert_eq!(
        diagram.rect[1],
        200.0 + myelin_core::block::Page::GAP + 20.0 + 8.0
    );
    // The text stays on page one and `after` does not fit under the diagram.
    assert_eq!((l.lines[0].band, l.lines[2].band), (0, 2));
    // Taller than a page it is scaled down to fit instead of spanning pages.
    let tall = laid(&nodes(&[(Kind::Mermaid, "tall")]), 200.0);
    assert_eq!(tall.pages, 1);
    assert!(tall.objects[0].rect[3] <= 160.0 - 16.0 + 0.01);
    let [w, h] = [tall.objects[0].rect[2], tall.objects[0].rect[3]];
    assert!((w / h - 100.0 / 900.0).abs() < 1e-3);
    // Figures fill the column up to the page's content height, with the caption below.
    let fig = |src: &str| {
        nodes(&[(
            Kind::Figure {
                src: src.into(),
                alt: "a".into(),
                width: None,
                aspect: None,
                caption: "cap".into(),
            },
            "",
        )])
    };
    let f = laid(&fig("/tmp/a.png"), 400.0);
    let o = &f.objects[0];
    assert!(o.rect[2] <= 360.0 && (o.rect[2] / o.rect[3] - 2.0).abs() < 1e-3);
    assert!(f.lines[0].h > o.rect[3] && !f.lines[0].runs.is_empty());
    // A missing blob is a placeholder, not a collapsed block.
    assert_eq!(
        laid(&fig("blob:missing"), 200.0).objects[0].kind,
        ObjKind::Missing
    );
}
