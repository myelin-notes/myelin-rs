use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use super::{
    markdown::callout_marker,
    syntax::{Kind, prefix, quote_run, row_at, row_of, scan},
};

/// Replaces in the coordinates of the text before the change (sorted, disjoint), then selects `sel` in the text after it.
#[derive(Debug, PartialEq)]
pub struct Change {
    pub edits: Vec<(Range<usize>, String)>,
    pub sel: (usize, usize),
}

impl Change {
    pub fn replace(range: Range<usize>, with: impl Into<String>, sel: (usize, usize)) -> Self {
        Self { edits: vec![(range, with.into())], sel }
    }

    /// Where `pos` of the old text sits in the new one.
    pub fn map(&self, pos: usize) -> usize {
        let mut delta = 0isize;
        for (r, with) in &self.edits {
            if pos <= r.start {
                break;
            }
            if pos < r.end {
                return (r.start as isize + delta) as usize + with.len();
            }
            delta += with.len() as isize - r.len() as isize;
        }
        (pos as isize + delta) as usize
    }

    /// The same edits with the selection following the old one.
    fn keep(mut self, sel: Range<usize>) -> Self {
        self.sel = (self.map(sel.start), self.map(sel.end));
        self
    }
}

pub fn line_range(src: &str, at: usize) -> Range<usize> {
    let start = src[..at].rfind('\n').map_or(0, |i| i + 1);
    start..src[at..].find('\n').map_or(src.len(), |i| at + i)
}

/// Enter, or Shift+Enter when `soft`, as ProseMirror's `splitBlock` and the TS keymap do it; `None` when there is nothing to do.
pub fn enter(src: &str, sel: Range<usize>, soft: bool) -> Option<Change> {
    if sel.is_empty() {
        return split(src, sel.start, soft);
    }
    // The selection goes first, then the split happens where it was; the split's one edit folds into the deletion.
    let rest = format!("{}{}", &src[..sel.start], &src[sel.end..]);
    let c = split(&rest, sel.start, soft)?;
    let (r, with) = c.edits.into_iter().next()?;
    let (cut, n) = ((sel.clone(), String::new()), sel.len());
    let edits = if r.end <= sel.start {
        vec![(r, with), cut]
    } else if r.start >= sel.start {
        vec![cut, (r.start + n..r.end + n, with)]
    } else {
        vec![(r.start..r.end + n, with)]
    };
    Some(Change { edits, sel: c.sel })
}

/// The paragraph break that puts an empty paragraph above the block starting at `at`.
fn blank_above(src: &str, at: usize) -> &'static str {
    // A single newline is no paragraph gap, so one more is needed for the empty paragraph to show.
    if at > 1 && src[..at].ends_with('\n') && !src[..at].ends_with("\n\n") { "\n\n\n" } else { "\n\n" }
}

/// Replaces `range` with `s` and puts the caret after it.
fn put(range: Range<usize>, s: String) -> Option<Change> {
    let at = range.start + s.len();
    Some(Change::replace(range, s, (at, at)))
}

fn split(src: &str, at: usize, soft: bool) -> Option<Change> {
    let rows = scan(src);
    let i = row_of(&rows, at);
    let row = &rows[i];
    let at = at.max(row.content());
    if row.fenced {
        let indent: String = src[row.at.clone()].chars().take_while(|c| *c == ' ').collect();
        return put(at..at, format!("\n{indent}"));
    }
    let lead = &src[row.at.start..row.content()];
    let run = if row.pre.kind == Kind::Quote { quote_run(&rows, i) } else { i..i + 1 };
    let (first, last) = (&rows[run.start], &rows[run.end - 1]);
    let marker = callout_marker(&src[first.content()..first.at.end]).filter(|_| row.pre.kind == Kind::Quote);
    match row.pre.kind {
        // A callout's newlines are real line breaks; a blank last line leaves it.
        Kind::Quote if marker.is_some() => {
            if i + 1 == run.end && i > run.start && src[row.content()..row.at.end].trim().is_empty() {
                return put(rows[i - 1].at.end..row.at.end, "\n\n".into());
            }
            // The marker is the callout's type, not text to break.
            let from = marker.filter(|_| i == run.start).map_or(at, |(_, n)| at.max(first.content() + n));
            put(from..from, format!("\n{lead}"))
        }
        Kind::Plain => put(at..at, if soft { "\\\n" } else { "\n\n" }.into()),
        // ponytail: TS inserts a hard break in headings, items and plain quotes; the flat markdown has no way to write one yet.
        _ if soft => None,
        Kind::Bullet | Kind::Ordered | Kind::Task => {
            if src[row.content()..row.at.end].trim().is_empty() {
                // The next line must not be a lazy continuation of the list it leaves.
                let gap = if row.at.start == 0 || src[..row.at.start].ends_with("\n\n") { "" } else { "\n" };
                return put(row.at.clone(), gap.into());
            }
            put(at..at, format!("\n{}", row.pre.next(&src[row.at.clone()])))
        }
        // A heading or quote splits like a text block: at its end a paragraph follows, at its start one goes above, elsewhere the type stays.
        Kind::Heading | Kind::Quote => {
            if at == last.at.end {
                put(at..at, "\n\n".into())
            } else if at == first.content() {
                put(first.at.start..at, format!("{}{lead}", blank_above(src, first.at.start)))
            } else {
                // The line below a split at a line end gives up its bar, which the new block brings.
                let to = if at == row.at.end && i + 1 < run.end { rows[i + 1].content() } else { at };
                put(at..to, format!("\n\n{lead}"))
            }
        }
    }
}

