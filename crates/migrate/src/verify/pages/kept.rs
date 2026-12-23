//! An old page against its stored text, without the upgrade: every character but the syntax the
//! upgrade consumes must still be there, in order, with the marks it was stored with.
use super::{
    BOLD, CODE, ITALIC, Marks, Page, Unit, What,
    old::{images, named, scan},
    units_of,
};
use crate::verify::{
    Check,
    contract_reader::{self as raw, Block, Node},
    geometry::colour_check,
    source::{self, number, string},
};
use std::{collections::BTreeMap, sync::Arc};
use yrs::Any;

/// Delimiters the upgrade may consume; whitespace moves with them.
// ponytail: a literal one that goes missing passes; pair them as the upgrade does if that matters.
fn compared(c: char) -> bool {
    !(c.is_whitespace() || matches!(c, '*' | '`' | '$' | '[' | ']' | '\\'))
}

/// Without the `/` that Tauri puts before a library path; `pages.rs` checks that it is gone.
fn unrooted(src: &str) -> &str {
    let src = src.trim_start();
    src.strip_prefix('/')
        .filter(|rest| !rest.starts_with('/'))
        .unwrap_or(src)
}

struct Letter {
    c: char,
    /// Absent for the text of an object, and for captions written anew.
    marks: Option<Arc<Marks>>,
    /// Marks that the syntax around it must have given.
    must: u8,
}

#[derive(PartialEq)]
struct Shape {
    kind: String,
    level: Option<u32>,
    checked: bool,
}

#[derive(Default)]
struct Stream {
    text: Vec<Letter>,
    figures: Vec<Letter>,
    blocks: Vec<Shape>,
    /// The id of each code block, where it has one.
    code: Vec<Option<String>>,
}

fn put(out: &mut Vec<Letter>, text: &str, marks: Option<&Arc<Marks>>, must: u8) {
    out.extend(text.chars().filter(|&c| compared(c)).map(|c| Letter {
        c,
        marks: marks.cloned(),
        must,
    }));
}

/// Marks of the plainest Markdown spans of format 1: delimiters that stand apart from words and
/// hold nothing that could pair.
fn markdown(text: &[char]) -> Vec<u8> {
    let mut must = vec![0; text.len()];
    let open = |i: usize| i == 0 || text[i - 1].is_whitespace();
    let close = |i: usize| {
        text.get(i)
            .is_none_or(|c| c.is_whitespace() || ",.;:!?".contains(*c))
    };
    let mut i = 0;
    while i < text.len() {
        let (mark, width) = match &text[i..] {
            ['`', ..] => (CODE, 1),
            ['*', '*', ..] => (BOLD, 2),
            ['*', ..] => (ITALIC, 1),
            _ => {
                i += 1;
                continue;
            }
        };
        let from = i + width;
        let end = (from..text.len()).find(|&j| matches!(text[j], '*' | '`' | '\n'));
        let Some(end) = end else {
            break;
        };
        let inner = &text[from..end];
        let edges = |c: Option<&char>| c.is_some_and(|c| !c.is_whitespace());
        if open(i)
            && edges(inner.first())
            && edges(inner.last())
            && text[end..].starts_with(&text[i..from])
            && close(end + width)
        {
            must[from..end].fill(mark);
            i = end + width;
        } else {
            i = end.max(from);
        }
    }
    must
}

/// The units a callout marker takes, and those of the title after it.
fn callout(text: &[char]) -> Option<(usize, usize)> {
    let close = text.starts_with(&['[', '!']).then(|| {
        let end = text.iter().position(|&c| c == ']')?;
        let word = &text[2..end];
        (!word.is_empty() && word.iter().all(|c| c.is_alphanumeric() || *c == '-'))
            .then_some(end)
    })??;
    let mut start = close + 1;
    if matches!(text.get(start), Some('+' | '-')) {
        start += 1;
    }
    let line = text[start..].iter().position(|&c| c == '\n');
    Some((start, line.map_or(text.len(), |l| start + l)))
}

