mod common;

use common::layout;
use std::{ops::Range, sync::Arc};

use editor::blocks::page::{
    input::{Dir, PageEdit, Unit, block_at},
    keys::{self, Change, Mark, enter, heading, link, tab, toggle},
    layout::{Geometry, Glyph, Laid, ObjKind, ShapeCache, ShapedLine, ShapedRun, Shaper},
    markdown::{NestKind, Role, Style, Widget, parse, parse_live},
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

fn enter_at(s: &str, soft: bool) -> Option<String> {
    let (src, at) = caret(s);
    enter(&src, at..at, soft).map(|c| show(&src, &c))
}

fn run_enter(s: &str) -> String {
    enter_at(s, false).unwrap()
}

#[test]
fn enter_splits_paragraphs_and_continues_or_leaves_lists() {
    let cases = [
        ("a|", "a\n\n|"),
        ("a|b", "a\n\n|b"),
        ("- a|", "- a\n- |"),
        ("- a|b", "- a\n- |b"),
        ("  * a|", "  * a\n  * |"),
        ("  - a|", "  - a\n  - |"),
        ("9. a|", "9. a\n10. |"),
        ("- [x] done|", "- [x] done\n- [ ] |"),
        ("- [ ] a|b", "- [ ] a\n- [ ] |b"),
        // At the start of a non-empty item an empty one goes above it and the caret stays with the text.
        ("- |a", "- \n- |a"),
        ("3. |a", "3. \n4. |a"),
        ("- [x] |a", "- [x] \n- [ ] |a"),
        // An empty item becomes an empty paragraph, indent and all.
        ("- |", "|"),
        ("x\n- |", "x\n\n|"),
        ("- a\n\n- |", "- a\n\n|"),
        ("x\n  1. |", "x\n\n|"),
        ("- [ ] |", "|"),
    ];
    for (from, to) in cases {
        assert_eq!(run_enter(from), to, "{from:?}");
    }
}

#[test]
fn enter_splits_a_heading_or_plain_quote_like_a_text_block() {
    let cases = [
        // End: a paragraph follows. Middle: the type stays. Start: an empty paragraph goes above.
        ("# Title|", "# Title\n\n|"),
        ("# Ti|tle", "# Ti\n\n# |tle"),
        ("## Ti|tle", "## Ti\n\n## |tle"),
        ("# |Title", "\n\n# |Title"),
        ("a\n\n# |Title", "a\n\n\n\n# |Title"),
        ("- x\n# |Title", "- x\n\n\n\n# |Title"),
        ("# |", "# \n\n|"),
        ("> a|", "> a\n\n|"),
        ("> a|b", "> a\n\n> |b"),
        ("> |a", "\n\n> |a"),
        ("x\n\n> |a", "x\n\n\n\n> |a"),
        ("> |", "> \n\n|"),
        ("> - a|", "> - a\n\n|"),
        // A quote of several lines is one text block.
        ("> a\n> b|", "> a\n> b\n\n|"),
        ("> a|\n> b", "> a\n\n> |b"),
        ("> a\n> |b", "> a\n> \n\n> |b"),
        ("> |a\n> b", "\n\n> |a\n> b"),
    ];
    for (from, to) in cases {
        assert_eq!(run_enter(from), to, "{from:?}");
    }
}

#[test]
fn enter_in_a_callout_adds_a_line_and_a_blank_last_line_leaves() {
    let cases = [
        ("> [!info] Info|", "> [!info] Info\n> |"),
        ("> [!info] Ti|tle", "> [!info] Ti\n> |tle"),
        ("> |[!info] Ti", "> [!info]\n> | Ti"),
        ("> [!in|fo] Ti", "> [!info]\n> | Ti"),
        ("> [!info]|", "> [!info]\n> |"),
        (">[!info] A|", ">[!info] A\n>|"),
        ("> [!info] A|\n> B", "> [!info] A\n> |\n> B"),
        ("> [!info] A\n> B|", "> [!info] A\n> B\n> |"),
        ("> [!info] A\n> |\n> B", "> [!info] A\n> \n> |\n> B"),
        ("> [!info] Info\n> Body\n> |", "> [!info] Info\n> Body\n\n|"),
        ("> [!info]\n> |", "> [!info]\n\n|"),
        ("x\n\n> [!info] A\n>  |", "x\n\n> [!info] A\n\n|"),
    ];
    for (from, to) in cases {
        assert_eq!(run_enter(from), to, "{from:?}");
    }
    // Shift+Enter is the same in a callout, nothing in other blocks that cannot hold a hard break, a backslash break in a paragraph.
    assert_eq!(enter_at("> [!info] A|", true).unwrap(), "> [!info] A\n> |");
    for flat in ["# T|", "- a|", "1. a|", "- [ ] a|", "> a|"] {
        assert_eq!(enter_at(flat, true), None, "{flat:?}");
    }
    assert_eq!(enter_at("a|b", true).unwrap(), "a\\\n|b");
    assert_eq!(enter_at("$$\nx|\n$$", true).unwrap(), "$$\nx\n$$\n\n|");
}

#[test]
fn enter_over_a_selection_deletes_it_first_then_splits_where_it_was() {
    let sel = |s: &str| {
        let (a, b) = (s.find('{').unwrap(), s.find('}').unwrap() - 1);
        let src = s.replace(['{', '}'], "");
        enter(&src, a..b, false).map(|c| show(&src, &c))
    };
    let cases = [
        ("a{bc}d", "a\n\n|d"),
        ("- a{b}c", "- a\n- |c"),
        ("- {ab}", "|"),
        ("# Ti{tle}", "# Ti\n\n|"),
        ("# {Ti}tle", "\n\n# |tle"),
        ("x{y\n- z}w", "x\n\n|w"),
        ("> [!info] A{b\n> c}d", "> [!info] A\n> |d"),
        ("{a\n\n}# t", "\n\n# |t"),
    ];
    for (from, to) in cases {
        assert_eq!(sel(from).unwrap(), to, "{from:?}");
    }
    assert_eq!(sel("# {T}"), Some("# \n\n|".into()));
}

#[test]
fn an_empty_paragraph_above_a_block_is_one_the_parser_keeps() {
    for (src, at) in [("# Title", 2), ("a\n\n# Title", 5), ("- x\n## Title", 7), ("> quote", 2), ("a\n\n> quote", 5), ("- x\n> quote", 4)] {
        let c = enter(src, at..at, false).unwrap();
        let after = apply(src, &c);
        let (before, now) = (parse(src), parse(&after));
        assert_eq!(now.len(), before.len() + 1, "{after:?}");
        let (above, block) = (&now[now.len() - 2], &now[now.len() - 1]);
        assert_eq!((above.role, above.text.as_str()), (Role::Body, ""), "{after:?}");
        assert_eq!((block.role, block.quote), (before[before.len() - 1].role, before[before.len() - 1].quote));
        assert!(block.src.start <= c.sel.0 && c.sel.0 <= block.src.end, "the caret stays in the block");
    }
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
    assert_eq!(run_tab("- a|", true), None);
    assert_eq!(run_tab("plain|", false), None);
    assert_eq!(run_tab("# T|", false), None);
    assert_eq!(run_tab("$$\n- a|\n$$", false).unwrap(), "$$\n  - a|\n$$");
    let src = "- a\n- b\n- c";
    let c = tab(src, 2..6, false).unwrap();
    assert_eq!(apply(src, &c), "  - a\n  - b\n- c");
}

#[test]
fn tab_nests_an_item_whatever_its_place_up_to_four_levels_and_the_caret_stays_in_the_text() {
    // The first item indents too, whatever the caret position, whatever the list kind.
    for (from, to) in [("- |a", "  - |a"), ("- a|b", "  - a|b"), ("1. ab|", "  1. ab|"), ("- [x] |a", "  - [x] |a"), ("x\n- a|", "x\n  - a|"), ("  - a|", "    - a|"), ("* a|", "  * a|")] {
        assert_eq!(run_tab(from, false).unwrap(), to, "{from:?}");
    }
    let mut src = "- a|".to_owned();
    let mut levels = Vec::new();
    for _ in 0..6 {
        let (text, at) = caret(&src);
        let next = tab(&text, at..at, false).map(|c| show(&text, &c));
        levels.push(next.as_ref().map(|n| n.find('-').unwrap() / 2));
        src = next.unwrap_or(src);
    }
    // The fifth Tab does nothing: the item stays at level 4.
    assert_eq!(levels, [Some(1), Some(2), Some(3), Some(4), None, None]);
    assert_eq!(src, "        - a|");
    // Shift-Tab walks back down to level 0 and stops.
    let mut down = 0;
    while let Some(next) = run_tab(&src, true) {
        src = next;
        down += 1;
    }
    assert_eq!((down, src.as_str()), (4, "- a|"));
    // A single space is still level 0; there is nothing to outdent.
    assert_eq!(run_tab(" - a|", true), None);
    assert_eq!(run_tab("   - a|", true).unwrap(), " - a|");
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

fn type_keys(r: &mut Rig, s: &str) {
    for c in s.chars() {
        r.type_(&c.to_string());
    }
}

#[test]
fn a_marker_typed_key_by_key_shows_as_text_until_the_space_makes_the_empty_block() {
    for (typed, role, marker) in [("#", Role::Heading(1), None), ("##", Role::Heading(2), None), ("-", Role::Body, Some("\u{2022}")), ("*", Role::Body, Some("\u{2022}")), ("1.", Role::Body, Some("1.")), ("1)", Role::Body, Some("1."))] {
        for lead in ["", "a\n\n"] {
            let mut r = Rig::new(lead, lead.len());
            let paras = |r: &mut Rig| r.relayout().paras.iter().map(|p| (p.role, p.text.clone(), p.marker.clone())).collect::<Vec<_>>();
            let before: Vec<_> = if lead.is_empty() { Vec::new() } else { vec![(Role::Body, "a".to_owned(), None)] };
            for (i, c) in typed.char_indices() {
                r.type_(&c.to_string());
                let shown = [before.clone(), vec![(Role::Body, typed[..=i].to_owned(), None)]].concat();
                assert_eq!(paras(&mut r), shown, "{lead:?} after {:?}", &typed[..=i]);
                assert_eq!(r.ed.head, lead.len() + i + 1);
            }
            r.type_(" ");
            let block = [before.clone(), vec![(role, String::new(), marker.map(str::to_owned))]].concat();
            assert_eq!(paras(&mut r), block, "{lead:?} after {typed:?} and the space");
            assert_eq!(r.ed.head, lead.len() + typed.len() + 1);
        }
    }
}

#[test]
fn typing_a_block_prefix_key_by_key_leaves_an_empty_block_with_the_caret_in_it() {
    // Marker, quote, callout accent; `[]`, `[ ]` and `[x]` make a check item by the TS prefix rule.
    for (typed, marker, quote, callout) in [
        ("# ", None, 0, None),
        ("## ", None, 0, None),
        ("> ", None, 1, None),
        ("- ", Some("\u{2022}"), 0, None),
        ("1. ", Some("1."), 0, None),
        ("- [ ] ", Some("\u{2610}"), 0, None),
        ("[] ", Some("\u{2610}"), 0, None),
        ("[ ] ", Some("\u{2610}"), 0, None),
        ("[x] ", Some("\u{2611}"), 0, None),
        ("  [] ", Some("\u{2610}"), 0, None),
        ("- [] ", Some("\u{2610}"), 0, None),
        ("> [!Warning] ", None, 1, Some(3)),
    ] {
        let mut r = Rig::new("", 0);
        type_keys(&mut r, typed);
        let l = r.relayout();
        let p = &l.paras[0];
        assert_eq!((l.paras.len(), l.lines.len()), (1, 1), "{typed:?}");
        assert_eq!((p.marker.as_deref(), p.quote, p.callout), (marker, quote, callout), "{typed:?}");
        assert_eq!(p.text.is_empty(), callout.is_none(), "{typed:?}");
        let c = l.caret(r.ed.head, false).unwrap();
        assert_eq!((c.line, c.h, r.ed.head), (0, p.line_h, r.text().len()), "{typed:?}");
        type_keys(&mut r, "x");
        assert!(r.relayout().paras[0].text.ends_with('x'), "{typed:?}");
    }
}

#[test]
fn typing_prefix_characters_inside_another_block_or_a_paragraph_stays_text() {
    for outer in ["# ", "> ", "- ", "1. ", "- [ ] "] {
        // Only a bullet item takes a typed box.
        for inner in ["- ", "1. ", "# ", "> ", "[] ", "[x] "].into_iter().filter(|i| outer != "- " || !i.starts_with('[')) {
            let mut r = Rig::new("", 0);
            type_keys(&mut r, &format!("{outer}{inner}x"));
            let l = r.relayout();
            let (shown, bare) = (&l.paras[0], &Rig::new(outer, outer.len()).relayout().paras[0].clone());
            assert_eq!(l.paras.len(), 1, "{outer:?}{inner:?}");
            assert_eq!((shown.role, shown.marker.clone(), shown.quote), (bare.role, bare.marker.clone(), bare.quote), "{outer:?}{inner:?}");
            assert_eq!(shown.text, format!("{inner}x"), "{outer:?}{inner:?}");
        }
    }
    // `[!note] ` is no rule in a paragraph; neither is a box after other text.
    for typed in ["[!note] ", "a [] "] {
        let mut r = Rig::new("", 0);
        type_keys(&mut r, typed);
        assert_eq!(r.text(), typed);
    }
}

#[test]
fn the_checkbox_rule_is_one_undo_step_with_the_space_that_fires_it() {
    let mut r = Rig::new("", 0);
    type_keys(&mut r, "[]");
    r.doc.page_undo_boundary(r.id);
    type_keys(&mut r, " ");
    assert_eq!((r.text().as_str(), r.ed.head), ("- [ ] ", 6));
    r.ed.undo(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head), ("[]", 2), "back to what was typed before the space, not half converted");
    r.ed.undo(&mut r.doc, true);
    assert_eq!(r.text(), "- [ ] ");
    // Typed quickly the whole run is one step.
    let mut r = Rig::new("", 0);
    type_keys(&mut r, "[x] ");
    assert_eq!(r.text(), "- [x] ");
    r.ed.undo(&mut r.doc, false);
    assert_eq!(r.text(), "");
}

#[test]
fn autoformat_turns_a_typed_box_into_a_check_item_only_in_paragraphs_and_bullets() {
    let run = |s: &str| {
        let (src, at) = caret(s);
        keys::autoformat(&src, at).map(|c| show(&src, &c))
    };
    let cases = [
        ("[] |", Some("- [ ] |")),
        ("[ ] |", Some("- [ ] |")),
        ("[x] |", Some("- [x] |")),
        ("[X] |", Some("- [x] |")),
        ("  [] |", Some("  - [ ] |")),
        ("[] |rest", Some("- [ ] |rest")),
        ("a\n\n[x] |", Some("a\n\n- [x] |")),
        ("- [] |", Some("- [ ] |")),
        ("  * [] |", Some("  * [ ] |")),
        ("# [] |", None),
        ("> [] |", None),
        ("1. [] |", None),
        ("- [ ] [] |", None),
        ("- [x] [] |", None),
        ("[!note] |", None),
        ("a [] |", None),
        ("[]  |", None),
        ("```\n[] |\n```", None),
        ("$$\n- [] |\n$$", None),
    ];
    for (from, to) in cases {
        assert_eq!(run(from).as_deref(), to, "{from:?}");
    }
}

#[test]
fn enter_over_any_range_of_a_multi_block_document_makes_valid_edits_and_a_caret_that_rests() {
    let src = "# Hé\n\npara\n- a\n  - b\n1. c\n- [ ] d\n> q1\n> q2\n\n> [!note] T\n> bödy\n> \n\n```\n- x\n```\n$$\n- z\n$$\n\ntail\n";
    let cuts: Vec<_> = (0..=src.len()).filter(|o| src.is_char_boundary(*o) && keys::settle(src, Some(*o), *o, true) == *o).collect();
    for &a in &cuts {
        for &b in cuts.iter().filter(|b| **b >= a && **b <= a + 9) {
            for soft in [false, true] {
                let Some(c) = enter(src, a..b, soft) else { continue };
                assert!(c.edits.windows(2).all(|w| w[0].0.end <= w[1].0.start) && c.edits.iter().all(|(r, _)| r.end <= src.len()), "{a}..{b} {soft}");
                let after = apply(src, &c);
                assert!(c.sel.0 == c.sel.1 && after.is_char_boundary(c.sel.0), "{a}..{b} {soft}: {after:?}");
                // Cutting a selection can leave the text after the caret as new block syntax; `PageEdit` settles that caret.
                if a == b {
                    assert_eq!(keys::settle(&after, Some(c.sel.0), c.sel.0, true), c.sel.0, "{a} {soft}: {after:?}");
                }
            }
        }
    }
}

#[test]
fn a_code_body_is_left_and_entered_like_a_text_block_without_its_fences() {
    let cases = [
        ("x\n\n```\n|ab\n```", Dir::Left, "x|\n\n```\nab\n```"),
        ("a\n```js\n|ab\n```", Dir::Left, "a|\n```js\nab\n```"),
        ("```\n|ab\n```", Dir::Left, "```\n|ab\n```"),
        ("x\n\n```js\n|ab\n```", Dir::WordLeft, "x|\n\n```js\nab\n```"),
        ("```\na|b\n```", Dir::Right, "```\nab|\n```"),
        ("```\nab|\n```\n\nz", Dir::Right, "```\nab\n```\n\n|z"),
        ("```\nab|\n```\nz", Dir::Right, "```\nab\n```\n|z"),
        ("```\nab|\n```\n\n\n\nz", Dir::Right, "```\nab\n```\n\n|\n\nz"),
        ("```\nab|\n```", Dir::Right, "```\nab|\n```"),
        ("```\nab|\n```", Dir::DocEnd, "```\nab|\n```"),
        ("```\nab|\n```", Dir::WordRight, "```\nab|\n```"),
        ("```js\nab|\n```\n```\nc\n```", Dir::Right, "```js\nab\n```\n```\n|c\n```"),
        ("```js\nab\n```\n```\n|c\n```", Dir::Left, "```js\nab|\n```\n```\nc\n```"),
        ("```\n|\n```\n\nz", Dir::Right, "```\n\n```\n\n|z"),
        ("```\n|```\nz", Dir::Left, "```\n|```\nz"),
        ("```\nab\n|cd\n```", Dir::LineEnd, "```\nab\ncd|\n```"),
        ("```\nab|\ncd\n```", Dir::Down, "```\nab\ncd|\n```"),
        ("```\nab\ncd|\n```", Dir::Up, "```\nab|\ncd\n```"),
        ("x\n\n```\n|ab\n```\n\ny", Dir::Up, "x|\n\n```\nab\n```\n\ny"),
        ("x\n\n```\nab|\n```\n\ny", Dir::Down, "x\n\n```\nab\n```\n\ny|"),
    ];
    for (from, dir, to) in cases {
        assert_eq!(go(from, dir), to, "{from:?} {dir:?}");
    }
}

#[test]
fn a_code_block_is_made_by_a_fence_and_a_space_or_enter_and_the_new_block_leaves_others_alone() {
    let run = |s: &str| {
        let (src, at) = caret(s);
        keys::autoformat(&src, at).map(|c| show(&src, &c))
    };
    assert_eq!(run("```js |").as_deref(), Some("```js\n|\n```"));
    assert_eq!(run("``` |").as_deref(), Some("```\n|\n```"));
    assert_eq!(run("a\n\n```c# |\n\nb").as_deref(), Some("a\n\n```c#\n|\n```\n\nb"));
    for none in ["```js x |", "a ```js |", "  ```js |", "``js |", "> ```js |", "- ```js |", "```js| ", "```js | x", "```\n```js |\n```"] {
        assert_eq!(run(none), None, "{none:?}");
    }
    assert_eq!(run_enter("```js|"), "```js\n|\n```");
    assert_eq!(run_enter("```|"), "```\n|\n```");
    assert_eq!(run_enter("a\n\n```ts|\n\nb"), "a\n\n```ts\n|\n```\n\nb");
    assert_eq!(run_enter("``|`js"), "``\n\n|`js");
    assert_eq!(run_enter("```js x|"), "```js x\n\n|");
    assert_eq!(run_enter("> ```js|"), "> ```js\n\n|");
    // Typed key by key above a closed block, the new fence is text until the space or Enter, and then a block of its own.
    let mut r = Rig::new("\n\n```js\nx\n```", 0);
    type_keys(&mut r, "```");
    let l = r.relayout();
    assert_eq!((l.paras[0].text.as_str(), l.paras[1].role, l.paras[1].text.as_str(), r.ed.head), ("```", Role::Code, "x", 3));
    type_keys(&mut r, "py ");
    assert_eq!((r.text().as_str(), r.ed.head), ("```py\n\n```\n\n```js\nx\n```", 6));
    let l = r.relayout();
    assert_eq!(l.paras.iter().map(|p| (p.role, p.text.as_str())).collect::<Vec<_>>(), [(Role::Code, ""), (Role::Code, "x")]);
    r.type_("a");
    assert_eq!(r.text(), "```py\na\n```\n\n```js\nx\n```");
    let mut r = Rig::new("a\n\n```ts", 8);
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head), ("a\n\n```ts\n\n```", 9));
    // The slash menu's code block is a block at once, with the caret in its body.
    let mut r = Rig::new("a\n\n/code", 9);
    let (active, items) = r.ed.slash(&r.doc).unwrap();
    r.ed.pick_slash(&mut r.doc, &active, items.iter().find(|i| i.title == "Code block").unwrap());
    let l = r.relayout();
    assert_eq!((r.text().as_str(), r.ed.head), ("a\n\n```\n\n```", 7));
    assert_eq!((l.paras[1].role, l.paras[1].text.as_str(), l.caret(7, false).unwrap().line), (Role::Code, "", 1));
}

