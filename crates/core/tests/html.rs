use std::time::{Duration, Instant};

use myelin_core::{
    html,
    markdown::is_markdown,
    node::{InlineObject, Kind, Marks, NodeData, OBJECT},
    table::Table,
};

fn nodes(source: &str) -> Vec<NodeData> {
    html::parse(source).map(|p| p.nodes).unwrap_or_default()
}

fn outline(source: &str) -> Vec<(Kind, String)> {
    nodes(source)
        .into_iter()
        .map(|n| (n.kind, n.text))
        .collect()
}

fn table(source: &str) -> Table {
    match nodes(source).into_iter().next().map(|n| n.kind) {
        Some(Kind::Table(t)) => *t,
        k => panic!("{k:?}"),
    }
}

fn para(s: &str) -> (Kind, String) {
    (Kind::Para, s.into())
}

/// Expected values are what the pin's `prosemirror-model` parser gives with its schema.
#[test]
fn blocks_and_lists_follow_the_pins_parser() {
    let bullet = || Kind::Bullet { level: 0 };
    let ordered = |start| Kind::Ordered { level: 0, start };
    assert_eq!(
        outline("<h2>a</h2><h4>b</h4>\n  <div>c   d</div><div>e</div><hr>"),
        [
            (Kind::Heading(2), "a".into()),
            para("b"),
            para("c d"),
            para("e"),
            (Kind::Rule, String::new()),
        ]
    );
    // A paragraph cannot sit in a list item, so it leaves the item empty.
    assert_eq!(
        outline("<ul><li><p>a</p></li></ul>"),
        [(bullet(), String::new()), para("a")]
    );
    // A list beside its items belongs to the item above, and every item is at the top level.
    assert_eq!(
        outline("<ol start=3><li>a</li><ol><li>n</li></ol><li>b</li></ol>"),
        [
            (ordered(3), "a".into()),
            (ordered(1), "n".into()),
            (ordered(4), "b".into()),
        ]
    );
    let task = Kind::Task {
        level: 0,
        checked: true,
    };
    assert_eq!(
        outline("<ul><li><input type=checkbox checked> done</li></ul><li>alone"),
        [(task, "done".into()), para("alone")]
    );
    let code = Kind::Code {
        lang: "js".into(),
        id: None,
    };
    assert_eq!(
        outline("<pre data-language=js data-block-id=x>\n<code>a\n  <b>b</b><br></code></pre>"),
        [(code, "a\n  b\n".into())]
    );
    assert_eq!(
        outline("<head><title>t</title></head><body><p>a<script>x()</script></p><br></body>"),
        // The pin ignores a trailing break but has already opened a paragraph for it.
        [para("a"), para("")]
    );
}

#[test]
fn marks_links_objects_and_colours_are_read_and_unsafe_links_dropped() {
    let p = html::parse(
        "<p><b style='font-weight:normal'>g</b><span style=\"font-weight:700; font-style: italic; \
         text-decoration: line-through; color: rgb(1, 2, 3); font-family: 'A B'\">s</span>\
         <span style='font-size:30px'>p</span><span data-font-size=14>q</span>\
         <a href=https://a.b title=T>l<code>c</code></a><a href=' JaVa\tscript:x'>j</a>\
         <a href='data:text/html,x'>d</a><a href=example.com:80>h</a>\
         <span class=pm-math-inline>x^2</span><br>&amp;&eacute;&#x41;</p>",
    )
    .expect("parsed");
    assert_eq!(p.colors, [(9, [1, 2, 3, 255])]);
    let n = &p.nodes[0];
    assert_eq!(n.text, format!("gspqlcjdh{OBJECT}{OBJECT}&éA"));
    assert_eq!(n.objects, [(9, "x^2".into())]);
    assert_eq!(n.inline, [(10, InlineObject::HardBreak)]);
    let runs = n.runs();
    let at = |i: usize| {
        let mut end = 0;
        let run = runs.iter().find(|r| {
            end += r.0;
            end > i
        });
        run.expect("run").1.clone()
    };
    assert!(at(0).bold);
    let s = at(1);
    assert!(s.bold && s.italic && s.strike);
    assert_eq!(
        (s.extra().color, s.extra().family.as_deref()),
        (Some(9), Some("\"A B\""))
    );
    assert_eq!((at(2), at(3).extra().size), (Marks::default(), Some(14)));
    assert_eq!(at(4).link(), Some("https://a.b"));
    assert_eq!(at(4).extra().title.as_deref(), Some("T"));
    assert!(at(5).code && at(5).link().is_none());
    assert_eq!((at(6).link(), at(7).link()), (None, None));
    assert_eq!(at(8).link(), Some("example.com:80"));
}

