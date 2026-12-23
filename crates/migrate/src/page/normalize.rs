mod inline;
#[cfg(test)]
mod tests;

use super::{
    read::ORIGIN,
    tree::{Attrs, Child, From, Node, Run},
};
use inline::{ATOM, Kind, js_space};
use std::{collections::HashMap, ops::Range, sync::Arc};
use yrs::Any;

/// The schema nests a page four deep; anything past this is left as it is.
const MAX_DEPTH: usize = 32;

const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const CODE: u8 = 4;
/// Text the upgrade writes anew, which loses its marks.
const PLAIN: u8 = 8;

/// One character of a text block, or one inline node.
#[derive(Clone, Copy)]
struct Unit {
    ch: char,
    /// Index of the child it came from.
    child: u32,
    /// UTF-16 units before it in that child's text.
    at: u32,
    style: u8,
}

/// Brings the blocks of a page in content format 1 or 2 to format 3, as the Tauri app's
/// `page-frame-migration` does.
pub(crate) fn normalize(blocks: Vec<Node>, format: u8) -> Vec<Node> {
    if format >= 3 {
        return blocks;
    }
    let mut out = Vec::with_capacity(blocks.len());
    for block in blocks {
        convert(block, format < 2, 0, &mut out);
    }
    out
}

fn convert(node: Node, v1: bool, depth: usize, out: &mut Vec<Node>) {
    match node.name.as_str() {
        "codeBlock" => out.push(code_block(node)),
        "mathBlock" => out.push(math_block(node)),
        "paragraph" | "heading" | "bulletListItem" | "orderedListItem" | "checkListItem"
        | "blockquote" | "figure" => text_block(node, v1, depth == 0, out),
        _ if depth >= MAX_DEPTH => out.push(node),
        _ => {
            let mut children = Vec::with_capacity(node.children.len());
            for child in node.children {
                match child {
                    Child::Node(child) => {
                        let mut converted = Vec::new();
                        convert(child, v1, depth + 1, &mut converted);
                        children.extend(converted.into_iter().map(Child::Node));
                    }
                    text => children.push(text),
                }
            }
            out.push(Node { children, ..node });
        }
    }
}

fn units(children: &[Child]) -> Vec<Unit> {
    let mut out = Vec::new();
    for (child, c) in children.iter().enumerate() {
        let unit = |ch, at| Unit {
            ch,
            child: child as u32,
            at,
            style: 0,
        };
        match c {
            Child::Text(run) => {
                let mut at = 0;
                for ch in run.text.chars() {
                    out.push(unit(ch, at));
                    at += ch.len_utf16() as u32;
                }
            }
            Child::Node(n) if n.name == "hardBreak" => out.push(unit('\n', 0)),
            Child::Node(_) => out.push(unit(ATOM, 0)),
        }
    }
    out
}

fn marks(run: &Run, style: u8) -> Attrs {
    let plain = || Any::Map(Arc::new(HashMap::new()));
    if style & PLAIN != 0 {
        return Attrs::new();
    }
    if style & CODE != 0 {
        return Attrs::from([("code".into(), plain())]);
    }
    let mut marks = run.marks.clone();
    marks.retain(|name, _| name != "noteLink");
    // Inline code excludes every other mark.
    if !marks.contains_key("code") {
        for (bit, name) in [(BOLD, "bold"), (ITALIC, "italic")] {
            if style & bit != 0 {
                marks.entry(name.into()).or_insert_with(plain);
            }
        }
    }
    marks
}

/// Appends `units` to `out`: a run for each stretch that was stored in one piece, and the nodes.
fn emit(source: &[Child], units: impl IntoIterator<Item = Unit>, out: &mut Vec<Child>) {
    // The child and style of the run being built, and the offset that would continue it.
    let mut open: Option<(u32, u8, u32)> = None;
    for u in units {
        let run = match &source[u.child as usize] {
            Child::Text(run) => run,
            Child::Node(node) => {
                out.push(Child::Node(node.clone()));
                open = None;
                continue;
            }
        };
        let after = u.at + u.ch.len_utf16() as u32;
        match (&mut open, out.last_mut()) {
            (Some((child, style, next)), Some(Child::Text(last)))
                if (*child, *style, *next) == (u.child, u.style, u.at) =>
            {
                last.text.push(u.ch);
                *next = after;
            }
            _ => {
                out.push(Child::Text(Run {
                    text: u.ch.into(),
                    marks: marks(run, u.style),
                    from: run.from.map(|f| From {
                        text: f.text,
                        at: f.at.saturating_add(u.at),
                    }),
                }));
                open = Some((u.child, u.style, after));
            }
        }
    }
}

fn styled(mut unit: Unit, style: u8) -> Unit {
    unit.style |= style;
    unit
}

fn string(units: &[Unit]) -> String {
    units.iter().map(|u| u.ch).collect()
}

fn lines(units: &[Unit]) -> impl Iterator<Item = &[Unit]> {
    units.split(|u| u.ch == '\n')
}