#[test]
fn enter_in_a_code_body_keeps_the_indent_and_three_in_a_row_leave_the_block() {
    assert_eq!(run_enter("```\n  ab|\n```"), "```\n  ab\n  |\n```");
    assert_eq!(run_enter("```\nab|cd\n```"), "```\nab\n|cd\n```");
    assert_eq!(run_enter("```\n|```"), "```\n\n|```");
    let mut r = Rig::new("```\na\n```", 5);
    r.ed.enter(&mut r.doc, false);
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head), ("```\na\n\n\n```", 7));
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head), ("```\na\n```\n\n", 11), "the blank lines go and the last block gets a paragraph below it");
    let l = r.relayout();
    assert_eq!(l.paras.iter().map(|p| (p.role, p.text.as_str())).collect::<Vec<_>>(), [(Role::Code, "a"), (Role::Body, "")]);
    // A paragraph below takes the caret; anything else gets an empty paragraph first.
    assert_eq!(run_enter("```\na\n\n|\n```\n\nz"), "```\na\n```\n\n|z");
    assert_eq!(run_enter("```\na\n\n|\n```\n# h"), "```\na\n```\n\n|\n\n# h");
    assert_eq!(run_enter("```\na\n\n|\n```\n\n# h"), "```\na\n```\n\n|\n\n# h");
    assert_eq!(run_enter("```\n\n\n|\n```"), "```\n\n```\n\n|");
    // Two blank lines are needed, and only at the end of the body.
    assert_eq!(run_enter("```\na\n|\n```"), "```\na\n\n|\n```");
    assert_eq!(run_enter("```\na\n\n|\nb\n```"), "```\na\n\n\n|\nb\n```");
    // Shift+Enter and Cmd/Ctrl+Enter leave at once and drop nothing.
    assert_eq!(enter_at("```\na|\n\n```\n\nz", true).unwrap(), "```\na\n\n```\n\n|z");
    let exit = |s: &str| {
        let (src, at) = caret(s);
        keys::exit_block(&src, at).map(|c| show(&src, &c))
    };
    assert_eq!(exit("```\na|\n```").as_deref(), Some("```\na\n```\n\n|"));
    assert_eq!(exit("x\n\n```\n|\n```\n\ny\n").as_deref(), Some("x\n\n```\n\n```\n\n|y\n"));
    assert_eq!(exit("x\n\n```\na|\n```\n\n\n\ny").as_deref(), Some("x\n\n```\na\n```\n\n|\n\ny"));
    assert_eq!(exit("a|\n"), None);
}