#[test]
fn tables_keep_spans_headers_and_widths_and_are_made_whole() {
    let t = table(
        "<table><thead><tr><th colspan=2 data-colwidth='100,120'>h</th></tr></thead>\
         <tr><td rowspan=9><p>a</p><h2>b</h2></td><td><ul><li>x</li></ul></td></tr><tr></tr></table>",
    );
    assert_eq!((t.row_count(), t.columns.len()), (3, 2));
    assert_eq!((t.span(0, 0), t.span(1, 0)), ([2, 1], [1, 2]));
    assert!(t.is_header(0, 0) && !t.is_header(1, 1));
    assert_eq!(
        t.blocks(1, 0).iter().map(|b| &b.kind).collect::<Vec<_>>(),
        [&Kind::Para, &Kind::Heading(2)]
    );
    assert_eq!(t.blocks(1, 1)[0].kind, Kind::Bullet { level: 0 });
    // The pin's `fixTables` puts a column's width on every row.
    assert_eq!(
        t.widths,
        [
            (0, 0, 100),
            (0, 1, 120),
            (1, 0, 100),
            (1, 1, 120),
            (2, 1, 120)
        ]
    );
    // A bare row, as browsers put on the clipboard, is still a table.
    assert_eq!(table("<tr><td>a<td>b").header, ["a", "b"]);
    assert!(nodes("<table></table>").is_empty());
}

#[test]
fn markdown_is_recognised_only_by_a_block_the_pin_would_make() {
    for yes in [
        "a\n# b",
        "- x",
        "  2. x",
        ">q",
        "```",
        "$$x$$",
        "---",
        "a|b\n--|---x\n|a|b|\n|---|:---:|",
        "see ![a](b.png) here",
        "<!-- pagebreak -->",
    ] {
        assert!(is_markdown(yes), "{yes:?}");
    }
    for no in [
        "plain\nlines",
        "#tag",
        "1.5",
        "-x",
        "a **b** `c` [d](e)",
        "|---|",
        "a ![b] (c) ![d]() e",
    ] {
        assert!(!is_markdown(no), "{no:?}");
    }
}

#[test]
fn hostile_and_huge_input_is_bounded() {
    let big = html::MAX_BYTES;
    let repeat = |s: &str| s.repeat((big - 64) / s.len());
    let cases = [
        repeat("<div>"),
        repeat("<b><p>x"),
        repeat("</nothing>"),
        repeat("<"),
        repeat("&"),
        repeat("<!--"),
        repeat("<a href='"),
        format!("<p {}>x", repeat("a=1 ")),
        repeat("<svg><path/>"),
        repeat("<li><ul>"),
        repeat("<table><tr><td>"),
        repeat("<span style='color:#123456'>y "),
        "<table><tr><td colspan=999999999 rowspan=999999999>x</td></tr></table>".into(),
        format!(
            "<table>{}</table>",
            "<tr><td rowspan=65000 colspan=1000>".repeat(2000)
        ),
    ];
    let started = Instant::now();
    for case in &cases {
        html::parse(case);
    }
    for line in ["![", "![](", "![a]", "|", "#"] {
        is_markdown(&repeat(line));
    }
    is_markdown(&format!("{})", repeat("![](")));
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
    // Over a limit nothing is cut short: the whole paste falls back to the plain text.
    assert!(html::parse(&"<p>x</p>".repeat(30_000)).is_none());
    assert!(html::parse(&"x".repeat(big + 1)).is_none());
    let colors: String = (0..1000)
        .map(|i| format!("<span style='color:#{i:06x}'>a</span>"))
        .collect();
    assert_eq!(html::parse(&colors).expect("parsed").colors.len(), 247);
}
