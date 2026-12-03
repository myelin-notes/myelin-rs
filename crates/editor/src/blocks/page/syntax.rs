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

/// One source line, as the parser and the edit commands both see it.
pub struct Row {
    /// Without the newline.
    pub at: Range<usize>,
    /// Plain unless the scanner owns the line: then its prefix is hidden.
    pub pre: Prefix,
    /// A line of a code or `$$` block, fence lines included.
    pub fenced: bool,
}

impl Row {
    /// Where the line's text starts, after its hidden prefix; the caret rests here or later.
    pub fn content(&self) -> usize {
        self.at.start + self.pre.len
    }
}

// ponytail: every caller rescans the whole page (about 0.2 ms per 100 KB); keep the rows per text version in `PageEdit` if it shows in a profile.
/// The one place that says which lines are block syntax and which are code or math, for the parser and the edit commands alike.
pub fn scan(src: &str) -> Vec<Row> {
    let mut at = 0;
    let rows: Vec<Range<usize>> = src
        .split('\n')
        .map(|l| {
            let r = at..at + l.len() - usize::from(l.ends_with('\r'));
            at += l.len() + 1;
            r
        })
        .collect();
    let (mut out, mut i) = (Vec::with_capacity(rows.len()), 0);
    while i < rows.len() {
        let line = &src[rows[i].clone()];
        let held = if let Some((c, n)) = fence_open(line) {
            Some(rows[i + 1..].iter().position(|r| fence_close(&src[r.clone()], c, n)).map_or(rows.len(), |k| i + k + 2))
        // ponytail: pulldown still splits a `$$` block at a line that starts a block (`- x`); build the math para from the fenced lines to fix it.
        } else if line.trim() == "$$" {
            rows[i + 1..].iter().position(|r| src[r.clone()].trim() == "$$").map(|k| i + k + 2)
        } else {
            None
        };
        if let Some(end) = held {
            out.extend(rows[i..end].iter().map(|r| Row { at: r.clone(), pre: Prefix::default(), fenced: true }));
            i = end;
            continue;
        }
        let pre = prefix(line);
        let owned = pre.kind != Kind::Plain && !is_rule(line) && !line.contains(EMBED);
        out.push(Row { at: rows[i].clone(), pre: if owned { pre } else { Prefix::default() }, fenced: false });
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

pub fn row_at(src: &str, at: usize) -> Row {
    let mut rows = scan(src);
    let i = row_of(&rows, at);
    rows.swap_remove(i)
}

/// A run of at least three of one of `-*_`, spaces between allowed.
pub fn is_rule(line: &str) -> bool {
    let t = line.trim();
    let c = t.bytes().next();
    matches!(c, Some(b'-' | b'*' | b'_')) && t.bytes().all(|b| Some(b) == c || matches!(b, b' ' | b'\t')) && t.bytes().filter(|b| Some(*b) == c).count() >= 3
}

/// The character and length of the fence a line opens.
fn fence_open(line: &str) -> Option<(u8, usize)> {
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