#[test]
fn backspace_and_delete_stay_in_a_code_body_and_an_empty_one_goes_away() {
    use Unit::{Grapheme as G, Line, Word};
    let cases = [
        ("x\n\n```\n|\n```\n\ny", true, G, "x\n\n|\n\ny"),
        ("x\n\n```js\n|\n```", true, Word, "x\n\n|"),
        ("```\n|\n```\n\ny", true, Line, "|\n\ny"),
        ("```\n|```", true, G, "|"),
        ("```\n|\n```", false, G, "```\n|\n```"),
        ("x\n```\n|ab\n```", true, G, "x\n```\n|ab\n```"),
        ("x\n```js\n|ab\n```", true, Word, "x\n```js\n|ab\n```"),
        ("```\n|ab\n```", true, Line, "```\n|ab\n```"),
        ("```\nab|\n```\nx", false, G, "```\nab|\n```\nx"),
        ("```\nab|\n```\n\nx", false, Word, "```\nab|\n```\n\nx"),
        ("```\nab|\n```", false, Line, "```\nab|\n```"),
        ("```\nab c|\n```", true, Word, "```\nab |\n```"),
        ("```\na|b\n```", true, G, "```\n|b\n```"),
        // From outside, the caret goes into the block and no fence is touched.
        ("```\nx\n```\n|y", true, G, "```\nx|\n```\ny"),
        ("```\nx\n```\n\n|y", true, G, "```\nx|\n```\n\ny"),
        ("y|\n```js\nx\n```", false, G, "y\n```js\n|x\n```"),
        ("y|\n\n```js\nx\n```", false, G, "y\n\n```js\n|x\n```"),
        ("y|\n\n```js\nx\n```", false, Word, "y\n\n```js\n|x\n```"),
    ];
    for (from, back, unit, to) in cases {
        assert_eq!(del(from, back, unit), to, "{from:?} back={back} {unit:?}");
    }
    // A range that covers a whole block, fences and all, is an ordinary range.
    let mut r = Rig::new("x\n\n```\nab\n```\n\ny", 1);
    r.ed.select(&mut r.doc, 1, 13);
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!((r.text().as_str(), r.ed.head), ("x\n\ny", 1));
    // Typing into a body that has no line of its own makes one.
    let mut r = Rig::new("```\n```", 4);
    r.type_("a");
    assert_eq!((r.text().as_str(), r.ed.head), ("```\na\n```", 5));
}