impl Stream {
    /// One stored textblock. `images_move` is false inside tables, where they stay as text.
    fn source(
        &mut self,
        kind: &super::Kind,
        units: &[Unit],
        v1: bool,
        top: bool,
        images_move: bool,
    ) {
        let seen = scan(units);
        let mut skip = vec![false; units.len()];
        let mut must = vec![0; units.len()];
        let mut mermaid = kind.kind == "mermaid";
        match kind.kind {
            "code" | "mermaid" if seen.starts_with(&['`', '`', '`']) => {
                let end = seen.iter().position(|&c| c == '\n').unwrap_or(seen.len());
                let language: String = seen[3..end].iter().collect();
                if !language.contains(|c: char| c.is_whitespace() || c == '`') {
                    skip[..end].fill(true);
                    mermaid |= language.eq_ignore_ascii_case("mermaid");
                }
            }
            "code" | "mermaid" | "math" => {}
            _ => {
                if v1 {
                    must = markdown(&seen);
                }
                if kind.kind == "quote"
                    && let Some((marker, title)) = callout(&seen)
                {
                    skip[..marker].fill(true);
                    must[marker..title].iter_mut().for_each(|m| *m |= BOLD);
                }
            }
        }
        if top && images_move && !matches!(kind.kind, "code" | "mermaid" | "math") {
            for [start, middle, end] in images(&seen) {
                if skip[start] {
                    continue;
                }
                let quote = (middle + 2..end).find(|&i| seen[i] == '"');
                let link = quote.unwrap_or(end);
                let data = seen[middle + 2..].starts_with(&['d', 'a', 't', 'a', ':']);
                let shown = |from: usize, to: usize| -> String {
                    units[from..to].iter().map(|u| named(&u.0)).collect()
                };
                put(
                    &mut self.figures,
                    unrooted(&shown(start + 2, middle)),
                    None,
                    0,
                );
                if !data {
                    put(
                        &mut self.figures,
                        unrooted(&shown(middle + 2, link)),
                        None,
                        0,
                    );
                }
                let title: String = shown(link, end).chars().filter(|&c| c != '"').collect();
                put(&mut self.figures, &title, None, 0);
                // The `!` goes with the image, the delimiters are not compared anyway.
                skip[start..=end].fill(true);
            }
        }
        let before = self.text.len();
        for (i, (what, marks)) in units.iter().enumerate() {
            if !skip[i] {
                let marks = matches!(what, What::Char(_)).then_some(marks);
                put(&mut self.text, &named(what), marks, must[i]);
            }
        }
        let code = matches!(kind.kind, "code" | "mermaid");
        if self.text.len() > before {
            self.blocks.push(Shape {
                kind: if code { "code" } else { kind.kind }.into(),
                level: kind.level,
                checked: kind.checked,
            });
        }
        if code && !mermaid && self.text.len() > before {
            self.code.push(kind.id.clone());
        }
    }

    fn page(page: &Page, v1: bool, images_move: bool) -> Self {
        let mut out = Self::default();
        for node in &page.nodes {
            match (&node.table, node.kind.kind) {
                (Some(table), _) => {
                    for (kind, units) in table.cells.iter().flat_map(|c| &c.blocks) {
                        out.source(kind, units, v1, false, images_move);
                    }
                }
                (None, "figure") => {
                    put(&mut out.figures, unrooted(&node.alt), None, 0);
                    if !node.src.starts_with("data:") {
                        put(&mut out.figures, unrooted(&node.src), None, 0);
                    }
                    for (what, _) in &node.caption {
                        put(&mut out.figures, &named(what), None, 0);
                    }
                }
                _ => out.source(&node.kind, &node.units, v1, true, images_move),
            }
        }
        out
    }

    fn block(&mut self, shape: Shape, id: Option<String>, units: &[Unit]) {
        let before = self.text.len();
        for (what, marks) in units {
            let marks = matches!(what, What::Char(_)).then_some(marks);
            put(&mut self.text, &named(what), marks, 0);
        }
        if self.text.len() == before {
            return;
        }
        // A diagram has no code block id.
        if let Some(id) = id {
            self.code.push(Some(id));
        }
        self.blocks.push(shape);
    }

