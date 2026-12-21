use std::ops::Range;

use super::{
    nodes::{Sync, bound},
    *,
};
use crate::node::{Kind, MarkEdit, Numbering, OBJECT, Pos, embed, set_kind_fields};
use yrs::{Text, types::Attrs};

/// What an input rule changed: the new kind when the node was converted, and where the caret goes.
#[derive(Clone, Debug, PartialEq)]
pub struct Autoformat {
    pub kind: Option<Kind>,
    pub caret: Pos,
}

enum Plan {
    Block {
        kind: Kind,
        strip: usize,
    },
    Mark {
        open: Range<usize>,
        close: Range<usize>,
        edit: MarkEdit,
    },
    Math {
        open: usize,
        close: usize,
        latex: String,
    },
}

fn valid(content: &str) -> bool {
    !content.is_empty()
        && !content.starts_with(char::is_whitespace)
        && !content.ends_with(char::is_whitespace)
}

fn block_rule(n: &Node, p: usize) -> Option<(Kind, usize)> {
    let pre = &n.text[..p];
    let bare = pre.trim_start_matches(' ');
    let indent = pre.len() - bare.len();
    let level = ((indent / 2) as u8).min(crate::node::MAX_LEVEL);
    let kind = match (&n.kind, bare) {
        (Kind::Para, b)
            if indent == 0 && (1..=6).contains(&b.len()) && b.bytes().all(|c| c == b'#') =>
        {
            Kind::Heading(b.len() as u8)
        }
        (Kind::Para, ">") if indent == 0 => Kind::Quote { callout: None },
        (Kind::Para, "-" | "*" | "+") => Kind::Bullet { level },
        (Kind::Para, b)
            if (2..=10).contains(&b.len())
                && (b.ends_with('.') || b.ends_with(')'))
                && b[..b.len() - 1].bytes().all(|c| c.is_ascii_digit()) =>
        {
            Kind::Ordered {
                level,
                start: b[..b.len() - 1].parse().unwrap_or(1),
            }
        }
        (Kind::Bullet { level }, "[ ]") if indent == 0 => Kind::Task {
            level: *level,
            checked: false,
        },
        (Kind::Bullet { level }, "[x]" | "[X]") if indent == 0 => Kind::Task {
            level: *level,
            checked: true,
        },
        _ => return None,
    };
    Some((kind, p + 1))
}

fn inline_rule(n: &Node, p: usize, typed: char) -> Option<Plan> {
    let t = &n.text[..p];
    let at = |i: usize| t.as_bytes().get(i).copied();
    let single = |c: u8, intraword_ok: bool| {
        let o = (0..t.len()).rev().find(|&o| {
            t.as_bytes()[o] == c
                && o.checked_sub(1).is_none_or(|b| at(b) != Some(c))
                && at(o + 1) != Some(c)
                && (intraword_ok
                    || !t[..o]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_alphanumeric))
        })?;
        valid(&t[o + 1..]).then_some(o)
    };
    let double = |c: u8| {
        t.ends_with(c as char).then_some(())?;
        let body_end = p - 1;
        let o = t[..body_end].rfind(&format!("{0}{0}", c as char))?;
        let content = &t[o + 2..body_end];
        (valid(content) && !content.starts_with(c as char)).then_some(o)
    };
    let mark = |open: usize, olen: usize, clen: usize, edit| {
        Some(Plan::Mark {
            open: open..open + olen,
            close: p + 1 - clen..p + 1,
            edit,
        })
    };
    match typed {
        '*' => match double(b'*') {
            Some(o) => mark(o, 2, 2, MarkEdit::Bold(true)),
            None => single(b'*', true).and_then(|o| mark(o, 1, 1, MarkEdit::Italic(true))),
        },
        '_' => single(b'_', false).and_then(|o| mark(o, 1, 1, MarkEdit::Italic(true))),
        '~' => double(b'~').and_then(|o| mark(o, 2, 2, MarkEdit::Strike(true))),
        '`' => {
            let o = t.rfind('`')?;
            (valid(&t[o + 1..]) && !t[o + 1..].contains(OBJECT)).then_some(())?;
            mark(o, 1, 1, MarkEdit::Code(true))
        }
        '$' => {
            let o = single(b'$', true)?;
            let latex = &t[o + 1..];
            (!latex.contains(OBJECT)).then(|| Plan::Math {
                open: o,
                close: p,
                latex: latex.to_owned(),
            })
        }
        _ => None,
    }
}

impl Document {
    /// The input-rule engine, called after `typed` was inserted at `at`. It runs as its own undo step: one undo restores the text as typed, another removes the typed char.
    pub fn autoformat(&mut self, page: BlockId, at: Pos, typed: char) -> Option<Autoformat> {
        let n = self.nodes(page).get(at.node)?;
        if !bound(n, at.at) || !n.text[at.at..].starts_with(typed) {
            return None;
        }
        let plan = match typed {
            ' ' => block_rule(n, at.at).map(|(kind, strip)| Plan::Block { kind, strip }),
            _ if n.kind.is_rich() => inline_rule(n, at.at, typed),
            _ => None,
        }?;
        let mut plan = plan;
        if let Plan::Block {
            kind: kind @ Kind::Ordered { .. },
            ..
        } = &mut plan
        {
            let mut numbers = Numbering::default();
            for n in &self.nodes(page)[..at.node] {
                numbers.step(&n.kind);
            }
            // Only the first item of a run keeps a typed number.
            if !numbers.starts_run(kind)
                && let Kind::Ordered { start, .. } = kind
            {
                *start = 1;
            }
        }
        self.page_undo_boundary(page);
        let node = at.node;
        let out = self.edit(page, |txn, v| {
            let t = v.text(txn, node)?;
            Some(match plan {
                Plan::Block { kind, strip } => {
                    t.remove_range(txn, 0, strip as u32);
                    set_kind_fields(txn, &v.map(txn, node)?, &kind);
                    (
                        Autoformat {
                            kind: Some(kind),
                            caret: Pos { node, at: 0 },
                        },
                        Sync::one(node, v.nodes[node].id),
                    )
                }
                Plan::Mark { open, close, edit } => {
                    t.remove_range(txn, close.start as u32, close.len() as u32);
                    t.format(
                        txn,
                        open.end as u32,
                        (close.start - open.end) as u32,
                        edit.attrs(),
                    );
                    t.remove_range(txn, open.start as u32, open.len() as u32);
                    (
                        Autoformat {
                            kind: None,
                            caret: Pos {
                                node,
                                at: close.start - open.len(),
                            },
                        },
                        Sync::one(node, v.nodes[node].id),
                    )
                }
                Plan::Math { open, close, latex } => {
                    t.remove_range(txn, open as u32, (close + 1 - open) as u32);
                    t.insert_embed_with_attributes(
                        txn,
                        open as u32,
                        embed(&latex),
                        Attrs::new(),
                    );
                    (
                        Autoformat {
                            kind: None,
                            caret: Pos { node, at: open + 1 },
                        },
                        Sync::one(node, v.nodes[node].id),
                    )
                }
            })
        });
        self.page_undo_boundary(page);
        out
    }
}