#[test]
fn tab_indents_the_lines_of_a_code_body_the_selection_touches() {
    let run = |s: &str, outdent: bool| {
        let (src, at) = caret(s);
        tab(&src, at..at, outdent).map(|c| show(&src, &c))
    };
    assert_eq!(run("```\na|b\nc\n```", false).as_deref(), Some("```\n  a|b\nc\n```"));
    assert_eq!(run("```\n|ab\n```", false).as_deref(), Some("```\n  |ab\n```"));
    assert_eq!(run("```\n   a|b\n```", true).as_deref(), Some("```\n a|b\n```"));
    assert_eq!(run("```\n a|\n```", true).as_deref(), Some("```\na|\n```"));
    assert_eq!(run("```\nab|\n```", true), None);
    assert_eq!(run("a|b", false), None);
    // The selection follows the text, so one that starts at a line start ends up after the new indent.
    let src = "```\na\n  b\nc\n```\n\n- d";
    let sel = |sel: Range<usize>, outdent: bool| tab(src, sel, outdent).map(|c| show(src, &c));
    assert_eq!(sel(4..8, false).as_deref(), Some("```\n  [a\n    ]b\nc\n```\n\n- d"));
    assert_eq!(sel(4..8, true).as_deref(), Some("```\n[a\n]b\nc\n```\n\n- d"));
    // A line the selection only reaches the start of is not touched, and nothing outside the body is.
    assert_eq!(sel(4..10, false).as_deref(), Some("```\n  [a\n    b\n]c\n```\n\n- d"));
    assert_eq!(sel(6..src.len(), false).as_deref(), Some("```\na\n  [  b\n  c\n```\n\n- d]"));
}

#[test]
fn select_all_in_a_code_body_selects_the_body_and_paste_there_is_raw() {
    let mut r = Rig::new("x\n\n```\nab\ncd\n```\n\ny", 9);
    r.ed.select_all(&mut r.doc);
    assert_eq!(r.ed.sel(), 7..12);
    r.ed.select(&mut r.doc, 0, 0);
    r.ed.select_all(&mut r.doc);
    assert_eq!(r.ed.sel(), 0..r.text().len());
    let mut r = Rig::new("x\n\n```\nab\n```", 9);
    r.ed.select(&mut r.doc, 7, 9);
    let table = "| a | b |\n|---|---|\n| 1 | 2 |\n";
    r.ed.paste(&mut r.doc, table);
    assert_eq!(r.text(), format!("x\n\n```\n{table}\n```"), "no table embed in a code body");
    let mut p = Rig::new("x", 1);
    p.ed.paste(&mut p.doc, table);
    assert!(p.text().contains('\u{1}'), "a table is made of it elsewhere");
    let mut b = Rig::new("```\n```", 4);
    b.ed.paste(&mut b.doc, "ab");
    assert_eq!((b.text().as_str(), b.ed.head), ("```\nab\n```", 6));
}

#[test]
fn set_language_rewrites_the_info_string_of_the_block_holding_the_offset() {
    let run = |s: &str, value: &str| {
        let (src, at) = caret(s);
        keys::set_language(&src, at, at, value, at..at).map(|c| show(&src, &c))
    };
    let cases = [
        ("```\nx|\n```", "js", Some("```js\nx|\n```")),
        ("```js\n|x\n```", "", Some("```\n|x\n```")),
        ("```js\nx|\n```", "rust", Some("```rust\nx|\n```")),
        ("~~~py\nx|\n~~~", "rust", Some("~~~rust\nx|\n~~~")),
        ("````\n```\nx|\n````", "go", Some("````go\n```\nx|\n````")),
        ("  ```js\nx|\n```", "c", Some("  ```c\nx|\n```")),
        ("a\n\n```\nx\n```\n\nb|", "sql", None),
        ("a\n\n```\n|\n```\n\nb", "sql", Some("a\n\n```sql\n|\n```\n\nb")),
        ("```\n|```", "sql", Some("```sql\n|```")),
        // The same language again is no change, however it is spelled: a value outside the list stays as it is.
        ("```js\nx|\n```", "js", None),
        ("```weird\nx|\n```", "weird", None),
        ("``` py  extra\nx|\n```", "py", None),
        ("```\nx|\n```", "", None),
        // No diagram or display math has a language to set.
        ("```mermaid\ngraph|\n```", "js", None),
        ("plain|", "js", None),
        ("$$\nx|\n$$", "js", None),
        ("$$x|$$", "js", None),
    ];
    for (from, value, to) in cases {
        assert_eq!(run(from, value).as_deref(), to, "{from:?} {value:?}");
    }
    // The selection follows the text wherever it is, and any offset in the block finds it.
    let src = "x\n\n```\nab\ncd\n```\n\ny";
    let c = keys::set_language(src, 8, 3, "js", 8..14).unwrap();
    assert_eq!((apply(src, &c), c.sel), ("x\n\n```js\nab\ncd\n```\n\ny".to_owned(), (10, 16)));
    for at in [3, 5, 7, 8, 11] {
        assert!(keys::set_language(src, 8, at, "js", 0..0).is_some(), "{at}");
    }
    assert_eq!((keys::code_lang(src, 9, 9), keys::code_lang("```c#\nx\n```", 6, 6), keys::code_lang(src, 0, 0)), (Some(""), Some("c#"), None));
    // The caret decides what is a block: a fence typed above one is text, so the block below keeps its own fence.
    let typed = "```\n\n```js\nx\n```";
    assert_eq!(keys::code_lang(typed, 3, 11), Some("js"));
    assert_eq!(keys::code_lang(typed, 11, 11), Some(""));
}

#[test]
fn picking_a_language_is_its_own_undo_step_and_the_menu_closes_with_anything_else() {
    let mut r = Rig::new("x\n\n```\nab\n```", 10);
    let (opening, caret) = (3, r.ed.head);
    assert_eq!(r.ed.language_menu(&r.doc), None);
    r.ed.toggle_language(&r.doc, opening);
    let (m, rows) = r.ed.language_menu(&r.doc).unwrap();
    assert_eq!((m.at, m.pick, rows[m.pick].1), (opening, 0, ""), "it opens on the block's language");
    // Up and down walk the rows and wrap, and the caret stays where it was.
    r.ed.move_language(&r.doc, -1);
    assert_eq!(r.ed.language_menu(&r.doc).unwrap().0.pick, rows.len() - 1);
    r.ed.move_language(&r.doc, 1);
    r.ed.move_language(&r.doc, 1);
    let js = rows.iter().position(|r| r.1 == "javascript").unwrap();
    assert_eq!((r.ed.language_menu(&r.doc).unwrap().0.pick, r.ed.head, r.text().as_str()), (1, caret, "x\n\n```\nab\n```"));
    assert!(r.ed.pick_language(&mut r.doc, Some(js)));
    assert_eq!((r.text().as_str(), r.ed.head, r.ed.lang_menu), ("x\n\n```javascript\nab\n```", caret + "javascript".len(), None));
    let l = r.relayout();
    assert_eq!((l.paras[1].lang.as_deref(), l.paras[1].text.as_str()), (Some("javascript"), "ab"));
    // One undo takes it back, and a later pick works from the new language.
    r.ed.undo(&mut r.doc, false);
    assert_eq!(r.text(), "x\n\n```\nab\n```");
    assert_eq!(keys::block_body(&r.text(), r.ed.head), Some(7..9), "the caret is back in the body, not on the fence");
    assert_eq!(r.relayout().paras[1].role, Role::Code);
    r.ed.undo(&mut r.doc, true);
    assert_eq!((r.text().as_str(), keys::block_body(&r.text(), r.ed.head)), ("x\n\n```javascript\nab\n```", Some(17..19)));
    r.ed.undo(&mut r.doc, false);
    r.ed.toggle_language(&r.doc, opening);
    assert!(r.ed.pick_language(&mut r.doc, Some(js)));
    r.ed.toggle_language(&r.doc, opening);
    let (m, rows) = r.ed.language_menu(&r.doc).unwrap();
    assert_eq!(rows[m.pick].0, "JavaScript", "it opens on the new language");
    r.ed.toggle_language(&r.doc, opening);
    assert_eq!(r.ed.language_menu(&r.doc), None, "the chip again closes it");

    // A language the list does not have is its own last row: opening is no rewrite, and picking it is none either.
    let mut r = Rig::new("```py\nab\n```", 7);
    r.ed.toggle_language(&r.doc, 0);
    let (m, rows) = r.ed.language_menu(&r.doc).unwrap();
    assert_eq!((m.pick, rows.last().copied()), (rows.len() - 1, Some(("py", "py"))));
    assert!(r.ed.pick_language(&mut r.doc, None));
    assert_eq!((r.text().as_str(), r.ed.lang_menu), ("```py\nab\n```", None));
    r.ed.undo(&mut r.doc, false);
    assert_eq!(r.text(), "```py\nab\n```", "a pick that changes nothing leaves nothing to undo");

    // Any change of the selection or the text, and a block that is gone, close it.
    for act in [0, 1, 2] {
        let mut r = Rig::new("```\nab\n```", 5);
        r.ed.toggle_language(&r.doc, 0);
        assert!(r.ed.lang_menu.is_some());
        match act {
            0 => r.ed.select(&mut r.doc, 6, 6),
            1 => r.type_("x"),
            _ => r.mv(Dir::Left, false),
        }
        assert_eq!(r.ed.lang_menu, None, "{act}");
    }
    let mut r = Rig::new("ab", 1);
    r.ed.toggle_language(&r.doc, 0);
    assert_eq!(r.ed.language_menu(&r.doc), None, "no block there");
}

