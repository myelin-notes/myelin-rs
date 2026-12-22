use std::ops::Range;

use myelin_core::{
    block::BlockId,
    doc::Document,
    node::{InlineObject, Kind, MAX_LEVEL, MarkEdit, Marks, Node, NodeData, Pos},
};
use unicode_segmentation::UnicodeSegmentation;

use super::input::node_end;

const UNIT: &str = "  ";

pub fn prev_grapheme(text: &str, at: usize) -> usize {
    text[..at]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(i, _)| i)
}

pub fn next_grapheme(text: &str, at: usize) -> usize {
    text[at..]
        .graphemes(true)
        .next()
        .map_or(at, |g| at + g.len())
}

fn is_word(s: &str) -> bool {
    s.chars().any(char::is_alphanumeric)
}

pub fn prev_word(text: &str, at: usize) -> usize {
    let mut segs = text[..at]
        .split_word_bound_indices()
        .rev()
        .skip_while(|(_, s)| !is_word(s));
    segs.next().map_or(0, |(i, _)| i)
}

pub fn next_word(text: &str, at: usize) -> usize {
    let mut segs = text[at..]
        .split_word_bound_indices()
        .skip_while(|(_, s)| !is_word(s));
    segs.next().map_or(text.len(), |(i, s)| at + i + s.len())
}

/// The word (or run of the same character class) at `at`, for double-click.
pub fn word_at(text: &str, at: usize) -> Range<usize> {
    let mut best = at..at;
    for (i, s) in text.split_word_bound_indices() {
        if i <= at && at <= i + s.len() {
            best = i..i + s.len();
            if at < i + s.len() {
                break;
            }
        }
    }
    best
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    Bold,
    Italic,
    Strike,
    Underline,
    Code,
}

impl Mark {
    pub fn get(self, m: &Marks) -> bool {
        match self {
            Self::Bold => m.bold,
            Self::Italic => m.italic,
            Self::Strike => m.strike,
            Self::Underline => m.underline,
            Self::Code => m.code,
        }
    }

    pub fn put(self, m: &mut Marks, on: bool) {
        match self {
            Self::Bold => m.bold = on,
            Self::Italic => m.italic = on,
            Self::Strike => m.strike = on,
            Self::Underline => m.underline = on,
            Self::Code => m.code = on,
        }
    }

    pub fn edit(self, on: bool) -> MarkEdit {
        match self {
            Self::Bold => MarkEdit::Bold(on),
            Self::Italic => MarkEdit::Italic(on),
            Self::Strike => MarkEdit::Strike(on),
            Self::Underline => MarkEdit::Underline(on),
            Self::Code => MarkEdit::Code(on),
        }
    }
}

/// Whether every character of the rich text in `from..to` satisfies `on` (false for a range with none).
pub fn all_marked(nodes: &[Node], from: Pos, to: Pos, on: impl Fn(&Marks) -> bool) -> bool {
    let mut any = false;
    for (i, n) in nodes
        .iter()
        .enumerate()
        .take(to.node + 1)
        .skip(from.node)
        .filter(|(_, n)| n.kind.is_rich())
    {
        let (s, e) = (
            if i == from.node { from.at } else { 0 },
            if i == to.node { to.at } else { n.text.len() },
        );
        let mut at = 0;
        for (len, m) in &n.marks {
            if at.max(s) < (at + len).min(e) {
                if !on(m) {
                    return false;
                }
                any = true;
            }
            at += len;
        }
    }
    any
}

/// A fence's opening line: three backticks and an optional language.
pub fn fence_lang(line: &str) -> Option<&str> {
    line.strip_prefix("```")
        .filter(|l| !l.contains(char::is_whitespace) && !l.contains('`'))
}

/// The block Enter makes of a paragraph that is a fence's opening line or `$$`.
pub fn fence_kind(line: &str) -> Option<Kind> {
    Some(match line {
        "$$" => Kind::Math,
        t => match fence_lang(t)? {
            "mermaid" => Kind::Mermaid,
            lang => Kind::Code {
                lang: lang.to_owned(),
                id: None,
            },
        },
    })
}

