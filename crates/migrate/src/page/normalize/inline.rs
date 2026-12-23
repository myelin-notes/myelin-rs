//! The delimiter rules of `pm/markdown/parse-inline.ts`, `figure/parse.ts` and `callouts.ts`.
use std::ops::Range;

pub(super) const ATOM: char = '\u{fffc}';

/// What `\s` and `trim` mean in JavaScript.
pub(super) fn js_space(c: char) -> bool {
    c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Code,
    NoteLink,
    Math,
    Bold,
    Italic,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Span {
    pub kind: Kind,
    pub open: Range<usize>,
    pub content: Range<usize>,
    pub close: Range<usize>,
}

/// For every index, the first one at or after it that `hit` accepts, else the length.
fn next(len: usize, hit: impl Fn(usize) -> bool) -> Vec<usize> {
    let mut out = vec![len; len + 1];
    for i in (0..len).rev() {
        out[i] = if hit(i) { i } else { out[i + 1] };
    }
    out
}

struct Parser<'a> {
    text: &'a [char],
    blocked: Vec<bool>,
    spans: Vec<Span>,
}

impl Parser<'_> {
    /// A run of exactly `len` of `c`, none of it already taken.
    fn delimiter(&self, i: usize, c: char, len: usize) -> bool {
        let end = i + len;
        end <= self.text.len()
            && self.text[i..end].iter().all(|&t| t == c)
            && (i == 0 || self.text[i - 1] != c)
            && self.text.get(end) != Some(&c)
            && !self.blocked[i..end].contains(&true)
    }

    /// Indexes that answer "is this span free" and "is its content visible" without rescanning.
    fn bounds(&self) -> (Vec<usize>, Vec<usize>) {
        let n = self.text.len();
        (
            next(n, |i| self.blocked[i] || self.text[i] == ATOM),
            next(n, |i| !js_space(self.text[i])),
        )
    }

    fn pairs(&mut self, open: char, close: char, len: usize, kinds: &[Kind]) {
        let n = self.text.len();
        let closers: Vec<usize> = (0..n).filter(|&j| self.delimiter(j, close, len)).collect();
        if closers.is_empty() {
            return;
        }
        let (bad, visible) = self.bounds();
        let (mut i, mut c) = (0, 0);
        while i < n {
            if self.delimiter(i, open, len) {
                while closers.get(c).is_some_and(|&j| j < i + len) {
                    c += 1;
                }
                if let Some(&j) = closers.get(c)
                    && bad[i] >= j + len
                    && visible[i + len] < j
                {
                    let content = i + len..j;
                    if let [italic, bold] = *kinds {
                        // `***x***` is italic around bold, as `marked` reads it.
                        self.spans.push(Span {
                            kind: italic,
                            open: i..i + 1,
                            content: content.clone(),
                            close: j + 2..j + 3,
                        });
                        self.spans.push(Span {
                            kind: bold,
                            open: i + 1..i + 3,
                            content,
                            close: j..j + 2,
                        });
                    } else {
                        self.spans.push(Span {
                            kind: kinds[0],
                            open: i..i + len,
                            content,
                            close: j..j + len,
                        });
                    }
                    self.blocked[i..j + len].fill(true);
                    i = j + len;
                    continue;
                }
            }
            i += 1;
        }
    }

    fn math(&mut self) {
        let text = self.text;
        if !text.contains(&'$') {
            return;
        }
        let (bad, visible) = self.bounds();
        let escaped = |i: usize| i > 0 && text[i - 1] == '\\';
        let mut i = 0;
        while i < text.len() {
            let start = i;
            i += 1;
            if self.blocked[start] || text[start] != '$' || escaped(start) {
                continue;
            }
            let prev = start.checked_sub(1).map(|p| text[p]);
            match text.get(start + 1) {
                Some(&c) if c != '$' && !js_space(c) && prev != Some('$') => {}
                _ => continue,
            }
            let stop = (start + 1..text.len())
                .find(|&j| text[j] == '\n' || (text[j] == '$' && !escaped(j)));
            let Some(j) = stop else { continue };
            if text[j] != '$' || self.blocked[j] || js_space(text[j - 1]) {
                continue;
            }
            if bad[start] > j && visible[start + 1] < j {
                self.spans.push(Span {
                    kind: Kind::Math,
                    open: start..start + 1,
                    content: start + 1..j,
                    close: j..j + 1,
                });
                self.blocked[start..=j].fill(true);
                i = j + 1;
            }
        }
    }
}