/// A page with the caret at `|`.
fn rig(s: &str) -> Rig {
    let (src, at) = caret(s);
    Rig::new(&src, at)
}

fn body(r: &Rig) -> Option<(String, bool)> {
    r.ed.nested(&r.doc).map(|n| (r.text()[n.body.clone()].to_owned(), n.block()))
}

#[test]
fn the_caret_enters_and_leaves_a_formula_by_the_arrows_and_a_click_on_its_picture() {
    // A display formula: Right and Down from above, Left and Up from below, all land in the body.
    for (from, dir, to) in [
        ("a|\n\n$$\nx\n$$\n\nb", Dir::Right, "a\n\n$$\n|x\n$$\n\nb"),
        ("a|\n\n$$\nx\n$$\n\nb", Dir::Down, "a\n\n$$\n|x\n$$\n\nb"),
        ("a\n\n$$\nx\n$$\n\n|b", Dir::Left, "a\n\n$$\nx|\n$$\n\nb"),
        ("a\n\n$$\nx\n$$\n\n|b", Dir::Up, "a\n\n$$\n|x\n$$\n\nb"),
        ("a\n\n$$\n|x\n$$\n\nb", Dir::Left, "a|\n\n$$\nx\n$$\nb".replace("\nb", "\n\nb").as_str()),
        ("a\n\n$$\nx|\n$$\n\nb", Dir::Right, "a\n\n$$\nx\n$$\n\n|b"),
        ("$$x$$\n\nb|", Dir::Left, "$$x$$\n\n|b"),
    ] {
        assert_eq!(go(from, dir), to, "{from:?} {dir:?}");
    }
    // The single-line form hides its delimiters, so the caret goes from before it to its body and out the other end.
    assert_eq!(go("|a\n\n$$x$$", Dir::Down), "a\n\n$$|x$$");
    assert_eq!(go("a\n\n$$x|$$\n\nb", Dir::Right), "a\n\n$$x$$\n\n|b");
    // An inline formula: the `$`s are single steps, so Right from before it is in its body, and the ends of the body are the edges.
    for (from, dir, to) in [
        ("a |$x$ b", Dir::Right, "a $|x$ b"),
        ("a $|x$ b", Dir::Left, "a |$x$ b"),
        ("a $x|$ b", Dir::Right, "a $x$| b"),
        ("a $x$| b", Dir::Left, "a $x|$ b"),
    ] {
        assert_eq!(go(from, dir), to, "{from:?} {dir:?}");
    }
    // A click on a picture puts the caret at the end of its source, and no drag follows.
    for (src, inside) in [("a\n\n$$\nx^2\n$$\n\nb", "x^2"), ("a $y+1$ b", "y+1"), ("$$z$$", "z")] {
        let mut r = Rig::new(src, 0);
        let l = r.relayout();
        let o = l.objects.iter().find(|o| o.edit.is_some()).unwrap();
        assert!(!r.ed.click(&mut r.doc, [o.rect[0] + o.rect[2] / 2.0, o.rect[1] + o.rect[3] / 2.0], 1, false));
        let at = src.find(inside).unwrap() + inside.len();
        assert_eq!((r.ed.sel(), body(&r).map(|b| b.0)), (at..at, Some(inside.to_owned())), "{src:?}");
    }
    // A click on plain text still drags.
    let mut r = Rig::new("a $x$ b", 0);
    let l = r.relayout();
    assert!(r.ed.click(&mut r.doc, [l.lines[0].pos[0] + 1.0, l.lines[0].pos[1] + 5.0], 1, false));
}

/// The source a popover edits at the caret, as the body text and the kind.
fn nest(r: &Rig) -> Option<(String, NestKind)> {
    r.ed.nested(&r.doc).map(|n| (r.text()[n.body.clone()].to_owned(), n.kind))
}

/// What the popover's field holds and has selected, as the page sees it.
fn field(r: &Rig) -> (String, Range<usize>) {
    let n = r.ed.nested(&r.doc).unwrap();
    let sel = r.ed.sel();
    (r.text()[n.body.clone()].to_owned(), sel.start - n.body.start..sel.end - n.body.start)
}

fn mermaid(s: &str) -> Rig {
    let r = rig(s);
    assert_eq!(nest(&r).map(|n| n.1), Some(NestKind::Mermaid), "{s:?}");
    r
}

#[test]
fn a_diagram_opens_its_popover_by_the_arrows_a_click_on_it_or_by_typing_its_fence() {
    // Whether the caret ends in the source, which is what opens the popover.
    for (from, dir, to, inside) in [
        ("a|\n\n```mermaid\ng\n```\n\nb", Dir::Right, "a\n\n```mermaid\n|g\n```\n\nb", true),
        ("a|\n\n```mermaid\ng\n```\n\nb", Dir::Down, "a\n\n```mermaid\n|g\n```\n\nb", true),
        ("a\n\n```mermaid\ng\n```\n\n|b", Dir::Left, "a\n\n```mermaid\ng|\n```\n\nb", true),
        ("a\n\n```mermaid\ng\n```\n\n|b", Dir::Up, "a\n\n```mermaid\n|g\n```\n\nb", true),
        ("a\n\n```mermaid\n|g\n```\n\nb", Dir::Left, "a|\n\n```mermaid\ng\n```\n\nb", false),
        ("a\n\n```mermaid\ng|\n```\n\nb", Dir::Right, "a\n\n```mermaid\ng\n```\n\n|b", false),
        ("a|\n\n~~~mermaid\n\n~~~\n\nb", Dir::Right, "a\n\n~~~mermaid\n|\n~~~\n\nb", true),
    ] {
        assert_eq!(go(from, dir), to, "{from:?} {dir:?}");
        let (src, at) = caret(to);
        assert_eq!(nest(&Rig::new(&src, at)).is_some(), inside, "{to:?}");
    }
    // A click on the picture, or on the stand-in of an empty one, puts the caret at the end of the source and starts no drag.
    for (src, inside) in [("a\n\n```mermaid\ngraph\n  A\n```\n\nb", "graph\n  A"), ("```mermaid\n\n```", "")] {
        let mut r = Rig::new(src, 0);
        let l = r.relayout();
        let o = l.objects.iter().find(|o| o.edit.is_some()).unwrap();
        assert!(!r.ed.click(&mut r.doc, [o.rect[0] + o.rect[2] / 2.0, o.rect[1] + o.rect[3] / 2.0], 1, false));
        let at = src.find(inside).unwrap() + inside.len() + if inside.is_empty() { 11 } else { 0 };
        assert_eq!((r.ed.sel(), nest(&r)), (at..at, Some((inside.to_owned(), NestKind::Mermaid))), "{src:?}");
    }
    // The fence typed in a paragraph is text until the space (or Enter at its end), which makes the block with the caret in its empty body.
    let mut r = Rig::new("a\n\n", 3);
    type_keys(&mut r, "```mermaid");
    assert_eq!(nest(&r), None);
    type_keys(&mut r, " ");
    assert_eq!((r.text().as_str(), r.ed.head, nest(&r)), ("a\n\n```mermaid\n\n```", 14, Some((String::new(), NestKind::Mermaid))));
    let mut r = rig("a\n\n```mermaid|");
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head, nest(&r)), ("a\n\n```mermaid\n\n```", 14, Some((String::new(), NestKind::Mermaid))));
    // A diagram is its own block, not a language: the code block menu does not list it.
    let mut r = rig("a\n\n```js\nx|\n```");
    r.ed.toggle_language(&r.doc, 3);
    let (_, rows) = r.ed.language_menu(&r.doc).unwrap();
    assert!(rows.iter().all(|r| r.1 != "mermaid"));
}

#[test]
fn a_diagram_popover_mirrors_its_text_and_selection_and_follows_undo_and_remote_edits() {
    let mut r = mermaid("a\n\n```mermaid\ng|\n```\n\nb");
    r.ed.nested_replace(&mut r.doc, "gr", 1..2);
    assert_eq!((r.text().as_str(), r.ed.sel(), field(&r)), ("a\n\n```mermaid\ngr\n```\n\nb", 15..16, ("gr".into(), 1..2)));
    // A line of its own is part of the source, and a bare body (no line between the fences) gets one made.
    r.ed.nested_replace(&mut r.doc, "gr\n  x", 6..6);
    assert_eq!(nest(&r), Some(("gr\n  x".into(), NestKind::Mermaid)));
    let mut bare = mermaid("```mermaid\n|```");
    bare.ed.nested_replace(&mut bare.doc, "g", 1..1);
    assert_eq!((bare.text().as_str(), nest(&bare)), ("```mermaid\ng\n```", Some(("g".into(), NestKind::Mermaid))));
    // Typing groups into one undo step; undo and redo move the page text under the popover.
    let mut r = mermaid("```mermaid\ng|\n```");
    r.ed.nested_replace(&mut r.doc, "gx", 2..2);
    r.ed.nested_replace(&mut r.doc, "gxy", 3..3);
    r.ed.undo(&mut r.doc, false);
    assert_eq!((r.text().as_str(), field(&r).0), ("```mermaid\ng\n```", "g".into()));
    r.ed.undo(&mut r.doc, true);
    assert_eq!((r.text().as_str(), field(&r)), ("```mermaid\ngxy\n```", ("gxy".into(), 3..3)));
    // Someone else's edit above it moves the source, and the caret in it.
    let mut r = mermaid("a\n\n```mermaid\ng|\n```");
    let mut other = Document::new();
    other.apply_update(&r.doc.encode()).unwrap();
    other.edit_page_text(r.id, 0..0, "new\n\n");
    r.doc.apply_update(&other.encode()).unwrap();
    r.relayout();
    assert_eq!((r.text().as_str(), r.ed.head, nest(&r)), ("new\n\na\n\n```mermaid\ng\n```", 20, Some(("g".into(), NestKind::Mermaid))));
}

