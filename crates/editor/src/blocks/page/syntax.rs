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

/// Which line of a fenced block a row is; `Whole` is a block on one line (`$$x$$`), whose delimiters are hidden within it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Open,
    Body,
    Close,
    Whole,
}

/// The block a row is a line of, besides block prefixes: code, diagram and `$$` lines are never block syntax. The delimiters of either kind are hidden and the caret rests in the body only.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Fence {
    #[default]
    None,
    /// Edited in the page.
    Code(Part),
    /// Drawn as a picture (display math or a diagram) and edited in a popover.
    Popover(Part),
}

impl Fence {
    pub fn part(self) -> Option<Part> {
        match self {
            Fence::None => None,
            Fence::Code(p) | Fence::Popover(p) => Some(p),
        }
    }

    pub fn opens(self) -> bool {
        matches!(self.part(), Some(Part::Open | Part::Whole))
    }

    pub fn closes(self) -> bool {
        matches!(self.part(), Some(Part::Close | Part::Whole))
    }
}

/// One source line, as the parser and the edit commands both see it.
pub struct Row {
    /// Without the newline.
    pub at: Range<usize>,
    /// Plain unless the scanner owns the line: then its prefix is hidden.
    pub pre: Prefix,
    /// The code, diagram or `$$` block the line is a line of.
    pub fence: Fence,
    /// Hidden bytes at the end of a `$$x$$` line.
    pub tail: usize,
}

impl Row {
    /// Where the line's text starts, after its hidden prefix; the caret rests here or later.
    pub fn content(&self) -> usize {
        self.at.start + self.pre.len
    }

    /// A line of a code, diagram or `$$` block, fences included.
    pub fn fenced(&self) -> bool {
        self.fence != Fence::None
    }

    /// A line with a hidden fence, which the caret rests in only between the fences: a fence of a code block, or any line of a popover block.
    pub fn hidden(&self) -> bool {
        matches!(self.fence, Fence::Code(Part::Open | Part::Close) | Fence::Popover(_))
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
    let held = |r: &Range<usize>| hold.is_some_and(|h| r.start < h && h <= r.end) && (fence_open(&src[r.clone()]).is_some() || src[r.clone()].trim() == "$$");
    let row = |r: &Range<usize>, pre: Prefix, fence: Fence, tail: usize| Row { at: r.clone(), pre, fence, tail };
    let (mut out, mut i) = (Vec::with_capacity(rows.len()), 0);
    while i < rows.len() {
        let line = &src[rows[i].clone()];
        // A fence that is never closed is plain text.
        let close = fence_open(line).filter(|_| !held(&rows[i])).and_then(|(c, n)| rows[i + 1..].iter().position(|r| !held(r) && fence_close(&src[r.clone()], c, n)));
        if let Some(k) = close {
            let (end, diagram) = (i + 1 + k, lang(line) == "mermaid");
            for (j, r) in rows[i..=end].iter().enumerate() {
                let part = if j == 0 { Part::Open } else if i + j == end { Part::Close } else { Part::Body };
                out.push(row(r, Prefix::default(), if diagram { Fence::Popover(part) } else { Fence::Code(part) }, 0));
            }
            i = end + 1;
            continue;
        }
        let close = (line.trim() == "$$" && !held(&rows[i])).then(|| rows[i + 1..].iter().position(|r| !held(r) && src[r.clone()].trim() == "$$")).flatten();
        if let Some(k) = close {
            let end = i + 1 + k;
            for (j, r) in rows[i..=end].iter().enumerate() {
                out.push(row(r, Prefix::default(), Fence::Popover(if j == 0 { Part::Open } else if i + j == end { Part::Close } else { Part::Body }), 0));
            }
            i = end + 1;
            continue;
        }
        if let Some((lead, tail)) = single_math(line) {
            out.push(row(&rows[i], Prefix { len: lead, ..Prefix::default() }, Fence::Popover(Part::Whole), tail));
            i += 1;
            continue;
        }
        let pre = prefix(line);
        let owned = pre.kind != Kind::Plain && !is_rule(line) && !line.contains(EMBED);
        out.push(row(&rows[i], if owned { pre } else { Prefix::default() }, Fence::None, 0));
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

/// A block with hidden fences (code, a diagram or display math): its rows, and the body between the fences in the source.
pub struct Block {
    pub rows: Range<usize>,
    pub body: Range<usize>,
}

/// The block holding row `i`, if it is one with hidden fences.
pub fn block_of(rows: &[Row], i: usize) -> Option<Block> {
    let (open, close) = match rows[i].fence {
        Fence::Code(_) => (Fence::Code(Part::Open), Fence::Code(Part::Close)),
        Fence::Popover(Part::Whole) => return Some(Block { rows: i..i + 1, body: rows[i].content()..rows[i].at.end - rows[i].tail }),
        Fence::Popover(_) => (Fence::Popover(Part::Open), Fence::Popover(Part::Close)),
        Fence::None => return None,
    };
    let open = rows[..=i].iter().rposition(|r| r.fence == open)?;
    let close = i + rows[i..].iter().position(|r| r.fence == close)?;
    // A block with no line between its fences keeps its empty body at the closing fence.
    let start = rows[open + 1].at.start;
    let end = if close > open + 1 { rows[close - 1].at.end } else { start };
    Some(Block { rows: open..close + 1, body: start..end })
}

/// The block whose body holds the caret at `at`.
pub fn body_at(rows: &[Row], at: usize) -> Option<Block> {
    block_of(rows, row_of(rows, at)).filter(|c| c.body.start <= at && at <= c.body.end)
}

/// The hidden lead and tail of a line that is display math on its own (`$$x$$`).
fn single_math(line: &str) -> Option<(usize, usize)> {
    let t = line.trim();
    let body = t.strip_prefix("$$")?.strip_suffix("$$")?;
    (!body.trim().is_empty()).then(|| (line.len() - line.trim_start().len() + 2, line.len() - line.trim_end().len() + 2))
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

/// Whether the line may be a fence of a block, so that the caret on it needs the page scanned.
pub fn fence_like(line: &str) -> bool {
    fence_open(line).is_some() || line.trim_start().starts_with("$$")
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
