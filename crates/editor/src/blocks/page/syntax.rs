use std::ops::Range;

use myelin_core::table::EMBED;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Kind {
    #[default]
    Plain,
    Quote,
    Bullet,
    Ordered,
    Task,
    Heading,
}

/// The block syntax a line starts with: a quote bar, an indented list marker or heading hashes. Blocks do not nest, so whatever follows is content.
#[derive(Clone, Copy, Debug, Default)]
pub struct Prefix {
    pub len: usize,
    pub kind: Kind,
    /// The heading level, or the indent level (0..=4) of a list item.
    pub level: u8,
    /// An ordered item's number as typed.
    pub number: u64,
    pub checked: bool,
}

impl Prefix {
    /// What the next item of a list starts with, given the line this prefix is of.
    pub fn next(&self, line: &str) -> String {
        let p = &line[..self.len];
        match self.kind {
            Kind::Bullet => p.to_owned(),
            Kind::Task => format!("{}[ ] ", &p[..self.len - 4]),
            Kind::Ordered => {
                let marker = p.trim_start_matches(' ');
                format!("{}{}{} ", &p[..self.len - marker.len()], self.number + 1, &marker[marker.len() - 2..marker.len() - 1])
            }
            Kind::Quote | Kind::Heading | Kind::Plain => String::new(),
        }
    }
}

pub fn prefix(line: &str) -> Prefix {
    let b = line.as_bytes();
    let sp = b.iter().take_while(|c| **c == b' ').count();
    if sp <= 3 && b.get(sp) == Some(&b'>') {
        let len = sp + 1 + usize::from(b.get(sp + 1) == Some(&b' '));
        return Prefix { len, kind: Kind::Quote, ..Prefix::default() };
    }
    let rest = &line[sp..];
    let (r, level) = (rest.as_bytes(), (sp / 2).min(4) as u8);
    if matches!(r.first(), Some(b'-' | b'*' | b'+')) && r.get(1) == Some(&b' ') {
        let task = matches!(r.get(2..6), Some([b'[', b' ' | b'x' | b'X', b']', b' ']));
        let kind = if task { Kind::Task } else { Kind::Bullet };
        return Prefix { len: sp + 2 + if task { 4 } else { 0 }, kind, level, checked: task && r[3] != b' ', ..Prefix::default() };
    }
    let digits = r.iter().take_while(|c| c.is_ascii_digit()).count();
    if (1..=9).contains(&digits) && matches!(r.get(digits), Some(b'.' | b')')) && r.get(digits + 1) == Some(&b' ') {
        let number: u64 = rest[..digits].parse().unwrap_or(0);
        return Prefix { len: sp + digits + 2, kind: Kind::Ordered, level, number, ..Prefix::default() };
    }
    let hashes = r.iter().take_while(|c| **c == b'#').count();
    if sp == 0 && (1..=6).contains(&hashes) && r.get(hashes) == Some(&b' ') {
        return Prefix { len: hashes + 1, kind: Kind::Heading, level: hashes as u8, ..Prefix::default() };
    }
    Prefix::default()
}

/// Which line of a fenced block a row is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Open,
    Body,
    Close,
}

/// The block a row is a line of, besides block prefixes: code, mermaid and `$$` lines are never block syntax.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Fence {
    #[default]
    None,
    Math,
    /// Its fences show while the caret is inside.
    Mermaid(Part),
    /// Its fences are hidden: the caret rests in the body only.
    Code(Part),
}

impl Fence {
    pub fn opens(self) -> bool {
        matches!(self, Fence::Code(Part::Open) | Fence::Mermaid(Part::Open))
    }

    pub fn closes(self) -> bool {
        matches!(self, Fence::Code(Part::Close) | Fence::Mermaid(Part::Close))
    }
}

/// One source line, as the parser and the edit commands both see it.
pub struct Row {
    /// Without the newline.
    pub at: Range<usize>,
    /// Plain unless the scanner owns the line: then its prefix is hidden.
    pub pre: Prefix,
    /// The code, mermaid or `$$` block the line is a line of.
    pub fence: Fence,
}

impl Row {
    /// Where the line's text starts, after its hidden prefix; the caret rests here or later.
    pub fn content(&self) -> usize {
        self.at.start + self.pre.len
    }

    /// A line of a code, mermaid or `$$` block, fences included.
    pub fn fenced(&self) -> bool {
        self.fence != Fence::None
    }

    /// A fence line of a code block, which is never shown.
    pub fn hidden(&self) -> bool {
        matches!(self.fence, Fence::Code(Part::Open | Part::Close))
    }
}