#[test]
fn enter_in_a_diagram_is_a_line_with_the_indent_and_three_in_a_row_leave_it_and_the_other_exits_keep_the_source() {
    // Enter is a new line with the same indentation, also at the end of the text, where a formula would be left.
    let mut r = mermaid("```mermaid\n  graph|\n```");
    assert!(r.ed.nested_enter(&mut r.doc, "  graph", 7..7));
    assert_eq!((r.text().as_str(), r.ed.head, field(&r)), ("```mermaid\n  graph\n  \n```", 21, ("  graph\n  ".into(), 10..10)));
    // A selection is replaced first, and the line breaks where the caret is.
    let mut r = mermaid("```mermaid\nab|\n```");
    assert!(r.ed.nested_enter(&mut r.doc, "ab", 1..1));
    assert_eq!(r.text(), "```mermaid\na\nb\n```");
    // Two blank lines at the very end and Enter leave the block, dropping them, for the paragraph below (made when it is the last block).
    let mut r = mermaid("```mermaid\ng|\n```");
    for _ in 0..2 {
        let (t, sel) = field(&r);
        assert!(r.ed.nested_enter(&mut r.doc, &t, sel) && nest(&r).is_some());
    }
    assert_eq!(field(&r).0, "g\n\n");
    let (t, sel) = field(&r);
    assert!(r.ed.nested_enter(&mut r.doc, &t, sel));
    assert_eq!((at_caret(&r).as_str(), nest(&r)), ("```mermaid\ng\n```\n\n|", None));
    // With a non-paragraph below, one is made; with a paragraph below, the caret goes to it.
    for (src, to) in [("```mermaid\ng\n\n|\n```\n\n# h", "```mermaid\ng\n```\n\n|\n\n# h"), ("```mermaid\ng\n\n|\n```\n\nb", "```mermaid\ng\n```\n\n|b")] {
        let mut r = rig(src);
        let (t, sel) = field(&r);
        assert!(r.ed.nested_enter(&mut r.doc, &t, sel));
        assert_eq!(at_caret(&r), to);
    }
    // Shift-Enter, Cmd/Ctrl-Enter and Escape leave without dropping anything.
    for (src, to) in [("```mermaid\ng\n\n|\n```", "```mermaid\ng\n\n\n```\n\n|"), ("a\n\n```mermaid\ng|\n```\n\nb", "a\n\n```mermaid\ng\n```\n\n|b")] {
        let mut r = rig(src);
        r.ed.nested_exit(&mut r.doc);
        assert_eq!((at_caret(&r).as_str(), nest(&r)), (to, None), "{src:?}");
    }
    // A formula still leaves at the end with Enter, and a diagram's Tab is no formula's.
    let mut r = rig("$$\nx|\n$$");
    assert!(r.ed.nested_enter(&mut r.doc, "x", 1..1) && nest(&r).is_none());
}

#[test]
fn a_diagrams_tab_and_arrows_and_backspace_work_on_its_source_like_a_code_block() {
    let mut r = mermaid("```mermaid\na|\nb\n```");
    assert!(r.ed.nested_tab(&mut r.doc, "a\nb", 1..1, false));
    assert_eq!(r.text(), "```mermaid\n  a\nb\n```");
    assert!(r.ed.nested_tab(&mut r.doc, "  a\nb", 0..5, false));
    assert_eq!((r.text().as_str(), nest(&r).unwrap().0), ("```mermaid\n    a\n  b\n```", "    a\n  b".into()));
    assert!(r.ed.nested_tab(&mut r.doc, "    a\n  b", 0..9, true));
    assert_eq!(r.text(), "```mermaid\n  a\nb\n```");
    // Not for a formula, which leaves the key to its field.
    for src in ["$$\nx|\n$$", "a $x|$ b"] {
        let mut r = rig(src);
        assert!(!r.ed.nested_tab(&mut r.doc, "x", 1..1, false));
        assert_eq!(at_caret(&r), src);
    }
    // The arrows leave only from the edge they go to: Left and Up from the start, Right and Down from the end, on the first or last line.
    let cases = [
        ("a\n\n```mermaid\nxy|\n```\n\nb", "xy", 0..0, Dir::Left, Some(1)),
        ("a\n\n```mermaid\nxy|\n```\n\nb", "xy", 0..0, Dir::Up, Some(1)),
        ("a\n\n```mermaid\nxy|\n```\n\nb", "xy", 2..2, Dir::Right, Some(22)),
        ("a\n\n```mermaid\nxy|\n```\n\nb", "xy", 2..2, Dir::Down, Some(22)),
        ("a\n\n```mermaid\nxy|\n```\n\nb", "xy", 1..1, Dir::Left, None),
        ("a\n\n```mermaid\nxy|\n```\n\nb", "xy", 0..2, Dir::Right, None),
        ("a\n\n```mermaid\nxy|\n```\n\nb", "x\ny", 3..3, Dir::Up, None),
        ("a\n\n```mermaid\nxy|\n```\n\nb", "x\ny", 1..1, Dir::Down, None),
    ];
    for (src, text, sel, dir, to) in cases {
        let mut r = rig(src);
        let before = r.ed.head;
        assert_eq!(r.ed.nested_arrow(&mut r.doc, text, sel.clone(), dir), to.is_some(), "{src:?} {sel:?} {dir:?}");
        assert_eq!(r.ed.head, to.unwrap_or(before), "{src:?} {sel:?} {dir:?}");
    }
    // Backspace on an empty source replaces the block with an empty paragraph, the caret in it; the popover losing the focus leaves the caret after the block.
    let mut r = mermaid("a\n\n```mermaid\n|\n```\n\nb");
    r.ed.nested_replace(&mut r.doc, "", 0..0);
    r.ed.nested_delete(&mut r.doc);
    assert_eq!((r.text().as_str(), r.ed.head, nest(&r)), ("a\n\n\n\nb", 3, None));
    let mut r = mermaid("a\n\n```mermaid\ng|\n```\n\nb");
    r.ed.nested_close(&mut r.doc);
    assert_eq!((at_caret(&r).as_str(), nest(&r)), ("a\n\n```mermaid\ng\n```\n\n|b", None));
}

#[test]
fn a_figure_opens_its_popover_as_one_line_and_leaves_for_the_paragraphs_around_it() {
    let fig = "![c](blob:1-0 \"t\")";
    for (from, dir, to) in [
        (format!("a|\n\n{fig}\n\nb"), Dir::Down, format!("a\n\n|{fig}\n\nb")),
        (format!("a|\n\n{fig}\n\nb"), Dir::Right, format!("a\n\n|{fig}\n\nb")),
        (format!("a\n\n{fig}\n\n|b"), Dir::Up, format!("a\n\n|{fig}\n\nb")),
        (format!("a\n\n{fig}\n\n|b"), Dir::Left, format!("a\n\n{fig}|\n\nb")),
    ] {
        let mut r = rig(&from);
        r.mv(dir, false);
        assert_eq!((at_caret(&r), nest(&r)), (to, Some((fig.to_owned(), NestKind::Figure))), "{from:?} {dir:?}");
    }
    // The arrows leave from the edges, even at the very start of the page.
    let mut r = rig(&format!("|{fig}"));
    assert!(r.ed.nested_arrow(&mut r.doc, fig, 0..0, Dir::Left));
    assert_eq!(r.ed.head, 0);
    let mut r = rig(&format!("a\n\n|{fig}\n\nb"));
    assert!(r.ed.nested_arrow(&mut r.doc, fig, 0..0, Dir::Left) && at_caret(&r) == format!("a|\n\n{fig}\n\nb"));
    // Enter leaves for the paragraph after it, made when there is none; the source is one line.
    for (src, to) in [(format!("a\n\n{fig}|\n\nb"), format!("a\n\n{fig}\n\n|b")), (format!("{fig}|"), format!("{fig}\n\n|")), (format!("{fig}|\nb"), format!("{fig}\n\n|b"))] {
        let mut r = rig(&src);
        assert!(r.ed.nested_enter(&mut r.doc, fig, fig.len()..fig.len()), "{src:?}");
        assert_eq!((at_caret(&r), nest(&r)), (to, None), "{src:?}");
    }
    let mut r = rig(&format!("{fig}|"));
    r.ed.nested_replace(&mut r.doc, "![c](x)\nz", 0..0);
    assert_eq!(r.text(), "![c](x) z");
    // A figure that is no longer one leaves the popover and the text stays.
    let mut r = rig(&format!("a\n\n{fig}|"));
    r.ed.nested_replace(&mut r.doc, "![c](blob", 9..9);
    assert_eq!((r.text().as_str(), nest(&r)), ("a\n\n![c](blob", None));
    // A click on its picture opens it.
    let mut r = Rig::new(&format!("a\n\n{fig}\n\nb"), 0);
    let l = r.relayout();
    let o = l.objects.iter().find(|o| o.edit.is_some()).unwrap();
    assert!(!r.ed.click(&mut r.doc, [o.rect[0] + 1.0, o.rect[1] + 1.0], 1, false));
    assert_eq!(nest(&r), Some((fig.to_owned(), NestKind::Figure)));
}