/// Indents or outdents the list items the selection touches.
pub fn tab(src: &str, sel: Range<usize>, outdent: bool) -> Option<Change> {
    const UNIT: &str = "  ";
    let rows = scan(src);
    let (first, last) = (row_of(&rows, sel.start), row_of(&rows, sel.end));
    let mut edits = Vec::new();
    for r in &rows[first..=last] {
        let list = matches!(r.pre.kind, Kind::Bullet | Kind::Ordered | Kind::Task);
        if list && !outdent && r.pre.level < 4 {
            edits.push((r.at.start..r.at.start, UNIT.to_owned()));
        } else if list && outdent && r.pre.level > 0 {
            let n = src[r.at.clone()].bytes().take_while(|c| *c == b' ').count().min(UNIT.len());
            if n > 0 {
                edits.push((r.at.start..r.at.start + n, String::new()));
            }
        }
    }
    if edits.is_empty() {
        let at = sel.start + UNIT.len();
        return rows[first].fenced.then(|| Change::replace(sel.clone(), UNIT, (at, at)));
    }
    Some(Change { edits, sel: (0, 0) }.keep(sel))
}

/// Backspace at the start of a block's text clears the block's formatting, or joins a later quote line to the one above it.
pub fn backspace(src: &str, caret: usize) -> Option<Change> {
    let rows = scan(src);
    let i = row_of(&rows, caret);
    let (row, above) = (&rows[i], i.checked_sub(1).map(|j| &rows[j]));
    if row.pre.len == 0 || caret != row.content() {
        return None;
    }
    let from = match above {
        Some(a) if row.pre.kind == Kind::Quote && a.pre.kind == Kind::Quote => a.at.end,
        _ => row.at.start,
    };
    Some(Change::replace(from..caret, "", (from, from)))
}

/// The TS prefix rule for `[] `, `[ ] ` and `[x] `: typed at the start of a paragraph or a bullet item (`at` is right after the typed space) they make a check item.
pub fn autoformat(src: &str, at: usize) -> Option<Change> {
    let row = row_at(src, at);
    let bullet = row.pre.kind == Kind::Bullet;
    if row.fenced || !(bullet || row.pre.kind == Kind::Plain) {
        return None;
    }
    let from = if bullet { row.content() } else { at - src[row.at.start..at].trim_start_matches(' ').len() };
    let check = match &src[from..at] {
        "[] " | "[ ] " => "[ ] ",
        "[x] " | "[X] " => "[x] ",
        _ => return None,
    };
    let to = if bullet { check.to_owned() } else { format!("- {check}") };
    Some(Change::replace(from..at, to.clone(), (from + to.len(), from + to.len())))
}

/// Where a caret at `at` may rest: not in the hidden prefix of a block, so it goes on to the block's text (`forward`) or back to the end of the block before.
pub fn settle(src: &str, at: usize, forward: bool) -> usize {
    // A caret past what looks like a prefix needs no page scan: the scanner can only own less of the line.
    let line = line_range(src, at);
    if prefix(&src[line.clone()]).len <= at - line.start {
        return at;
    }
    let row = row_at(src, at);
    if at >= row.content() {
        at
    } else if forward || row.at.start == 0 {
        row.content()
    } else {
        prev_grapheme(src, row.at.start)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    Bold,
    Italic,
    Strike,
    Code,
}

impl Mark {
    fn delim(self) -> &'static str {
        match self {
            Mark::Bold => "**",
            Mark::Italic => "*",
            Mark::Strike => "~~",
            Mark::Code => "`",
        }
    }
}

fn run(src: &str, from: usize, back: bool, c: u8) -> usize {
    let b = src.as_bytes();
    if back { b[..from].iter().rev().take_while(|x| **x == c).count() } else { b[from..].iter().take_while(|x| **x == c).count() }
}

/// Whether the delimiters sit right outside the selection.
pub fn is_on(src: &str, sel: Range<usize>, mark: Mark) -> bool {
    let d = mark.delim();
    let around = run(src, sel.start, true, d.as_bytes()[0]).min(run(src, sel.end, false, d.as_bytes()[0]));
    // Bold and italic share `*`: one star is italic, two bold, three both.
    match mark {
        Mark::Italic => around % 2 == 1,
        Mark::Bold => around >= 2,
        _ => around >= d.len(),
    }
}