    fn result(block: &Block, palette: &BTreeMap<u8, [u8; 4]>) -> Self {
        let mut out = Self::default();
        let shape = |kind: &str, level: u32, checked| Shape {
            kind: if kind == "mermaid" { "code" } else { kind }.into(),
            level: matches!(kind, "h" | "bullet" | "ordered" | "task").then_some(level),
            checked,
        };
        for node @ Node { kind, .. } in &block.nodes {
            let field = |k: &str| node.fields.get(k);
            if kind == "figure" {
                for key in ["alt", "src"] {
                    let value = field(key).and_then(string).unwrap_or("");
                    if !value.starts_with("data:") {
                        put(&mut out.figures, unrooted(value), None, 0);
                    }
                }
                for (what, _) in units_of(&node.caption, palette) {
                    put(&mut out.figures, &named(&what), None, 0);
                }
                continue;
            }
            let Some(table) = &node.table else {
                let checked = field("checked") == Some(&Any::Bool(true));
                let id = (kind == "code").then(|| raw::id_text(node.id));
                out.block(
                    shape(kind, node.level.into(), checked),
                    id,
                    &units_of(&node.runs, palette),
                );
                continue;
            };
            for cell in table.cells.iter().flatten() {
                // A later block of a cell starts at an embed that names its kind.
                let mut kind = cell.kind.as_ref();
                let mut from = 0;
                for i in 0..=cell.runs.len() {
                    let next = match cell.runs.get(i) {
                        Some((Err(v), _)) => source::get(v, "block"),
                        Some(_) => None,
                        None => Some(&Any::Null),
                    };
                    let Some(next) = next else {
                        continue;
                    };
                    let part = |k| kind.and_then(|kind| source::get(kind, k));
                    let name = part("kind").and_then(string).unwrap_or("p");
                    let level = part("level").and_then(number);
                    let level = level.map_or(u32::from(name == "h"), |l| l as u32);
                    let checked = part("checked") == Some(&Any::Bool(true));
                    let id = part("id").and_then(string).unwrap_or("").to_owned();
                    let id = (name == "code").then_some(id);
                    let units = units_of(&cell.runs[from..i].to_vec(), palette);
                    out.block(shape(name, level, checked), id, &units);
                    kind = Some(next);
                    from = i + 1;
                }
            }
        }
        out
    }
}

fn letters<'a>(a: &'a [Letter], b: &'a [Letter]) -> bool {
    a.iter().map(|l| l.c).eq(b.iter().map(|l| l.c))
}

fn subsequence(needle: &[Letter], hay: &[Letter]) -> bool {
    let mut hay = hay.iter();
    needle.iter().all(|n| hay.any(|h| h.c == n.c))
}

pub(super) fn compare(
    check: &mut Check,
    who: u128,
    page: &Page,
    v1: bool,
    block: &Block,
    palette: &BTreeMap<u8, [u8; 4]>,
) {
    let got = Stream::result(block, palette);
    // The upgrade leaves a malformed image as text.
    let want = Some(Stream::page(page, v1, true))
        .filter(|w| letters(&w.text, &got.text) && letters(&w.figures, &got.figures))
        .unwrap_or_else(|| {
            let plain = Stream::page(page, v1, false);
            let same = letters(&plain.text, &got.text) && letters(&plain.figures, &got.figures);
            if same {
                plain
            } else {
                Stream::page(page, v1, true)
            }
        });
    let kept = subsequence(&want.text, &got.text) && subsequence(&want.figures, &got.figures);
    check.eq(Some(who), "page text lost", kept);
    let added = subsequence(&got.text, &want.text) && subsequence(&got.figures, &want.figures);
    check.eq(Some(who), "page text added", added);
    check.eq(Some(who), "page block kinds", want.blocks == got.blocks);
    let ids = want.code.len() == got.code.len()
        && (want.code.iter().zip(&got.code)).all(|(w, g)| w.is_none() || w == g);
    check.eq(Some(who), "code block id", ids);
    if !letters(&want.text, &got.text) {
        return;
    }
    let (mut marks, mut colours) = (true, true);
    for (w, g) in want.text.iter().zip(&got.text) {
        let (Some(stored), Some(found)) = (&w.marks, &g.marks) else {
            continue;
        };
        // Markdown's inline code keeps no other mark.
        if found.flags & CODE != 0 && stored.flags & CODE == 0 {
            marks &= v1;
            continue;
        }
        let allowed = stored.flags | w.must | if v1 { BOLD | ITALIC } else { 0 };
        let needed = stored.flags | w.must;
        marks &= found.flags & needed == needed
            && found.flags & !allowed == 0
            && found.family == stored.family
            && found.size == stored.size
            && found.link == stored.link;
        colours &= found.colour.same(stored.colour);
    }
    check.eq(Some(who), "page marks lost", marks);
    colour_check(check, Some(who), colours, palette);
}
