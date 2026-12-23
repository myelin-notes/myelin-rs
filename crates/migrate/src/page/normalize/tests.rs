use super::{
    super::tree::{Attrs, Child, From, Node, Run},
    inline, normalize,
};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, sync::Arc, time::Instant};
use yrs::Any;

fn any(v: &Value) -> Any {
    match v {
        Value::Null => Any::Null,
        Value::Bool(b) => Any::Bool(*b),
        Value::Number(n) => Any::from(n.as_f64().unwrap()),
        Value::String(s) => Any::String(s.as_str().into()),
        Value::Array(a) => Any::Array(a.iter().map(any).collect()),
        Value::Object(o) => Any::Map(Arc::new(
            o.iter().map(|(k, v)| (k.clone(), any(v))).collect(),
        )),
    }
}

fn attrs(v: &Value) -> Attrs {
    v.as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), any(v)))
        .collect()
}

/// A node as `[name, attrs, children]` and a text as `[text, marks]`; `stored` numbers the texts.
fn node(v: &Value, stored: &mut Vec<String>) -> Node {
    Node {
        name: v[0].as_str().unwrap().into(),
        attrs: attrs(&v[1]),
        children: v[2]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                if c.as_array().unwrap().len() == 3 {
                    return Child::Node(node(c, stored));
                }
                let text: String = c[0].as_str().unwrap().into();
                stored.push(text.clone());
                Child::Text(Run {
                    text,
                    marks: attrs(&c[1]),
                    from: Some(From {
                        text: stored.len() - 1,
                        at: 0,
                    }),
                })
            })
            .collect(),
    }
}

fn plain_attrs(attrs: &Attrs) -> Value {
    let mut out = Map::new();
    for (name, v) in attrs {
        let v = match v {
            Any::Null => continue,
            Any::Bool(b) => json!(b),
            Any::Number(yrs::Number::Int(n)) => json!(n),
            // JSON tells 2 and 2.0 apart.
            Any::Number(yrs::Number::Float(n)) if n.fract() == 0.0 => json!(*n as i64),
            Any::Number(yrs::Number::Float(n)) => json!(n),
            Any::String(s) => json!(&**s),
            Any::Map(m) => plain_attrs(&m.as_ref().clone()),
            other => panic!("unexpected {other:?}"),
        };
        out.insert(name.clone(), v);
    }
    Value::Object(out)
}

/// The compact form again, with adjacent texts of one set of marks joined as ProseMirror does.
fn pack(node: &Node) -> Value {
    let mut children: Vec<Value> = Vec::new();
    for c in &node.children {
        match c {
            Child::Node(n) => children.push(pack(n)),
            // Tells where the link's source was, and is not content.
            Child::Text(_) if node.name == "noteLink" => {}
            Child::Text(run) => {
                assert!(!run.text.is_empty());
                let marks = plain_attrs(&run.marks);
                match children.last_mut() {
                    Some(Value::Array(last)) if last.len() == 2 && last[1] == marks => {
                        let joined = last[0].as_str().unwrap().to_owned() + &run.text;
                        last[0] = joined.into();
                    }
                    _ => children.push(json!([run.text, marks])),
                }
            }
        }
    }
    json!([node.name, plain_attrs(&node.attrs), children])
}

/// Every run that says where it was stored is really there.
fn check_origins(nodes: &[Node], stored: &[String]) {
    for n in nodes {
        for c in &n.children {
            match c {
                Child::Node(n) => check_origins(std::slice::from_ref(n), stored),
                Child::Text(Run {
                    text,
                    from: Some(from),
                    ..
                }) => {
                    let source: Vec<u16> = stored[from.text].encode_utf16().collect();
                    let want: Vec<u16> = text.encode_utf16().collect();
                    let at = from.at as usize;
                    assert_eq!(source.get(at..at + want.len()), Some(&want[..]), "{text:?}");
                }
                Child::Text(_) => {}
            }
        }
    }
}

fn run(input: Value, format: u8) -> (Vec<Node>, Vec<String>) {
    let mut stored = Vec::new();
    let blocks = input
        .as_array()
        .unwrap()
        .iter()
        .map(|b| node(b, &mut stored))
        .collect();
    let out = normalize(blocks, format);
    check_origins(&out, &stored);
    (out, stored)
}

fn packed(input: Value, format: u8) -> Value {
    run(input, format).0.iter().map(pack).collect()
}

