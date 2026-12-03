use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Plain,
    Quote,
    Bullet,
    Ordered,
    Task,
    Heading,
}

/// The syntax a line starts with: quote bars, indentation, a list marker or heading hashes.
#[derive(Debug)]
pub struct Prefix {
    pub len: usize,
    pub kind: Kind,
    /// What the next line of the same block starts with.
    pub next: String,
}

pub fn line_range(src: &str, at: usize) -> Range<usize> {
    let start = src[..at].rfind('\n').map_or(0, |i| i + 1);
    start..src[at..].find('\n').map_or(src.len(), |i| at + i)
}

fn quote_len(b: &[u8]) -> usize {
    let mut i = 0;
    loop {
        let sp = b[i..].iter().take(3).take_while(|c| **c == b' ').count();
        if b.get(i + sp) != Some(&b'>') {
            return i;
        }
        i += sp + 1 + usize::from(b.get(i + sp + 1) == Some(&b' '));
    }
}

pub fn prefix(line: &str) -> Prefix {
    let b = line.as_bytes();
    let i = quote_len(b);
    let quote = i > 0;
    let lead = &line[..i];
    let ws = b[i..].iter().take_while(|c| matches!(**c, b' ' | b'\t')).count();
    let (rest, base) = (&line[i + ws..], i + ws);
    let indent = &line[i..base];
    let mut it = rest.chars();
    let (c0, c1) = (it.next(), it.next());
    if matches!(c0, Some('-' | '*' | '+')) && c1 == Some(' ') {
        let m = c0.unwrap();
        let task = ["[ ] ", "[x] ", "[X] "].iter().any(|t| rest[2..].starts_with(t));
        let len = base + 2 + if task { 4 } else { 0 };
        let next = format!("{lead}{indent}{m} {}", if task { "[ ] " } else { "" });
        return Prefix { len, kind: if task { Kind::Task } else { Kind::Bullet }, next };
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) && matches!(rest.as_bytes().get(digits), Some(b'.' | b')')) && rest.as_bytes().get(digits + 1) == Some(&b' ') {
        let n: u64 = rest[..digits].parse().unwrap_or(0);
        let next = format!("{lead}{indent}{}{} ", n + 1, &rest[digits..digits + 1]);
        return Prefix { len: base + digits + 2, kind: Kind::Ordered, next };
    }
    if quote {
        return Prefix { len: i, kind: Kind::Quote, next: lead.to_owned() };
    }
    let hashes = rest.bytes().take_while(|c| *c == b'#').count();
    if (1..=6).contains(&hashes) && rest.as_bytes().get(hashes) == Some(&b' ') && ws == 0 {
        return Prefix { len: hashes + 1, kind: Kind::Heading, next: String::new() };
    }
    Prefix { len: 0, kind: Kind::Plain, next: String::new() }
}

/// Whether `at` sits inside a fenced code block.
pub fn in_fence(src: &str, at: usize) -> bool {
    let mut open = None::<&str>;
    for line in src[..line_range(src, at).start].lines() {
        let t = line.trim_start();
        let f = if t.starts_with("```") { "```" } else if t.starts_with("~~~") { "~~~" } else { continue };
        open = match open {
            None => Some(f),
            Some(o) if o == f => None,
            o => o,
        };
    }
    open.is_some()
}

pub fn enter(src: &str, sel: Range<usize>, soft: bool) -> Change {
    let line = line_range(src, sel.start);
    let p = prefix(&src[line.clone()]);
    let content = line.start + p.len;
    let caret = |at: usize| (at, at);
    if soft {
        let s = "\\\n";
        return Change::replace(sel.clone(), s, caret(sel.start + s.len()));
    }
    if in_fence(src, sel.start) {
        let indent: String = src[line.clone()].chars().take_while(|c| *c == ' ').collect();
        let s = format!("\n{indent}");
        return Change::replace(sel.clone(), s.clone(), caret(sel.start + s.len()));
    }
    let item = matches!(p.kind, Kind::Bullet | Kind::Ordered | Kind::Task | Kind::Quote);
    if item && sel.is_empty() && src[content..line.end].trim().is_empty() && sel.start >= content {
        // The next line must not be a lazy continuation of the list it leaves.
        let gap = if line.start == 0 || src[..line.start].ends_with("\n\n") { "" } else { "\n" };
        return Change::replace(line.start..line.end, gap, caret(line.start + gap.len()));
    }
    if item && sel.start >= content {
        // A quote line is a paragraph of its own; a list line continues the list.
        let s = if p.kind == Kind::Quote { format!("\n{}\n{}", p.next.trim_end(), p.next) } else { format!("\n{}", p.next) };
        return Change::replace(sel.clone(), s.clone(), caret(sel.start + s.len()));
    }
    Change::replace(sel.clone(), "\n\n", caret(sel.start + 2))
}

/// Indents or outdents the list items the selection touches.
pub fn tab(src: &str, sel: Range<usize>, outdent: bool) -> Option<Change> {
    const UNIT: &str = "    ";
    let first = line_range(src, sel.start).start;
    let last = line_range(src, sel.end).end;
    let (mut edits, mut at) = (Vec::new(), first);
    for line in src[first..last].split('\n') {
        let p = prefix(line);
        let q = quote_len(line.as_bytes());
        let list = matches!(p.kind, Kind::Bullet | Kind::Ordered | Kind::Task);
        if list && !outdent && (line.len() - line.trim_start().len()) / UNIT.len() < 4 {
            edits.push((at + q..at + q, UNIT.to_owned()));
        } else if list && outdent {
            let n = line[q..].bytes().take_while(|c| *c == b' ').count().min(UNIT.len());
            if n > 0 {
                edits.push((at + q..at + q + n, String::new()));
            }
        }
        at += line.len() + 1;
    }
    if edits.is_empty() {
        let at = sel.start + UNIT.len();
        return in_fence(src, sel.start).then(|| Change::replace(sel.clone(), UNIT, (at, at)));
    }
    Some(Change { edits, sel: (0, 0) }.keep(sel))
}

/// Backspace right after a block marker removes the marker instead of one character.
pub fn backspace(src: &str, caret: usize) -> Option<Change> {
    let line = line_range(src, caret);
    let p = prefix(&src[line.clone()]);
    (p.kind != Kind::Plain && caret == line.start + p.len).then(|| Change::replace(line.start..caret, "", (line.start, line.start)))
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
    let line = line_range(src, at);
    let p = prefix(&src[line.clone()]);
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
    if in_fence(src, at) {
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
