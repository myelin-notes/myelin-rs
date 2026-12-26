mod common;

use common::*;
use myelin_core::{
    markdown::{parse, write},
    node::{Kind, Marks, NodeData, Pos},
    table::Align,
};

fn p(node: usize, at: usize) -> Pos {
    Pos { node, at }
}

#[test]
fn parse_covers_the_block_syntax() {
    let md = "# Title\n\n> [!Note] Heads up\n\n- a\n    - [x] b\n1. one\n\n```rust\nlet x;\n```\n\n```mermaid\ngraph TD\n```\n\n$$\nx^2\n$$\n\n![alt](a.png \"cap\")\n\n---\n\n<!-- pagebreak -->\n\n| A | B |\n|:--|--:|\n| 1 | 2 |";
    let d = parse(md);
    let k: Vec<_> = d.iter().map(|d| d.kind.clone()).collect();
    assert_eq!(k[0], Kind::Heading(1));
    assert_eq!(
        k[1],
        Kind::Quote {
            callout: Some("note".into())
        }
    );
    assert_eq!(d[1].text, "Heads up");
    assert_eq!(
        k[2..5],
        [
            Kind::Bullet { level: 0 },
            Kind::Task {
                level: 1,
                checked: true
            },
            Kind::Ordered { level: 0, start: 1 }
        ]
    );
    assert_eq!(
        k[5],
        Kind::Code {
            lang: "rust".into(),
            id: None,
        }
    );
    assert_eq!(
        (k[6].clone(), d[6].text.as_str()),
        (Kind::Mermaid, "graph TD")
    );
    assert_eq!((k[7].clone(), d[7].text.as_str()), (Kind::Math, "x^2"));
    assert_eq!(
        k[8],
        Kind::Figure {
            src: "a.png".into(),
            alt: "alt".into(),
            width: None,
            aspect: None,
            caption: "cap".into()
        }
    );
    assert_eq!(k[9..11], [Kind::Rule, Kind::Break]);
    let Kind::Table(t) = &k[11] else { panic!() };
    assert_eq!(
        (t.header.clone(), t.rows.clone(), t.align.clone()),
        (
            vec!["A".into(), "B".into()],
            vec![vec!["1".into(), "2".into()]],
            vec![Align::Left, Align::Right]
        )
    );
}

#[test]
fn parse_inline_marks_math_and_stray_markers() {
    let d = parse("a **b *c*** ~~d~~ `e` [f](http://x) $x^2$ <u>u</u>\u{1}");
    assert_eq!(d.len(), 1);
    let d = &d[0];
    assert_eq!(d.text, "a b c d e f \u{1} u ");
    assert_eq!(d.objects, [(12, "x^2".to_string())]);
    let m: Vec<_> = d
        .runs()
        .into_iter()
        .map(|(n, m)| {
            (
                n,
                m.bold,
                m.italic,
                m.strike,
                m.code,
                m.link().is_some(),
                m.underline,
            )
        })
        .collect();
    assert_eq!(m[1], (2, true, false, false, false, false, false));
    assert_eq!(m[2], (1, true, true, false, false, false, false));
    assert!(
        m.iter().any(|t| t.3)
            && m.iter().any(|t| t.4)
            && m.iter().any(|t| t.5)
            && m.iter().any(|t| t.6)
    );
}

#[test]
fn write_then_parse_round_trips_overlapping_marks_and_every_kind() {
    let rich = |text: &str, spans: &[(usize, Marks)]| NodeData {
        kind: Kind::Para,
        text: text.into(),
        marks: spans.to_vec(),
        objects: vec![],
        inline: vec![],
    };
    let b = bold();
    let bi = Marks {
        bold: true,
        italic: true,
        ..Marks::default()
    };
    let link = Marks { ..Marks::default() }.with(|e| e.link = Some("http://x.y/a b".into()));
    let mut formula = rich(
        "area \u{1} here",
        &[(5, Marks::default()), (1, italic()), (6, Marks::default())],
    );
    formula.objects = vec![(5, "\\pi r^2".into())];
    let mut table = parse("| a | b |\n|---|:-:|\n| x \\| y | `z` |");
    let Kind::Table(t) = &mut table[0].kind else {
        panic!()
    };
    t.header[0] = "*a*".into();
    let nodes = vec![
        rich(
            "plain boldbothital tail",
            &[
                (6, Marks::default()),
                (4, b.clone()),
                (4, bi.clone()),
                (4, italic()),
                (5, Marks::default()),
            ],
        ),
        rich(
            "a *star* _under_ [br] <t> `tick` $5 &amp; snake_case",
            &[(52, Marks::default())],
        ),
        rich("1. not a list", &[(13, Marks::default())]),
        rich(
            "a link here",
            &[(2, Marks::default()), (4, link), (5, Marks::default())],
        ),
        rich(
            "x2 stroke",
            &[
                (
                    2,
                    Marks {
                        code: true,
                        ..Marks::default()
                    },
                ),
                (1, Marks::default()),
                (
                    6,
                    Marks {
                        strike: true,
                        ..Marks::default()
                    },
                ),
            ],
        ),
        formula,
        NodeData::plain(Kind::Heading(3), "Head"),
        NodeData {
            kind: Kind::Quote {
                callout: Some("warning".into()),
            },
            ..NodeData::plain(Kind::Para, "careful")
        },
        NodeData::plain(Kind::Quote { callout: None }, "follow"),
        NodeData::plain(Kind::Quote { callout: None }, "more"),
        NodeData::plain(Kind::Bullet { level: 0 }, "a"),
        NodeData::plain(Kind::Bullet { level: 1 }, "b"),
        NodeData::plain(
            Kind::Task {
                level: 1,
                checked: false,
            },
            "c",
        ),
        NodeData::plain(Kind::Ordered { level: 0, start: 1 }, "one"),
        NodeData::plain(Kind::Ordered { level: 0, start: 1 }, "two"),
        NodeData::plain(
            Kind::Code {
                lang: "rs".into(),
                id: None,
            },
            "let a = \"```\";\n\nfn b() {}",
        ),
        NodeData::plain(Kind::Math, "a\nb"),
        NodeData::plain(Kind::Mermaid, "graph TD"),
        NodeData::new(Kind::Figure {
            src: "p.png".into(),
            alt: "x [y]".into(),
            width: None,
            aspect: None,
            caption: "say \"hi\"".into(),
        }),
        NodeData::new(Kind::Rule),
        NodeData::new(Kind::Break),
        table.remove(0),
    ];
    let md = write(&nodes);
    let back = parse(&md);
    assert_eq!(back.len(), nodes.len(), "{md}");
    for (i, (want, got)) in nodes.iter().zip(&back).enumerate() {
        assert_eq!(
            (&want.kind, &want.text, want.runs(), &want.objects),
            (&got.kind, &got.text, got.runs(), &got.objects),
            "node {i}\n{md}"
        );
    }
    assert_eq!(write(&back), md, "stable");
}