/// Whether the quote at `i` is a line of a callout, which `Quote { callout: None }` nodes that follow it are.
pub fn in_callout(nodes: &[Node], i: usize) -> bool {
    nodes[..i]
        .iter()
        .rev()
        .take_while(|n| matches!(n.kind, Kind::Quote { .. }))
        .any(|n| matches!(n.kind, Kind::Quote { callout: Some(_) }))
}

/// The paragraph after `node`, made when there is none, with the caret at its start.
pub fn exit_after(doc: &mut Document, id: BlockId, node: usize) -> Option<Pos> {
    if doc
        .nodes(id)
        .get(node + 1)
        .is_none_or(|n| n.kind != Kind::Para)
    {
        doc.insert_node(id, node + 1, NodeData::new(Kind::Para))?;
    }
    Some(Pos {
        node: node + 1,
        at: 0,
    })
}

pub enum CodeEnter {
    Edit(String, usize),
    /// The text to keep, without the blank lines that asked to leave.
    Leave(usize),
}

/// Enter in a code body replacing `sel`: a new line with the same indentation, or out of the block after two blank lines.
pub fn code_enter(text: &str, sel: Range<usize>) -> CodeEnter {
    if sel.is_empty() && sel.start == text.len() {
        let mut lines = text.rsplitn(3, '\n');
        if let (Some(last), Some(prev), Some(rest)) = (lines.next(), lines.next(), lines.next())
            && last.trim().is_empty()
            && prev.trim().is_empty()
        {
            return CodeEnter::Leave(rest.len());
        }
    }
    let line = &text[text[..sel.start].rfind('\n').map_or(0, |i| i + 1)..sel.start];
    let indent = &line[..line.len() - line.trim_start_matches(' ').len()];
    let new = format!("{}\n{indent}{}", &text[..sel.start], &text[sel.end..]);
    CodeEnter::Edit(new, sel.start + 1 + indent.len())
}

/// Indents or outdents the lines of a code body that `sel` touches; the text and selection after it, `None` when nothing changes.
pub fn code_tab(
    text: &str,
    sel: Range<usize>,
    outdent: bool,
) -> Option<(String, Range<usize>)> {
    let first = text[..sel.start].rfind('\n').map_or(0, |i| i + 1);
    let end = if sel.is_empty() {
        sel.end
    } else {
        sel.end - usize::from(text[..sel.end].ends_with('\n'))
    };
    let mut starts = vec![first];
    starts.extend(
        text[first..end]
            .match_indices('\n')
            .map(|(i, _)| first + i + 1),
    );
    let (mut out, mut at, mut edits) = (String::new(), 0, Vec::new());
    for s in starts {
        out.push_str(&text[at..s]);
        let n = text[s..]
            .bytes()
            .take_while(|c| *c == b' ')
            .count()
            .min(UNIT.len());
        if !outdent {
            out.push_str(UNIT);
            edits.push((s, UNIT.len() as isize, true));
        } else if n > 0 {
            edits.push((s, n as isize, false));
        }
        at = s + if outdent { n } else { 0 };
    }
    if edits.is_empty() {
        return None;
    }
    out.push_str(&text[at..]);
    let map = |p: usize| {
        let d: isize = edits
            .iter()
            .map(|&(s, n, ins)| {
                if ins {
                    if s <= p { n } else { 0 }
                } else {
                    -(n.min(p.saturating_sub(s) as isize))
                }
            })
            .sum();
        (p as isize + d) as usize
    };
    Some((out, map(sel.start)..map(sel.end)))
}