#[test]
fn up_and_down_enter_an_inline_formula_whose_picture_is_over_the_column() {
    let (formula, plain) = ("ab $xyz$ cd", "wwwwwwwwwwwwwwww");
    for (src, from, dir) in [(format!("{formula}\n\n{plain}"), formula.len() + 2, Dir::Up), (format!("{plain}\n\n{formula}"), 0, Dir::Down)] {
        let l = Rig::new(&src, 0).ed.laid.clone().unwrap();
        let o = l.objects.iter().find(|o| o.edit.is_some()).unwrap();
        let src_range = o.edit.clone().unwrap();
        let landed: Vec<_> = (from..=from + plain.len())
            .map(|at| {
                let mut r = Rig::new(&src, at);
                r.mv(dir, false);
                (l.caret(at, false).unwrap().x, r.ed.head, body(&r).is_some())
            })
            .collect();
        assert!(landed.iter().any(|l| l.2), "some column is over the picture: {landed:?}");
        for (x, head, inside) in landed {
            assert_eq!(inside, o.rect[0] <= x && x < o.rect[0] + o.rect[2], "{dir:?} from column {x}");
            // At the end of the source that the column is nearer to.
            assert!(!inside || head == if x < o.rect[0] + o.rect[2] / 2.0 { src_range.start } else { src_range.end }, "{dir:?} from column {x}");
        }
    }
}

#[test]
fn a_formula_is_made_by_the_slash_menu_dollars_and_a_space_or_enter_and_the_caret_opens_it() {
    let mut r = Rig::new("a\n\n/math", 9);
    let (active, items) = r.ed.slash(&r.doc).unwrap();
    r.ed.pick_slash(&mut r.doc, &active, items.iter().find(|i| i.title == "Math block").unwrap());
    assert_eq!((r.text().as_str(), r.ed.head, body(&r)), ("a\n\n$$\n\n$$", 6, Some((String::new(), true))));
    let mut r = Rig::new("a\n\n", 3);
    type_keys(&mut r, "$$");
    assert_eq!(body(&r), None, "until the space it is text");
    type_keys(&mut r, " ");
    assert_eq!((r.text().as_str(), r.ed.head, body(&r)), ("a\n\n$$\n\n$$", 6, Some((String::new(), true))));
    let mut r = rig("a\n\n$$|");
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head, body(&r)), ("a\n\n$$\n\n$$", 6, Some((String::new(), true))));
    // Typed above a formula that is closed, the new `$$` is text until then and pairs with nothing.
    let mut r = Rig::new("\n\n$$\nx\n$$", 0);
    type_keys(&mut r, "$$");
    let l = r.relayout();
    assert_eq!((l.paras[0].text.as_str(), l.paras[1].widget.clone(), r.ed.head), ("$$", Some(Widget::Math("x".into())), 2));
    type_keys(&mut r, " ");
    assert_eq!((r.text().as_str(), r.ed.head), ("$$\n\n$$\n\n$$\nx\n$$", 3));
    // `$$x$$` typed as a paragraph is the formula at once, with the caret at the end of its source.
    let mut r = Rig::new("", 0);
    type_keys(&mut r, "$$x$$");
    assert_eq!((r.ed.head, body(&r)), (3, Some(("x".into(), true))));
}

#[test]
fn typing_the_closing_dollar_makes_the_formula_and_the_caret_goes_after_it() {
    let mut r = Rig::new("", 0);
    type_keys(&mut r, "a $x+1");
    assert_eq!(body(&r), None);
    type_keys(&mut r, "$");
    let l = r.relayout();
    assert_eq!((l.paras[0].objects.len(), l.paras[0].text.as_str(), r.ed.head, body(&r)), (1, "a \u{a0}", 7, None), "drawn, the caret after it, no popover");
    // Currency is not a formula, nor is a box that starts or ends with a space.
    for typed in ["it costs $5 and $6", "a $ x$", "a $x $", "a \\$x$", "a $$x$"] {
        let mut r = Rig::new("", 0);
        type_keys(&mut r, typed);
        let l = r.relayout();
        assert!(l.paras[0].objects.is_empty() && l.paras[0].text == typed, "{typed:?}");
    }
}

#[test]
fn the_popover_text_goes_into_the_page_with_its_selection_and_a_display_formula_has_lines() {
    let mut r = rig("a\n\n$$\nx|\n$$\n\nb");
    r.ed.nested_replace(&mut r.doc, "x+y", 1..2);
    assert_eq!((r.text().as_str(), r.ed.sel(), body(&r)), ("a\n\n$$\nx+y\n$$\n\nb", 7..8, Some(("x+y".into(), true))));
    // The same again is no change; a new line is part of a display formula's source.
    let before = r.text();
    r.ed.nested_replace(&mut r.doc, "x+y", 1..2);
    assert_eq!(r.text(), before);
    r.ed.nested_replace(&mut r.doc, "x+y\nz", 5..5);
    assert_eq!((r.text().as_str(), r.ed.head), ("a\n\n$$\nx+y\nz\n$$\n\nb", 11));
    assert_eq!(body(&r), Some(("x+y\nz".into(), true)));
    // An inline formula has one line.
    let mut r = rig("a $x|$ b");
    r.ed.nested_replace(&mut r.doc, "x\ny", 3..3);
    assert_eq!((r.text().as_str(), r.ed.head), ("a $x y$ b", 6));
    // Typing groups into one undo step, and undo and redo move the page text under the popover.
    let mut r = rig("a $x|$ b");
    r.ed.nested_replace(&mut r.doc, "xy", 2..2);
    r.ed.nested_replace(&mut r.doc, "xyz", 3..3);
    r.ed.undo(&mut r.doc, false);
    assert_eq!((r.text().as_str(), body(&r)), ("a $x$ b", Some(("x".into(), false))));
    r.ed.undo(&mut r.doc, true);
    assert_eq!((r.text().as_str(), body(&r)), ("a $xyz$ b", Some(("xyz".into(), false))));
    // Someone else's edit before it moves the body, and the caret in it.
    let mut r = rig("a $x|$ b");
    let mut other = Document::new();
    other.apply_update(&r.doc.encode()).unwrap();
    other.edit_page_text(r.id, 0..0, "new ");
    r.doc.apply_update(&other.encode()).unwrap();
    r.relayout();
    assert_eq!((r.text().as_str(), r.ed.head, body(&r)), ("new a $x$ b", 8, Some(("x".into(), false))));
    // A formula that does not lay out is still a formula while the caret is in it, and text when it is not.
    let mut r = rig("a $\\nosuchcmd|$ b");
    assert_eq!(body(&r), Some(("\\nosuchcmd".into(), false)));
    let l = r.relayout();
    assert_eq!((l.paras[0].objects.len(), l.objects.iter().map(|o| o.kind.clone()).collect::<Vec<_>>()), (1, vec![ObjKind::Missing]));
    r.ed.select(&mut r.doc, 0, 0);
    let l = r.relayout();
    assert_eq!((l.paras[0].objects.len(), l.paras[0].text.as_str()), (0, "a $\\nosuchcmd$ b"));
}

