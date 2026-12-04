use std::ops::Range;

use myelin_core::table::EMBED;
use unicode_segmentation::UnicodeSegmentation;

use super::{
    markdown::callout_marker,
    syntax::{Block, Fence, Kind, Part, Row, block_of, body_at, fence_like, is_rule, lang, prefix, quote_run, row_at, row_of, scan},
};

const UNIT: &str = "  ";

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

    /// Where `pos` of the old text sits in the new one; a position at an insertion lands after it.
    pub fn map(&self, pos: usize) -> usize {
        let mut delta = 0isize;
        for (r, with) in &self.edits {
            if pos < r.start || (pos == r.start && !r.is_empty()) {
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

/// The smallest range of `old` that, replaced by the returned slice of `new`, turns `old` into `new`.
pub fn diff<'a>(old: &str, new: &'a str) -> (Range<usize>, &'a str) {
    let mut start = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let max = old.len().min(new.len()) - start;
    let mut tail = old.bytes().rev().zip(new.bytes().rev()).take(max).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(old.len() - tail) || !new.is_char_boundary(new.len() - tail) {
        tail -= 1;
    }
    (start..old.len() - tail, &new[start..new.len() - tail])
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

/// ```` ```lang ```` alone on a line, the way TS spells a code block fence.
fn fence_lang(line: &str) -> Option<&str> {
    line.strip_prefix("```").filter(|l| !l.contains(char::is_whitespace) && !l.contains('`'))
}

/// The empty block that its opening fence `open` on `row` (up to `upto`) becomes, with the caret in its body.
fn open_block(row: &Row, open: &str, close: &str, upto: usize) -> Change {
    let caret = row.at.start + open.len() + 1;
    Change::replace(row.at.start..upto, format!("{open}\n\n{close}"), (caret, caret))
}

/// Leaves a code block for the paragraph below it, which is made when the block is last or something else follows; `drop` removes the two blank lines that asked for it.
fn exit_code(src: &str, rows: &[Row], code: &Block, drop: bool) -> Change {
    let after = rows[code.rows.end - 1].at.end;
    let k = src[after..].bytes().take_while(|b| *b == b'\n').count();
    let next = rows[code.rows.end..].iter().find(|r| !src[r.at.clone()].trim().is_empty());
    let paragraph = next.is_some_and(|r| r.pre.kind == Kind::Plain && !r.fenced() && !is_rule(&src[r.at.clone()]) && !src[r.at.clone()].contains(EMBED));
    // Four newlines already hold an empty paragraph, and so do two at the end of the page.
    let need: usize = if next.is_none() { 2 } else { 4 };
    let (add, caret) = match next {
        Some(r) if paragraph && k < 4 => (0, r.at.start),
        _ => (need.saturating_sub(k), after + 2),
    };
    let cut = code.body.end - 2 * usize::from(drop)..code.body.end;
    let at = caret - cut.len();
    let edits = [(cut, String::new()), (after..after, "\n".repeat(add))].into_iter().filter(|e| !e.0.is_empty() || !e.1.is_empty()).collect();
    Change { edits, sel: (at, at) }
}

/// Enter in a code body: a new line with the same indentation, or out of the block after two blank lines. Shift+Enter always leaves.
fn code_enter(src: &str, rows: &[Row], code: &Block, at: usize, soft: bool) -> Option<Change> {
    if soft || (at == code.body.end && src[code.body.clone()].ends_with("\n\n")) {
        return Some(exit_code(src, rows, code, !soft));
    }
    let row = &rows[row_of(rows, at)];
    let line = if row.fence.part() == Some(Part::Body) { &src[row.at.clone()] } else { "" };
    put(at..at, format!("\n{}", &line[..line.len() - line.trim_start_matches(' ').len()]))
}

/// Leaves a one-line block that ends at `end` for the paragraph after it, which is made when there is none.
pub fn exit_line(src: &str, end: usize) -> Change {
    let add = 2usize.saturating_sub(src[end..].bytes().take_while(|b| *b == b'\n').count());
    let edits = if add == 0 { Vec::new() } else { vec![(end..end, "\n".repeat(add))] };
    Change { edits, sel: (end + 2, end + 2) }
}

/// Leaves the code block holding the caret without dropping anything (Cmd/Ctrl-Enter).
pub fn exit_block(src: &str, at: usize) -> Option<Change> {
    let rows = scan(src, Some(at));
    let code = body_at(&rows, at)?;
    Some(exit_code(src, &rows, &code, false))
}

fn split(src: &str, at: usize, soft: bool) -> Option<Change> {
    let rows = scan(src, Some(at));
    let i = row_of(&rows, at);
    let row = &rows[i];
    if let Some(code) = block_of(&rows, i) {
        return code_enter(src, &rows, &code, at.clamp(code.body.start, code.body.end), soft);
    }
    let at = at.max(row.content());
    if row.fenced() {
        let indent: String = src[row.at.clone()].chars().take_while(|c| *c == ' ').collect();
        return put(at..at, format!("\n{indent}"));
    }
    if row.pre.kind == Kind::Plain && at == row.at.end {
        let line = &src[row.at.clone()];
        if let Some(lang) = fence_lang(line) {
            return Some(open_block(row, &line[..3 + lang.len()], "```", at));
        } else if line == "$$" {
            return Some(open_block(row, "$$", "$$", at));
        }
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

/// Indents or outdents the list items the selection touches, or the lines of a code body.
pub fn tab(src: &str, sel: Range<usize>, outdent: bool) -> Option<Change> {
    let rows = scan(src, Some(sel.start));
    let (first, last) = (row_of(&rows, sel.start), row_of(&rows, sel.end));
    let code = body_at(&rows, sel.start);
    let lines: Vec<&Row> = match &code {
        // The body lines the selection touches; one that it only reaches the start of is not.
        Some(c) => (first.max(c.rows.start + 1)..=last.min(c.rows.end - 2)).map(|i| &rows[i]).filter(|r| sel.is_empty() || sel.end > r.at.start).collect(),
        None => rows[first..=last].iter().filter(|r| matches!(r.pre.kind, Kind::Bullet | Kind::Ordered | Kind::Task)).collect(),
    };
    let mut edits = Vec::new();
    for r in lines {
        let n = src[r.at.clone()].bytes().take_while(|c| *c == b' ').count().min(UNIT.len());
        if !outdent && (code.is_some() || r.pre.level < 4) {
            edits.push((r.at.start..r.at.start, UNIT.to_owned()));
        } else if outdent && n > 0 && (code.is_some() || r.pre.level > 0) {
            edits.push((r.at.start..r.at.start + n, String::new()));
        }
    }
    if edits.is_empty() {
        let at = sel.start + UNIT.len();
        return (code.is_none() && rows[first].fenced()).then(|| Change::replace(sel.clone(), UNIT, (at, at)));
    }
    Some(Change { edits, sel: (0, 0) }.keep(sel))
}

/// Backspace at the start of a block's text clears the block's formatting, or joins a later quote line to the one above it.
pub fn backspace(src: &str, caret: usize) -> Option<Change> {
    let rows = scan(src, Some(caret));
    let i = row_of(&rows, caret);
    let (row, above) = (&rows[i], i.checked_sub(1).map(|j| &rows[j]));
    if row.pre.kind == Kind::Plain || caret != row.content() {
        return None;
    }
    let from = match above {
        Some(a) if row.pre.kind == Kind::Quote && a.pre.kind == Kind::Quote => a.at.end,
        _ => row.at.start,
    };
    Some(Change::replace(from..caret, "", (from, from)))
}

/// The TS prefix rules for what is typed at the start of a paragraph or a bullet item (`at` is right after the typed space): `[] `, `[ ] ` and `[x] ` make a check item, and ```` ```lang ```` alone on a line makes a code block.
pub fn autoformat(src: &str, at: usize) -> Option<Change> {
    let row = row_at(src, at);
    let bullet = row.pre.kind == Kind::Bullet;
    if row.fenced() || !(bullet || row.pre.kind == Kind::Plain) {
        return None;
    }
    if !bullet && row.at.end == at && let Some(line) = src[row.at.start..at].strip_suffix(' ') {
        if fence_lang(line).is_some() {
            return Some(open_block(&row, line, "```", at));
        } else if line == "$$" {
            return Some(open_block(&row, "$$", "$$", at));
        }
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

/// Where a caret at `at` may rest: not in the hidden prefix of a block or a code block's fence lines, so it goes on to the block's text (`forward`) or back to the end of the block before.
/// `hold` is the caret that decides which lines are fences.
pub fn settle(src: &str, hold: Option<usize>, at: usize, forward: bool) -> usize {
    // A caret past what looks like a prefix on a line that is no fence needs no page scan: the scanner can only own less of the line.
    let line = line_range(src, at);
    let text = &src[line.clone()];
    if prefix(text).len <= at - line.start && !fence_like(text) {
        return at;
    }
    let rows = scan(src, hold);
    let i = row_of(&rows, at);
    let row = &rows[i];
    if let Some(block) = block_of(&rows, i).filter(|_| row.hidden()) {
        let (first, last) = (&rows[block.rows.start], &rows[block.rows.end - 1]);
        // The empty body of a block with no line between its fences sits at the closing one.
        return if block.body.start <= at && at <= block.body.end {
            at
        } else if at < block.body.start && forward {
            block.body.start
        } else if at < block.body.start && first.at.start > 0 {
            settle(src, hold, prev_grapheme(src, first.at.start), false)
        } else if at > block.body.end && forward && last.at.end < src.len() {
            settle(src, hold, next_grapheme(src, last.at.end), true)
        } else if at > block.body.end {
            block.body.end
        } else {
            block.body.start
        };
    }
    if at >= row.content() {
        at
    } else if forward || row.at.start == 0 {
        row.content()
    } else {
        settle(src, hold, prev_grapheme(src, row.at.start), false)
    }
}

/// The body of the code block that holds the caret at `at`, in the source.
pub fn block_body(src: &str, at: usize) -> Option<Range<usize>> {
    body_at(&scan(src, Some(at)), at).map(|c| c.body)
}

/// Whether `at` is on a fence line of a code block, where no caret may be and nothing may be deleted into.
pub fn on_fence(src: &str, hold: usize, at: usize) -> bool {
    let rows = scan(src, Some(hold));
    rows[row_of(&rows, at)].hidden() && body_at(&rows, at).is_none()
}

/// Whether the caret is in a code body that has no line of its own (`"```\n```"`), where typing needs one made.
pub fn bare_body(src: &str, at: usize) -> bool {
    fence_like(&src[line_range(src, at)]) && body_at(&scan(src, Some(at)), at).is_some_and(|c| c.rows.len() == 2)
}

/// The opening row of the code block holding `at`.
fn fenced(rows: &[Row], at: usize) -> Option<usize> {
    let i = row_of(rows, at);
    block_of(rows, i).filter(|_| matches!(rows[i].fence, Fence::Code(_))).map(|b| b.rows.start)
}

/// The language in the opening fence of the code block holding `at`, as the page looks with the caret at `hold`.
pub fn code_lang(src: &str, hold: usize, at: usize) -> Option<&str> {
    let rows = scan(src, Some(hold));
    Some(lang(&src[rows[fenced(&rows, at)?].at.clone()]))
}

/// Sets the language of the code block holding `at` (as the page looks with the caret at `hold`), keeping its fence and the selection `sel`; `None` for no code block, or one that already has it. An empty `value` is a bare fence.
pub fn set_language(src: &str, hold: usize, at: usize, value: &str, sel: Range<usize>) -> Option<Change> {
    let rows = scan(src, Some(hold));
    let open = &rows[fenced(&rows, at)?];
    let line = &src[open.at.clone()];
    let fence = line.trim_start_matches(' ');
    let info = fence.trim_start_matches(fence.as_bytes()[0] as char).len();
    (lang(line) != value).then(|| Change { edits: vec![(open.at.end - info..open.at.end, value.to_owned())], sel: (0, 0) }.keep(sel))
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

/// Backspace in an empty code body replaces the whole block with an empty paragraph.
pub fn empty_block(src: &str, at: usize) -> Option<Change> {
    let rows = scan(src, Some(at));
    let code = body_at(&rows, at).filter(|c| c.body.is_empty())?;
    let (from, to) = (rows[code.rows.start].at.start, rows[code.rows.end - 1].at.end);
    Some(Change::replace(from..to, "", (from, from)))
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
    // A blank line inside a code or math block is no paragraph gap.
    let rows = scan(src, Some(at));
    if rows[row_of(&rows, if back { at.checked_sub(1)? } else { at + 1 })].fenced() {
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