/// Wraps the selection in the mark's delimiters, or unwraps it when they are already there.
pub fn toggle(src: &str, sel: Range<usize>, mark: Mark) -> Change {
    let d = mark.delim();
    let n = d.len();
    let star = matches!(mark, Mark::Bold | Mark::Italic);
    let (a, b) = (sel.start, sel.end);
    let inner = &src[a..b];
    if is_on(src, sel, mark) {
        let c = Change { edits: vec![(a - n..a, String::new()), (b..b + n, String::new())], sel: (0, 0) };
        let s = (c.map(a), c.map(b));
        return Change { sel: s, ..c };
    }
    if !star && inner.len() >= 2 * n && inner.starts_with(d) && inner.ends_with(d) {
        let c = Change { edits: vec![(a..a + n, String::new()), (b - n..b, String::new())], sel: (0, 0) };
        return Change { sel: (a, b - 2 * n), ..c };
    }
    Change { edits: vec![(a..a, d.to_owned()), (b..b, d.to_owned())], sel: (a + n, b + n) }
}

/// `[text]()` around the selection with the caret in the parentheses; unwraps a selected `[text](url)`.
pub fn link(src: &str, sel: Range<usize>) -> Change {
    let s = &src[sel.clone()];
    if let Some(close) = s.strip_prefix('[').and_then(|t| t.find("](")).filter(|_| s.ends_with(')')) {
        let text = &s[1..close + 1];
        return Change::replace(sel.clone(), text, (sel.start, sel.start + text.len()));
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        return Change::replace(sel.clone(), format!("[]({s})"), (sel.start + 1, sel.start + 1));
    }
    Change { edits: vec![(sel.start..sel.start, "[".into()), (sel.end..sel.end, "]()".into())], sel: (sel.end + 3, sel.end + 3) }
}

/// Sets the heading level of the line at `at` (0 removes it); the same level again removes it.
pub fn heading(src: &str, at: usize, level: usize) -> Change {
    let row = row_at(src, at);
    let (line, p) = (row.at.clone(), &row.pre);
    let old = if p.kind == Kind::Heading { p.len - 1 } else { 0 };
    let new = if old == level { 0 } else { level };
    let with = if new == 0 { String::new() } else { format!("{} ", "#".repeat(new)) };
    let strip = if p.kind == Kind::Heading { p.len } else { 0 };
    let c = Change::replace(line.start..line.start + strip, with, (0, 0));
    let m = c.map(at.max(line.start + strip));
    Change { sel: (m, m), ..c }
}

/// Lines that are a block of their own, which text can't be joined into or out of.
fn solid(line: &str) -> bool {
    let t = line.trim();
    ["---", "***", "___", "<!--", "```", "~~~", "$$", "![", "|"].iter().any(|p| t.starts_with(p)) || t.ends_with("$$") || t.contains('\u{1}')
}

/// The paragraph break (`\n\n`) right before or after `at`: the caret position across it, and whether the paragraphs on its sides may merge.
pub fn para_gap(src: &str, at: usize, back: bool) -> Option<(usize, bool)> {
    if row_at(src, at).fenced {
        return None;
    }
    if back {
        let to = at.checked_sub(2).filter(|_| src[..at].ends_with("\n\n"))?;
        let empty = to == 0 || src[..to].ends_with('\n');
        let (far, near) = (&src[line_range(src, to)], &src[line_range(src, at)]);
        Some((to, empty || !(solid(far) || solid(near))))
    } else {
        let to = at + 2;
        src[at..].starts_with("\n\n").then_some(())?;
        let empty = to == src.len() || src[to..].starts_with('\n');
        let (near, far) = (&src[line_range(src, at)], &src[line_range(src, to)]);
        Some((to, empty || !(solid(far) || solid(near))))
    }
}

pub fn prev_grapheme(src: &str, at: usize) -> usize {
    if let Some((to, _)) = para_gap(src, at, true) {
        return to;
    }
    src[..at].grapheme_indices(true).next_back().map_or(0, |(i, _)| i)
}

pub fn next_grapheme(src: &str, at: usize) -> usize {
    if let Some((to, _)) = para_gap(src, at, false) {
        return to;
    }
    src[at..].graphemes(true).next().map_or(at, |g| at + g.len())
}

fn is_word(s: &str) -> bool {
    s.chars().any(char::is_alphanumeric)
}

pub fn prev_word(src: &str, at: usize) -> usize {
    let mut segs = src[..at].split_word_bound_indices().rev().skip_while(|(_, s)| !is_word(s));
    segs.next().map_or(0, |(i, _)| i)
}

pub fn next_word(src: &str, at: usize) -> usize {
    let mut segs = src[at..].split_word_bound_indices().skip_while(|(_, s)| !is_word(s));
    segs.next().map_or(src.len(), |(i, s)| at + i + s.len())
}

/// The word (or run of the same character class) at `at`, for double-click.
pub fn word_at(src: &str, at: usize) -> Range<usize> {
    let mut best = at..at;
    for (i, s) in src.split_word_bound_indices() {
        if i <= at && at <= i + s.len() {
            best = i..i + s.len();
            if at < i + s.len() {
                break;
            }
        }
    }
    best
}