#[test]
fn enter_and_the_escape_keys_leave_a_formula_and_backspace_on_an_empty_one_deletes_it() {
    // Enter at the very end leaves a display formula, anywhere else it is a new line for the field.
    let mut r = rig("a\n\n$$\nxy|\n$$\n\nb");
    assert!(!r.ed.nested_enter(&mut r.doc, "xy", 1..1));
    assert!(!r.ed.nested_enter(&mut r.doc, "xy", 0..2));
    assert!(r.ed.nested_enter(&mut r.doc, "xy", 2..2));
    assert_eq!((r.text().as_str(), r.ed.head, body(&r)), ("a\n\n$$\nxy\n$$\n\nb", 13, None), "in the paragraph below");
    // Leaving the last block makes the paragraph, and so does a block that is not a paragraph below it.
    for (src, to) in [("$$\nx|\n$$", "$$\nx\n$$\n\n|"), ("$$\nx|\n$$\n\n# h", "$$\nx\n$$\n\n|\n\n# h"), ("$$x|$$", "$$x$$\n\n|")] {
        let mut r = rig(src);
        r.ed.nested_exit(&mut r.doc);
        let mut shown = r.text();
        shown.insert(r.ed.head, '|');
        assert_eq!((shown.as_str(), body(&r)), (to, None), "{src:?}");
    }
    // An inline formula: Enter anywhere, and every exit, put the caret right after it.
    for exit in 0..2 {
        let mut r = rig("a $xy|$ b");
        if exit == 0 {
            assert!(r.ed.nested_enter(&mut r.doc, "xy", 0..0));
        } else {
            r.ed.nested_exit(&mut r.doc);
        }
        assert_eq!((r.ed.head, body(&r)), (6, None));
    }
    // The arrows leave only from the edge they go to, and land before or after the formula (the block above or below for a display one).
    // `None` stays in the formula for the field to move in.
    let cases = [
        ("a\n\n$$\nxy|\n$$\n\nb", "xy", 0..0, Dir::Left, Some(1)),
        ("a\n\n$$\nxy|\n$$\n\nb", "xy", 0..0, Dir::Up, Some(1)),
        ("a\n\n$$\nxy|\n$$\n\nb", "xy", 2..2, Dir::Right, Some(13)),
        ("a\n\n$$\nxy|\n$$\n\nb", "xy", 2..2, Dir::Down, Some(13)),
        ("a\n\n$$\nxy|\n$$\n\nb", "xy", 1..1, Dir::Left, None),
        ("a\n\n$$\nxy|\n$$\n\nb", "xy", 0..2, Dir::Right, None),
        ("a\n\n$$\nxy|\n$$\n\nb", "x\ny", 1..1, Dir::Up, Some(1)),
        ("a\n\n$$\nxy|\n$$\n\nb", "x\ny", 3..3, Dir::Up, None),
        ("a\n\n$$\nxy|\n$$\n\nb", "x\ny", 1..1, Dir::Down, None),
        ("a $xy|$ b", "xy", 0..0, Dir::Left, Some(2)),
        ("a $xy|$ b", "xy", 0..0, Dir::Up, Some(2)),
        ("a $xy|$ b", "xy", 2..2, Dir::Right, Some(6)),
        ("a $xy|$ b", "xy", 2..2, Dir::Down, Some(6)),
        ("a $xy|$ b", "xy", 1..1, Dir::Right, None),
    ];
    for (src, text, sel, dir, to) in cases {
        let mut r = rig(src);
        let before = r.ed.head;
        assert_eq!(r.ed.nested_arrow(&mut r.doc, text, sel.clone(), dir), to.is_some(), "{src:?} {sel:?} {dir:?}");
        assert_eq!(r.ed.head, to.unwrap_or(before), "{src:?} {sel:?} {dir:?}");
    }
    // What was typed since the page last saw the popover goes into the page first.
    let mut r = rig("a $x|$ b");
    assert!(r.ed.nested_arrow(&mut r.doc, "xy", 2..2, Dir::Right));
    assert_eq!((r.text().as_str(), r.ed.head), ("a $xy$ b", 6));
    // Backspace on an empty one: a display formula becomes an empty paragraph, an inline one is gone.
    let mut r = rig("a\n\n$$\n|\n$$\n\nb");
    r.ed.nested_replace(&mut r.doc, "", 0..0);
    r.ed.nested_delete(&mut r.doc);
    assert_eq!((r.text().as_str(), r.ed.head, body(&r)), ("a\n\n\n\nb", 3, None));
    let mut r = rig("a $x|$ b");
    r.ed.nested_replace(&mut r.doc, "", 0..0);
    assert_eq!((r.text().as_str(), r.ed.head, body(&r)), ("a  b", 2, None));
    // The popover losing the focus leaves the caret after the formula.
    let mut r = rig("a $x|$ b");
    r.ed.nested_close(&mut r.doc);
    assert_eq!((r.ed.head, body(&r)), (5, None));
    // Right and Down at the end of the last block leave it for a new paragraph.
    let mut r = rig("a\n\n$$\nx|\n$$");
    assert!(r.ed.nested_arrow(&mut r.doc, "x", 1..1, Dir::Right));
    assert_eq!((r.text().as_str(), r.ed.head, body(&r)), ("a\n\n$$\nx\n$$\n\n", 12, None));
}

#[test]
fn a_list_item_through_enter_type_tab_enter_enter_backspace() {
    let mut r = Rig::new("- one", 5);
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head), ("- one\n- ", 8));
    r.type_("two");
    r.ed.tab(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head), ("- one\n  - two", 13));
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head), ("- one\n  - two\n  - ", 18));
    r.ed.tab(&mut r.doc, false);
    assert_eq!(r.text(), "- one\n  - two\n    - ");
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head), ("- one\n  - two\n\n", 15), "an empty item, indent and all, becomes a paragraph");
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!((r.text().as_str(), r.ed.head), ("- one\n  - two", 13));
    r.ed.tab(&mut r.doc, true);
    assert_eq!((r.text().as_str(), r.ed.head), ("- one\n- two", 11));
    // At the start of the item's text Backspace clears the marker, and the next Backspace joins the paragraph up.
    r.mv(Dir::Left, false);
    r.mv(Dir::Left, false);
    r.mv(Dir::Left, false);
    assert_eq!(r.ed.head, 8);
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!((r.text().as_str(), r.ed.head), ("- one\ntwo", 6));
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!((r.text().as_str(), r.ed.head), ("- onetwo", 5));
}

#[test]
fn a_callout_through_enter_type_enter_enter_backspace() {
    let mut r = Rig::new("> [!info] Info", 14);
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head), ("> [!info] Info\n> ", 17));
    r.type_("Body");
    r.ed.enter(&mut r.doc, true);
    assert_eq!(r.text(), "> [!info] Info\n> Body\n> ", "Shift+Enter is a new line in a callout too");
    r.type_("more");
    r.ed.enter(&mut r.doc, false);
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head), ("> [!info] Info\n> Body\n> more\n\n", 30), "a blank last line leaves the callout");
    let l = r.relayout();
    assert_eq!(l.paras.len(), 2);
    assert_eq!((l.paras[0].callout, l.paras[0].text.as_str()), (Some(0), "[!info] Info\nBody\nmore"));
    assert!(l.paras[1].text.is_empty() && l.paras[1].callout.is_none());
    r.type_("after");
    for _ in 0..5 {
        r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    }
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!((r.text().as_str(), r.ed.head), ("> [!info] Info\n> Body\n> more", 28), "Backspace in the empty paragraph below returns to the callout");
    // In the middle of the line the callout splits the line, whatever follows moves down.
    r.ed.select(&mut r.doc, 26, 26);
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head), ("> [!info] Info\n> Body\n> mo\n> re", 29));
    // Backspace at the start of a later line joins it to the one above.
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!((r.text().as_str(), r.ed.head), ("> [!info] Info\n> Body\n> more", 26));
}

#[test]
fn a_quote_through_enter_type_split_backspace_backspace() {
    let mut r = Rig::new("", 0);
    type_keys(&mut r, "> ab");
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head), ("> ab\n\n", 6), "Enter at the end of a plain quote leaves it");
    type_keys(&mut r, "x");
    r.ed.select(&mut r.doc, 3, 3);
    r.ed.enter(&mut r.doc, false);
    assert_eq!((r.text().as_str(), r.ed.head), ("> a\n\n> b\n\nx", 7), "in the middle the quote is split in two");
    let l = r.relayout();
    assert_eq!(l.paras.iter().map(|p| (p.quote, p.text.as_str())).collect::<Vec<_>>(), [(1, "a"), (1, "b"), (0, "x")]);
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!((r.text().as_str(), r.ed.head), ("> a\n\nb\n\nx", 5), "Backspace at the start of the quote clears its bar");
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!((r.text().as_str(), r.ed.head), ("> ab\n\nx", 3), "and the next one joins the paragraphs");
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
        ("```\n- |a\n```", Dir::Left, "```\n-| a\n```"),
        ("$$\nx|\n$$\n\n# h", Dir::Right, "$$\nx\n$$\n\n# |h"),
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
fn no_key_leaves_a_collapsed_caret_inside_a_hidden_prefix_or_fence() {
    let src = "# Head\n\npara\n- a\n  - b\n1. c\n- [ ] d\n> q1\n> q2\n\n> [!note] T\n> body\n> \n\n```js\n- x\n# y\n```\n```\n```\n\n```\n\n```\n$$\n- z\n$$\n\n$$x$$\n\n$$\n\n$$\nin $y$ line\n\n```mermaid\ng TD\n  A\n```\n```mermaid\n\n```\n~~~mermaid\n~~~\n\ntail\n\n```\nlast\n```";
    let rests = |r: &Rig| {
        let rows = syntax::scan(&r.text(), Some(r.ed.head));
        let row = &rows[syntax::row_of(&rows, r.ed.head)];
        r.ed.head >= row.content() && (!row.hidden() || syntax::body_at(&rows, r.ed.head).is_some())
    };
    let offsets: Vec<_> = (0..=src.len()).filter(|o| src.is_char_boundary(*o)).collect();
    let (mut hidden, mut fences) = (0, 0);
    let (plain, mut r) = (syntax::scan(src, None), Rig::new(src, 0));
    for &o in &offsets {
        let row = &plain[syntax::row_of(&plain, o)];
        (hidden, fences) = (hidden + usize::from(row.pre.len > 0), fences + usize::from(row.hidden()));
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
    assert!(hidden > 20 && fences > 20, "the document has prefixes and fences to test");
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