/// The spans of `text`, by where they open.
pub(super) fn parse(text: &[char]) -> Vec<Span> {
    let mut p = Parser {
        text,
        blocked: vec![false; text.len()],
        spans: Vec::new(),
    };
    p.pairs('`', '`', 1, &[Kind::Code]);
    p.pairs('[', ']', 2, &[Kind::NoteLink]);
    p.math();
    p.pairs('*', '*', 3, &[Kind::Italic, Kind::Bold]);
    p.pairs('*', '*', 2, &[Kind::Bold]);
    p.pairs('*', '*', 1, &[Kind::Italic]);
    p.spans.sort_by_key(|s| s.open.start);
    p.spans
}

pub(super) struct Figure {
    pub alt: Range<usize>,
    pub src: Range<usize>,
    /// The caption's characters, without the backslashes that escaped its quotes.
    pub caption: Vec<usize>,
}

fn trim(text: &[char], mut r: Range<usize>) -> Range<usize> {
    while r.start < r.end && js_space(text[r.start]) {
        r.start += 1;
    }
    while r.start < r.end && js_space(text[r.end - 1]) {
        r.end -= 1;
    }
    r
}

/// `text` as exactly one `![alt](src "caption")`.
pub(super) fn figure(text: &[char]) -> Option<Figure> {
    let Range { start, end } = trim(text, 0..text.len());
    if !text[start..end].starts_with(&['!', '[']) {
        return None;
    }
    let bracket = (start + 2..end).find(|&i| matches!(text[i], ']' | '\n'))?;
    let src = bracket + 2;
    if text[bracket] != ']' || src >= end || text[bracket + 1] != '(' || text[end - 1] != ')' {
        return None;
    }
    // Where the source can no longer go on.
    let stop = (src..end)
        .find(|&i| matches!(text[i], ')' | '\n'))
        .unwrap_or(end);
    let (src_end, caption) = match captioned(text, src, end) {
        Some((src_end, caption)) if src_end <= stop => (src_end, caption),
        _ if stop == end - 1 && stop > src => (stop, 0..0),
        _ => return None,
    };
    Some(Figure {
        alt: start + 2..bracket,
        src: trim(text, src..src_end),
        caption: caption
            .clone()
            .filter(|&i| !(text[i] == '\\' && i + 1 < caption.end && text[i + 1] == '"'))
            .collect(),
    })
}

/// The `\s+"caption")` ending of an image whose source starts at `src`: where the source ends, and
/// the caption.
fn captioned(text: &[char], src: usize, end: usize) -> Option<(usize, Range<usize>)> {
    let close = end.checked_sub(2).filter(|&q| q > src && text[q] == '"')?;
    let open = (src..close)
        .rev()
        .find(|&i| text[i] == '"' && text[i - 1] != '\\')?;
    let mut i = open + 1;
    while i < close {
        match text[i] {
            '"' | '\n' => return None,
            '\\' if i + 1 == close
                || matches!(text[i + 1], '\n' | '\r' | '\u{2028}' | '\u{2029}') =>
            {
                return None;
            }
            '\\' => i += 2,
            _ => i += 1,
        }
    }
    let mut space = open;
    while space > src && js_space(text[space - 1]) {
        space -= 1;
    }
    let src_end = space.max(src + 1);
    (src_end < open).then_some((src_end, open + 1..close))
}

/// Every `![…](…)` in `text`, left to right.
pub(super) fn embeds(text: &[char]) -> Vec<Range<usize>> {
    let n = text.len();
    let bracket = next(n, |i| matches!(text[i], ']' | '\n'));
    let paren = next(n, |i| matches!(text[i], ')' | '\n'));
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < n {
        if text[i] == '!' && text[i + 1] == '[' {
            let a = bracket[i + 2];
            if a + 2 < n && text[a] == ']' && text[a + 1] == '(' {
                let p = paren[a + 2];
                if p < n && text[p] == ')' && p > a + 2 {
                    out.push(i..p + 1);
                    i = p + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

pub(super) struct Callout {
    pub kind: String,
    pub title: Range<usize>,
}

/// A `[!type]` marker opening `text`.
pub(super) fn callout(text: &[char]) -> Option<Callout> {
    if !text.starts_with(&['[', '!']) || !text.get(2)?.is_ascii_alphabetic() {
        return None;
    }
    let mut i = 3;
    while text
        .get(i)
        .is_some_and(|&c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        i += 1;
    }
    if text.get(i) != Some(&']') {
        return None;
    }
    let kind = text[2..i].iter().map(|c| c.to_ascii_lowercase()).collect();
    i += 1;
    if matches!(text.get(i), Some('+' | '-')) {
        i += 1;
    }
    while matches!(text.get(i), Some(' ' | '\t')) {
        i += 1;
    }
    let mut end = text[i..]
        .iter()
        .position(|&c| c == '\n')
        .map_or(text.len(), |p| i + p);
    while end > i && matches!(text[end - 1], ' ' | '\t') {
        end -= 1;
    }
    Some(Callout {
        kind,
        title: i..end,
    })
}