/// Whether the selection `sel` in a popover's `text` is at its edge, where an arrow key leaves for the page: the start going `back` (Left, or Up from the first line), the end going on (Right, or Down from the last line); `line` is for Up and Down.
pub fn at_edge(text: &str, sel: Range<usize>, back: bool, line: bool) -> bool {
    let (before, after) = (&text[..sel.start], &text[sel.start..]);
    sel.is_empty()
        && match (back, line) {
            (true, false) => before.is_empty(),
            (false, false) => after.is_empty(),
            (true, true) => !before.contains('\n'),
            (false, true) => !after.contains('\n'),
        }
}

fn to_para(doc: &mut Document, id: BlockId, node: usize) -> Option<Pos> {
    doc.set_node_kind(id, node, Kind::Para)?;
    Some(Pos { node, at: 0 })
}

/// Enter at `at` (the selection already gone), or Shift+Enter when `soft`, which only a code body takes since rich text has no line break. `None` when there is nothing to do.
pub fn enter(doc: &mut Document, id: BlockId, at: Pos, soft: bool) -> Option<Pos> {
    let nodes = doc.nodes(id);
    let n = nodes.get(at.node)?;
    let (node, kind, text, callout) = (
        at.node,
        n.kind.clone(),
        n.text.clone(),
        in_callout(nodes, at.node),
    );
    let len = text.len();
    match kind {
        Kind::Code { .. } if soft => exit_after(doc, id, node),
        Kind::Code { .. } => match code_enter(&text, at.at..at.at) {
            CodeEnter::Leave(keep) => {
                doc.set_node_text(id, node, &text[..keep])?;
                exit_after(doc, id, node)
            }
            CodeEnter::Edit(new, caret) => {
                doc.set_node_text(id, node, &new)?;
                Some(Pos { node, at: caret })
            }
        },
        k if !k.is_rich() => exit_after(doc, id, node),
        _ if soft => doc.insert_inline_object(id, at, InlineObject::HardBreak),
        Kind::Para if at.at == len => {
            if text == "---" {
                // The marker is consumed, not kept behind the rule.
                doc.delete(id, Pos { node, at: 0 }, at)?;
                doc.set_node_kind(id, node, Kind::Rule)?;
                return exit_after(doc, id, node);
            }
            let Some(kind) = fence_kind(&text) else {
                return doc.split(id, at);
            };
            doc.set_node_kind(id, node, kind)?;
            doc.set_node_text(id, node, "")?;
            Some(Pos { node, at: 0 })
        }
        Kind::Para => doc.split(id, at),
        Kind::Bullet { .. } | Kind::Ordered { .. } | Kind::Task { .. } if len == 0 => {
            to_para(doc, id, node)
        }
        Kind::Quote { callout: None } if len == 0 => to_para(doc, id, node),
        Kind::Task { level, .. } => doc.split_as(
            id,
            at,
            Kind::Task {
                level,
                checked: false,
            },
        ),
        Kind::Bullet { .. } | Kind::Ordered { .. } => doc.split(id, at),
        Kind::Heading(_) | Kind::Quote { .. } if at.at == 0 && len > 0 => {
            doc.insert_node(id, node, NodeData::new(Kind::Para))?;
            Some(Pos {
                node: node + 1,
                at: 0,
            })
        }
        Kind::Heading(_) if at.at == len => doc.split_as(id, at, Kind::Para),
        Kind::Heading(l) => doc.split_as(id, at, Kind::Heading(l)),
        Kind::Quote { callout: c } if c.is_some() || callout || at.at < len => {
            doc.split_as(id, at, Kind::Quote { callout: None })
        }
        _ => doc.split_as(id, at, Kind::Para),
    }
}

/// Removes the non-text node `node`; the caret goes to the text before it, or after it when there is none. A page left empty gets a paragraph.
pub fn remove_atom(doc: &mut Document, id: BlockId, node: usize, forward: bool) -> Option<Pos> {
    doc.remove_node(id, node)?;
    let nodes = doc.nodes(id);
    if nodes.is_empty() {
        doc.insert_node(id, 0, NodeData::new(Kind::Para))?;
        return Some(Pos { node: 0, at: 0 });
    }
    let before = node
        .checked_sub(1)
        .filter(|_| !forward || node >= nodes.len())
        .map(|i| node_end(nodes, i));
    Some(before.unwrap_or(Pos {
        node: node.min(nodes.len() - 1),
        at: 0,
    }))
}