#[test]
fn pasting_one_inline_paragraph_merges_into_the_node_with_its_marks() {
    let (mut d, id) = new_page(&["hello world"]);
    let end = d
        .paste_markdown(id, p(0, 6), p(0, 11), "**big** news")
        .unwrap();
    assert_eq!(end, p(0, 14));
    let n = &d.nodes(id)[0];
    assert_eq!(n.text, "hello big news");
    assert_eq!(
        n.marks,
        [(6, Marks::default()), (3, bold()), (5, Marks::default())]
    );
    assert_eq!(
        d.paste_markdown(id, p(0, 0), p(0, 0), ""),
        None,
        "nothing to paste or delete"
    );
}

#[test]
fn pasting_blocks_splits_the_node_and_merges_first_and_last() {
    let (mut d, id) = new_page(&["head tail", "next"]);
    let end = d
        .paste_markdown(id, p(0, 4), p(0, 4), "one\n\n# two\n\nthree")
        .unwrap();
    assert_eq!(texts(&d, id), ["headone", "two", "three tail", "next"]);
    assert_eq!(d.nodes(id)[1].kind, Kind::Heading(1));
    assert_eq!(end, p(2, 5));

    let (mut d, id) = new_page(&["", "keep"]);
    d.paste_markdown(id, p(0, 0), p(0, 0), "# a\n\n- b")
        .unwrap();
    assert_eq!(
        d.nodes(id)
            .iter()
            .map(|n| (n.kind.clone(), n.text.clone()))
            .collect::<Vec<_>>(),
        [
            (Kind::Heading(1), "a".into()),
            (Kind::Bullet { level: 0 }, "b".into()),
            (Kind::Para, "keep".into())
        ]
    );

    let (mut d, id) = new_page(&["abc", "def"]);
    d.paste_markdown(id, p(0, 1), p(1, 2), "x\n\n---").unwrap();
    assert_eq!(
        d.nodes(id)
            .iter()
            .map(|n| (n.kind.clone(), n.text.clone()))
            .collect::<Vec<_>>(),
        [
            (Kind::Para, "ax".into()),
            (Kind::Rule, "".into()),
            (Kind::Para, "f".into())
        ]
    );
}

#[test]
fn page_markdown_trims_the_range_to_the_selection() {
    let (mut d, id) = new_page(&["first one", "second", "third"]);
    d.set_marks(
        id,
        p(0, 6),
        p(0, 9),
        &myelin_core::node::MarkEdit::Bold(true),
    )
    .unwrap();
    d.set_node_kind(id, 1, Kind::Bullet { level: 0 }).unwrap();
    let pg = common::page(&d, id);
    assert_eq!(
        pg.markdown(p(0, 3), p(2, 3)),
        "st **one**\n\n- second\n\nthi"
    );
    assert_eq!(pg.markdown(p(0, 3), p(2, 0)), "st **one**\n\n- second");
    assert_eq!(pg.markdown(p(2, 3), p(0, 0)), "");
    assert_eq!(pg.markdown(p(1, 1), p(1, 4)), "- eco");
}

#[test]
fn inline_code_keeps_the_marks_around_it() {
    let md = "**`a`** [`b`](https://c.d)";
    let nodes = parse(md);
    let marks: Vec<&Marks> = (nodes[0].marks.iter())
        .map(|(_, m)| m)
        .filter(|m| m.code)
        .collect();
    assert!(marks[0].bold && marks[1].link() == Some("https://c.d"));
    assert_eq!(write(&nodes).trim_end(), md);
}