// ponytail: every caller rescans the whole page (about 0.2 ms per 100 KB); keep the rows per text version in `PageEdit` if it shows in a profile.
/// The one place that says which lines are block syntax and which are code or math, for the parser and the edit commands alike.
/// The line holding the caret (`hold`) is plain text while it looks like a fence, so typing one never pairs it with a fence further down.
/// A caret at the very start of such a line does not count: that is where the empty body of a block with no line between its fences sits.
pub fn scan(src: &str, hold: Option<usize>) -> Vec<Row> {
    let mut at = 0;
    let rows: Vec<Range<usize>> = src
        .split('\n')
        .map(|l| {
            let r = at..at + l.len() - usize::from(l.ends_with('\r'));
            at += l.len() + 1;
            r
        })
        .collect();
    let held = |r: &Range<usize>| hold.is_some_and(|h| r.start < h && h <= r.end) && fence_open(&src[r.clone()]).is_some();
    let (mut out, mut i) = (Vec::with_capacity(rows.len()), 0);
    while i < rows.len() {
        let line = &src[rows[i].clone()];
        // A fence that is never closed is plain text.
        let close = fence_open(line).filter(|_| !held(&rows[i])).and_then(|(c, n)| rows[i + 1..].iter().position(|r| !held(r) && fence_close(&src[r.clone()], c, n)));
        if let Some(k) = close {
            let (end, mermaid) = (i + 1 + k, lang(line) == "mermaid");
            for (j, r) in rows[i..=end].iter().enumerate() {
                let part = if j == 0 { Part::Open } else if i + j == end { Part::Close } else { Part::Body };
                out.push(Row { at: r.clone(), pre: Prefix::default(), fence: if mermaid { Fence::Mermaid(part) } else { Fence::Code(part) } });
            }
            i = end + 1;
            continue;
        }
        // ponytail: pulldown still splits a `$$` block at a line that starts a block (`- x`); build the math para from the fenced lines to fix it.
        if line.trim() == "$$" && let Some(k) = rows[i + 1..].iter().position(|r| src[r.clone()].trim() == "$$") {
            out.extend(rows[i..=i + 1 + k].iter().map(|r| Row { at: r.clone(), pre: Prefix::default(), fence: Fence::Math }));
            i += k + 2;
            continue;
        }
        let pre = prefix(line);
        let owned = pre.kind != Kind::Plain && !is_rule(line) && !line.contains(EMBED);
        out.push(Row { at: rows[i].clone(), pre: if owned { pre } else { Prefix::default() }, fence: Fence::None });
        i += 1;
    }
    out
}

/// The index of the row holding byte `at`; a row's newline belongs to it.
pub fn row_of(rows: &[Row], at: usize) -> usize {
    rows.partition_point(|r| r.at.start <= at).saturating_sub(1)
}

/// The rows of the quote (consecutive quote lines) that holds row `i`.
pub fn quote_run(rows: &[Row], i: usize) -> Range<usize> {
    let quote = |r: &Row| r.pre.kind == Kind::Quote;
    let start = rows[..i].iter().rposition(|r| !quote(r)).map_or(0, |j| j + 1);
    start..i + rows[i..].iter().take_while(|r| quote(r)).count()
}

/// The row holding byte `at`, which is also the caret that decides what is a fence.
pub fn row_at(src: &str, at: usize) -> Row {
    let mut rows = scan(src, Some(at));
    let i = row_of(&rows, at);
    rows.swap_remove(i)
}

/// A code block with hidden fences: its rows, and the body between the fences in the source.
pub struct Code {
    pub rows: Range<usize>,
    pub body: Range<usize>,
}

/// The code block holding row `i`, if it is one with hidden fences.
pub fn code_block(rows: &[Row], i: usize) -> Option<Code> {
    let Fence::Code(_) = rows[i].fence else { return None };
    let open = rows[..=i].iter().rposition(|r| r.fence == Fence::Code(Part::Open))?;
    let close = i + rows[i..].iter().position(|r| r.fence == Fence::Code(Part::Close))?;
    // A block with no line between its fences keeps its empty body at the closing fence.
    let start = rows[open + 1].at.start;
    let end = if close > open + 1 { rows[close - 1].at.end } else { start };
    Some(Code { rows: open..close + 1, body: start..end })
}

/// The code block whose body holds the caret at `at`.
pub fn code_at(rows: &[Row], at: usize) -> Option<Code> {
    code_block(rows, row_of(rows, at)).filter(|c| c.body.start <= at && at <= c.body.end)
}

/// The language of a fence line: the first word of its info string.
pub fn lang(line: &str) -> &str {
    line.trim_start_matches(' ').trim_start_matches(['`', '~']).split_whitespace().next().unwrap_or("")
}

/// A run of at least three of one of `-*_`, spaces between allowed.
pub fn is_rule(line: &str) -> bool {
    let t = line.trim();
    let c = t.bytes().next();
    matches!(c, Some(b'-' | b'*' | b'_')) && t.bytes().all(|b| Some(b) == c || matches!(b, b' ' | b'\t')) && t.bytes().filter(|b| Some(*b) == c).count() >= 3
}

/// The character and length of the fence a line opens (or closes: a closing fence is an opener without an info string).
pub fn fence_open(line: &str) -> Option<(u8, usize)> {
    let t = line.trim_start_matches(' ');
    let c = *t.as_bytes().first().filter(|c| matches!(**c, b'`' | b'~'))?;
    let n = t.bytes().take_while(|b| *b == c).count();
    (line.len() - t.len() <= 3 && n >= 3 && (c == b'~' || !t[n..].contains('`'))).then_some((c, n))
}

fn fence_close(line: &str, c: u8, n: usize) -> bool {
    let t = line.trim_start_matches(' ');
    let run = t.bytes().take_while(|b| *b == c).count();
    line.len() - t.len() <= 3 && run >= n && t[run..].trim().is_empty()
}