/// Backspace at the start of a text node: it becomes a plain paragraph, a plain paragraph joins the node before it.
pub fn backspace_start(doc: &mut Document, id: BlockId, node: usize) -> Option<Pos> {
    let nodes = doc.nodes(id);
    let n = nodes.get(node)?;
    if n.kind != Kind::Para {
        return to_para(doc, id, node);
    }
    let prev = nodes.get(node.checked_sub(1)?)?;
    match &prev.kind {
        Kind::Break => {
            doc.remove_node(id, node - 1)?;
            Some(Pos {
                node: node - 1,
                at: 0,
            })
        }
        k if !k.is_text() && n.text.is_empty() => {
            doc.remove_node(id, node)?;
            Some(Pos {
                node: node - 1,
                at: 0,
            })
        }
        k if k.is_rich() => doc.join_prev(id, node),
        _ => Some(node_end(nodes, node - 1)),
    }
}

/// Delete at the end of a text node: a non-text node after it goes, the next text node merges into it.
pub fn delete_end(doc: &mut Document, id: BlockId, node: usize) -> Option<Pos> {
    let nodes = doc.nodes(id);
    let (n, next) = (nodes.get(node)?, nodes.get(node + 1)?);
    let here = Pos {
        node,
        at: n.text.len(),
    };
    match (&n.kind, &next.kind) {
        (Kind::Code { .. }, _) => None,
        (_, k) if !k.is_text() => doc.remove_node(id, node + 1).map(|()| here),
        (k, nk) if k.is_rich() && nk.is_rich() => doc.delete(
            id,
            here,
            Pos {
                node: node + 1,
                at: 0,
            },
        ),
        _ => None,
    }
}

fn level_of(k: &Kind, outdent: bool) -> Option<Kind> {
    let step = |l: u8| {
        if outdent {
            l.checked_sub(1)
        } else {
            Some(l + 1).filter(|l| *l <= MAX_LEVEL)
        }
    };
    Some(match *k {
        Kind::Bullet { level } => Kind::Bullet {
            level: step(level)?,
        },
        Kind::Ordered { level, start } => Kind::Ordered {
            level: step(level)?,
            start,
        },
        Kind::Task { level, checked } => Kind::Task {
            level: step(level)?,
            checked,
        },
        _ => return None,
    })
}

/// Indents or outdents the list items in `from..to`, or the lines of the code body they are in. The selection after it; `None` when nothing changed.
pub fn tab(
    doc: &mut Document,
    id: BlockId,
    from: Pos,
    to: Pos,
    outdent: bool,
) -> Option<(Pos, Pos)> {
    let nodes = doc.nodes(id);
    if from.node == to.node
        && let Kind::Code { .. } = nodes.get(from.node)?.kind
    {
        let (text, sel) = code_tab(&nodes[from.node].text, from.at..to.at, outdent)?;
        doc.set_node_text(id, from.node, &text)?;
        return Some((
            Pos {
                node: from.node,
                at: sel.start,
            },
            Pos {
                node: from.node,
                at: sel.end,
            },
        ));
    }
    let changes: Vec<_> = (from.node..=to.node.min(nodes.len().saturating_sub(1)))
        .filter_map(|i| Some((i, level_of(&nodes[i].kind, outdent)?)))
        .collect();
    if changes.is_empty() {
        return None;
    }
    for (i, k) in changes {
        doc.set_node_kind(id, i, k);
    }
    Some((from, to))
}

/// The node's kind after the user picks `kind` for it: the same kind again goes back to a paragraph.
pub fn block_kind(current: &Kind, kind: Kind) -> Kind {
    if *current == kind { Kind::Para } else { kind }
}