fn is(line: &[Unit], text: &str) -> bool {
    line.iter().map(|u| u.ch).eq(text.chars())
}

/// A block whose text is all there is to it.
fn literal(mut node: Node, strip: impl FnOnce(&mut Vec<Unit>, &mut Attrs)) -> Node {
    let mut units = units(&node.children);
    units.retain(|u| matches!(node.children[u.child as usize], Child::Text(_)));
    strip(&mut units, &mut node.attrs);
    let mut children = Vec::new();
    emit(
        &node.children,
        units.into_iter().map(|u| styled(u, PLAIN)),
        &mut children,
    );
    node.children = children;
    node
}

// Tauri strips fences twice (in place, then while converting). Once is what the user typed around
// their code; a second pass could only take lines of the code itself.
fn code_block(mut node: Node) -> Node {
    node.attrs.retain(|k, v| {
        matches!(k.as_str(), "language" | "blockId" | ORIGIN) && *v != Any::Null
    });
    literal(node, |units, attrs| {
        let Some(first) = lines(units).next() else {
            return;
        };
        let (fence, language) = first.split_at(first.len().min(3));
        if !is(fence, "```") || language.iter().any(|u| u.ch == '`' || js_space(u.ch)) {
            return;
        }
        if !language.is_empty() {
            attrs.insert("language".into(), Any::String(string(language).into()));
        }
        let opening = first.len() + 1;
        if lines(units).count() > 1 && lines(units).last().is_some_and(|l| is(l, "```")) {
            units.truncate(units.len() - 4);
        }
        units.drain(..opening.min(units.len()));
    })
}

fn math_block(mut node: Node) -> Node {
    node.attrs.retain(|k, _| k == ORIGIN);
    literal(node, |units, _| {
        if !lines(units).next().is_some_and(|l| is(l, "$$")) {
            return;
        }
        let mut start = 0;
        let closing = lines(units).enumerate().find_map(|(i, line)| {
            let found = (i > 0 && is(line, "$$")).then_some(start);
            start += line.len() + 1;
            found
        });
        if let Some(at) = closing {
            units.drain(at - 1..at + 2);
        }
        units.drain(..3.min(units.len()));
    })
}

fn figure_node(alt: String, src: String, caption: Vec<Child>) -> Node {
    let mut attrs = Attrs::from([("src".into(), Any::String(src.into()))]);
    if !alt.is_empty() {
        attrs.insert("alt".into(), Any::String(alt.into()));
    }
    Node {
        name: "figure".into(),
        attrs,
        children: caption,
    }
}

/// Format 1 kept a sole image as a paragraph of its own.
fn sole_image(node: &Node) -> Option<Node> {
    if !node.children.iter().all(|c| matches!(c, Child::Text(_))) {
        return None;
    }
    let units = units(&node.children);
    let text: Vec<char> = units.iter().map(|u| u.ch).collect();
    let figure = inline::figure(&text)?;
    let mut caption = Vec::new();
    emit(
        &node.children,
        figure.caption.iter().map(|&i| styled(units[i], PLAIN)),
        &mut caption,
    );
    Some(figure_node(
        string(&units[figure.alt]),
        string(&units[figure.src]),
        caption,
    ))
}

/// The characters the delimiter rules read: code spans are literal, so nothing pairs into them.
fn masked(source: &[Child], units: &[Unit]) -> Vec<char> {
    let code: Vec<bool> = source
        .iter()
        .map(|c| matches!(c, Child::Text(run) if run.marks.contains_key("code")))
        .collect();
    units
        .iter()
        .map(|u| {
            if u.style & CODE != 0 || code[u.child as usize] {
                ATOM
            } else {
                u.ch
            }
        })
        .collect()
}

/// Format 1 kept bold, italic and inline code as literal markdown.
// Tauri deletes by stale positions here and destroys text around `***x***`; every delimiter is
// removed where it is instead.
fn v1_marks(source: &[Child], units: &mut Vec<Unit>) {
    if !units.iter().any(|u| matches!(u.ch, '*' | '`')) {
        return;
    }
    let text = masked(source, units);
    let mut removed = vec![false; units.len()];
    for span in inline::parse(&text) {
        let style = match span.kind {
            Kind::Bold => BOLD,
            Kind::Italic => ITALIC,
            Kind::Code => CODE,
            Kind::Math | Kind::NoteLink => continue,
        };
        for u in &mut units[span.content] {
            u.style |= style;
        }
        removed[span.open].fill(true);
        removed[span.close].fill(true);
    }
    let mut removed = removed.into_iter();
    units.retain(|_| removed.next() != Some(true));
}

enum Edit {
    Skip,
    Node(Node),
}