/// The text runs in document order, with where each came from.
fn origins(nodes: &[Node]) -> Vec<(String, Option<(usize, u32)>)> {
    let mut out = Vec::new();
    for n in nodes {
        for c in &n.children {
            match c {
                Child::Node(n) => out.extend(origins(std::slice::from_ref(n))),
                Child::Text(r) => out.push((r.text.clone(), r.from.map(|f| (f.text, f.at)))),
            }
        }
    }
    out
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../tests/fixtures/normalize.json")).unwrap()
}

#[test]
fn matches_tauri_migration() {
    let fixture = fixture();
    let cases = fixture["cases"].as_array().unwrap();
    let mut failed = Vec::new();
    for case in cases {
        let got = packed(case[1].clone(), case[0].as_u64().unwrap() as u8);
        if got != case[2] {
            failed.push(format!(
                "format {} {}\n  got  {got}\n  want {}",
                case[0], case[1], case[2]
            ));
        }
    }
    assert!(
        failed.is_empty(),
        "{} of {} differ:\n{}",
        failed.len(),
        cases.len(),
        failed[..failed.len().min(5)].join("\n")
    );
    println!("{} migration cases match", cases.len());
}

#[test]
fn matches_tauri_inline_parser() {
    let fixture = fixture();
    let cases = fixture["parse"].as_array().unwrap();
    for case in cases {
        let text: Vec<char> = case[0].as_str().unwrap().chars().collect();
        let got: Vec<Value> = inline::parse(&text)
            .iter()
            .map(|s| {
                let kind = match s.kind {
                    inline::Kind::Code => "inlineCode",
                    inline::Kind::NoteLink => "noteLink",
                    inline::Kind::Math => "math",
                    inline::Kind::Bold => "bold",
                    inline::Kind::Italic => "italic",
                };
                json!([
                    kind,
                    s.open.start,
                    s.open.end,
                    s.content.start,
                    s.content.end,
                    s.close.start,
                    s.close.end
                ])
            })
            .collect();
        assert_eq!(Value::from(got), case[1], "{}", case[0]);
    }
    println!("{} parser cases match", cases.len());
}

fn p(children: Value) -> Value {
    json!(["paragraph", {}, children])
}

fn text(s: &str) -> Value {
    json!([p(json!([[s, {}]]))])
}

#[test]
fn an_emoji_does_not_shift_formulas_and_links() {
    // Tauri gives "😀 $" + x + "end" here.
    let (out, _) = run(text("😀 $x$ end"), 2);
    assert_eq!(
        pack(&out[0]),
        p(json!([
            ["😀 ", {}],
            ["mathInline", {}, [["x", {}]]],
            [" end", {}]
        ]))
    );
    assert_eq!(
        origins(&out),
        [
            ("😀 ".into(), Some((0, 0))),
            ("x".into(), Some((0, 4))),
            (" end".into(), Some((0, 6))),
        ]
    );

    let link = json!([p(json!([
        ["😀😀😀 see ", {}],
        ["[[Note 😀]]", {"noteLink": {"title": "Note 😀", "noteId": "n", "pageFrameId": "f"}}],
        [" tail", {}],
    ]))]);
    let (out, _) = run(link, 2);
    assert_eq!(
        pack(&out[0]),
        p(json!([
            ["😀😀😀 see ", {}],
            ["noteLink", {"title": "Note 😀", "noteId": "n", "pageFrameId": "f"}, []],
            [" tail", {}],
        ]))
    );
}

#[test]
fn removed_delimiters_advance_the_origin() {
    let (out, _) = run(text("😀**b** `😀$y$` *i* \\$😀"), 1);
    assert_eq!(
        origins(&out),
        [
            ("😀".into(), Some((0, 0))),
            ("b".into(), Some((0, 4))),
            (" ".into(), Some((0, 7))),
            ("😀$y$".into(), Some((0, 9))),
            (" ".into(), Some((0, 15))),
            ("i".into(), Some((0, 17))),
            (" ".into(), Some((0, 19))),
            ("$😀".into(), Some((0, 21))),
        ]
    );
}

#[test]
fn table_cells_keep_origins() {
    let cell = |s: &str| json!(["table_cell", {}, [p(json!([[s, {}]]))]]);
    let table = json!([[
        "table",
        {},
        [[
            "table_row",
            {},
            [cell("😀 **a**"), cell("中 $b$ 😀![i](u)")]
        ]]
    ]]);
    let (out, _) = run(table, 1);
    assert_eq!(
        origins(&out),
        [
            ("😀 ".into(), Some((0, 0))),
            ("a".into(), Some((0, 5))),
            ("中 ".into(), Some((1, 0))),
            ("b".into(), Some((1, 3))),
            (" 😀![i](u)".into(), Some((1, 5))),
        ]
    );
}