/// The formula or note link that `span` spells.
fn inline_node(source: &[Child], units: &[Unit], span: &inline::Span) -> Option<Node> {
    let content = &units[span.content.clone()];
    // A note link has no text of its own; this only says where its source was.
    let mut children = Vec::new();
    emit(
        source,
        content.iter().map(|&u| styled(u, PLAIN)),
        &mut children,
    );
    let mut attrs = Attrs::new();
    let name = match span.kind {
        Kind::Math => "mathInline",
        Kind::NoteLink => {
            children.retain(|c| matches!(c, Child::Text(_)));
            attrs.insert("title".into(), Any::String(string(content).into()));
            if let Child::Text(run) = &source[content.first()?.child as usize]
                && let Some(Any::Map(link)) = run.marks.get("noteLink")
            {
                for key in ["noteId", "pageFrameId"] {
                    if let Some(id) = link.get(key).filter(|&v| *v != Any::Null) {
                        attrs.insert(key.into(), id.clone());
                    }
                }
            }
            "noteLink"
        }
        _ => return None,
    };
    Some(Node {
        name: name.into(),
        attrs,
        children,
    })
}

/// Whether anything is left to show once images have moved out of a block.
fn has_content(children: &[Child]) -> bool {
    children.iter().any(|c| match c {
        Child::Text(run) => !run.text.chars().all(js_space),
        // Tauri counts text and link labels, and so would drop a block holding just a mention.
        Child::Node(node) => node.name != "hardBreak",
    })
}

/// `$…$`, `[[…]]`, `![…](…)` and callout markers were source text in format 2.
fn text_block(node: Node, v1: bool, top: bool, out: &mut Vec<Node>) {
    let paragraph = node.name == "paragraph";
    let node = match (v1 && top && paragraph)
        .then(|| sole_image(&node))
        .flatten()
    {
        Some(figure) => figure,
        None => node,
    };
    let Node {
        name,
        mut attrs,
        children: source,
    } = node;
    let mut units = units(&source);
    // A figure just made from a paragraph has a plain caption with nothing left to mark.
    if v1 && !(paragraph && name == "figure") {
        v1_marks(&source, &mut units);
    }
    let masked = masked(&source, &units);

    // In order and apart from each other.
    let mut edits: Vec<(Range<usize>, Edit)> = Vec::new();
    let mut title = 0..0;
    if name == "blockquote" {
        attrs.remove("calloutType");
        if let Some(callout) = inline::callout(&masked) {
            attrs.insert("calloutType".into(), Any::String(callout.kind.into()));
            // A bare marker line goes along with its line break.
            let skip_to = if callout.title.is_empty() {
                masked[callout.title.end..]
                    .iter()
                    .position(|&c| c == '\n')
                    .map_or(masked.len(), |p| callout.title.end + p + 1)
            } else {
                callout.title.start
            };
            edits.push((0..skip_to, Edit::Skip));
            title = callout.title;
        }
    }

    for span in inline::parse(&masked) {
        if let Some(node) = inline_node(&source, &units, &span) {
            edits.push((span.open.start..span.close.end, Edit::Node(node)));
        }
    }

    let mut figures = Vec::new();
    if top && name != "figure" {
        let mut skips = Vec::new();
        for embed in inline::embeds(&masked) {
            let before = edits.partition_point(|(r, _)| r.start < embed.end);
            if before > 0 && edits[before - 1].0.end > embed.start {
                continue;
            }
            let Some(figure) = inline::figure(&masked[embed.clone()]) else {
                continue;
            };
            // Read back from the units: Tauri takes these from the mask and so blanks inline code.
            let of = &units[embed.clone()];
            let mut caption = Vec::new();
            emit(
                &source,
                figure.caption.iter().map(|&i| styled(of[i], PLAIN)),
                &mut caption,
            );
            figures.push(figure_node(
                string(&of[figure.alt]),
                string(&of[figure.src]),
                caption,
            ));
            skips.push((embed, Edit::Skip));
        }
        edits.append(&mut skips);
        edits.sort_by_key(|(r, _)| r.start);
    }

    let mut children = Vec::new();
    let mut edits = edits.into_iter().peekable();
    let mut kept = Vec::new();
    let mut i = 0;
    while i < units.len() {
        if let Some((range, edit)) = edits.next_if(|(r, _)| r.start <= i) {
            if range.start == i {
                if let Edit::Node(node) = edit {
                    emit(&source, kept.drain(..), &mut children);
                    children.push(Child::Node(node));
                }
                i = range.end.max(i + 1);
            }
            continue;
        }
        let u = units[i];
        // `\$` only kept a dollar from opening math; a literal `$` needs no escape any more.
        let escape =
            u.ch == '\\' && masked[i] != ATOM && units.get(i + 1).is_some_and(|n| n.ch == '$');
        if !escape {
            let bold = title.contains(&i);
            kept.push(styled(u, if bold { BOLD } else { 0 }));
        }
        i += 1;
    }
    emit(&source, kept, &mut children);

    if figures.is_empty() || has_content(&children) {
        out.push(Node {
            name,
            attrs,
            children,
        });
    }
    out.append(&mut figures);
}