#[test]
fn images_and_callouts_keep_origins_after_emoji() {
    let quote = json!([[
        "blockquote",
        {},
        [["[!tip] 😀 $a$", {}], ["hardBreak", {}, []], ["x", {}]]
    ]]);
    let (out, _) = run(quote, 2);
    assert_eq!(
        origins(&out),
        [
            ("😀 ".into(), Some((0, 7))),
            ("a".into(), Some((0, 11))),
            ("x".into(), Some((1, 0))),
        ]
    );

    let (out, _) = run(text(r#"😀 ![a😀](😀.png "say \"😀\"") z"#), 2);
    assert_eq!(out.len(), 2);
    assert_eq!(
        plain_attrs(&out[1].attrs),
        json!({"src": "😀.png", "alt": "a😀"})
    );
    assert_eq!(
        origins(&out),
        [
            ("😀 ".into(), Some((0, 0))),
            (" z".into(), Some((0, 30))),
            ("say ".into(), Some((0, 18))),
            ("\"😀".into(), Some((0, 23))),
            ("\"".into(), Some((0, 27))),
        ]
    );
}

#[test]
fn a_fence_inside_code_is_the_users() {
    let code = json!([["codeBlock", {}, [["```md\n```js\nfoo\n```\n```", {}]]]]);
    assert_eq!(
        packed(code, 2),
        json!([["codeBlock", {"language": "md"}, [["```js\nfoo\n```", {}]]]])
    );
    let math = json!([["mathBlock", {}, [["$$\n$$\nx\n$$\n$$", {}]]]]);
    // The first `$$` after the opening is the one taken as closing, as in Tauri.
    assert_eq!(
        packed(math, 2),
        json!([["mathBlock", {}, [["x\n$$\n$$", {}]]]])
    );
}

#[test]
fn bold_italic_of_format_1_loses_no_text() {
    // Tauri deletes text around this, or throws.
    let both = json!({"bold": {}, "italic": {}});
    assert_eq!(
        packed(text("x ***both*** tail"), 1),
        json!([p(json!([["x ", {}], ["both", both], [" tail", {}]]))])
    );
}

#[test]
fn moving_an_image_out_drops_no_link_mention_or_code() {
    let mention = json!(["mention", {"id": "i", "label": "l"}, []]);
    let input = json!([p(json!([mention, ["![a](b.png)", {}]]))]);
    assert_eq!(
        packed(input, 2),
        json!([p(json!([mention])), ["figure", {"src": "b.png", "alt": "a"}, []]])
    );
    let input = json!([p(json!([
        ["![a](b.png \"see ", {}],
        ["x", {"code": {}}],
        ["\")", {}],
    ]))]);
    assert_eq!(
        packed(input, 2),
        json!([["figure", {"src": "b.png", "alt": "a"}, [["see x", {}]]]])
    );
}

#[test]
fn format_3_is_left_alone() {
    let input = text("**a** $b$");
    assert_eq!(packed(input.clone(), 3), input);
}

#[test]
fn a_megabyte_of_delimiters_is_linear() {
    let repeated = [
        "*", "$", "`", "[", "]", "[[x", "![", "![a](", "**a ", "*** ", "$a ", "$ ", "\\$",
        "`a` ", "$x$", "[[x]]", "![a](b) ", "a\n",
    ];
    for unit in repeated {
        let body = unit.repeat((1 << 20) / unit.len());
        for block in ["paragraph", "blockquote", "codeBlock", "mathBlock"] {
            let input = vec![Node {
                name: block.into(),
                attrs: HashMap::new(),
                children: vec![Child::Text(Run {
                    text: format!("[[{body}"),
                    marks: HashMap::new(),
                    from: None,
                })],
            }];
            let start = Instant::now();
            normalize(input, 1);
            let took = start.elapsed();
            // Far above a busy machine, far below what a quadratic pass over a megabyte takes.
            assert!(took.as_secs() < 20, "{unit:?} in {block}: {took:?}");
        }
    }
    // Many openers before one closer, each of which a barrier rejects.
    let mut text: Vec<char> = "[[x".repeat(1 << 18).chars().collect();
    text.extend([inline::ATOM, ']', ']']);
    let start = Instant::now();
    assert!(inline::parse(&text).is_empty());
    assert!(start.elapsed().as_secs() < 20);
}
