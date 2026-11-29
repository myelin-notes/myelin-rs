use crate::sample::{Library, Note, TAGS};
use std::ops::Range;

pub fn terms(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_ascii_lowercase).collect()
}

/// Merged byte ranges of `text` where any term occurs, ASCII case-insensitively.
pub fn match_ranges(text: &str, terms: &[String]) -> Vec<Range<usize>> {
    let lower = text.to_ascii_lowercase();
    let mut out: Vec<Range<usize>> = Vec::new();
    for t in terms.iter().filter(|t| !t.is_empty()) {
        let mut from = 0;
        while let Some(at) = lower[from..].find(t.as_str()) {
            let start = from + at;
            out.push(start..start + t.len());
            from = start + t.len();
        }
    }
    out.sort_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(out.len());
    for r in out {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

pub fn contains_all(text: &str, terms: &[String]) -> bool {
    let lower = text.to_ascii_lowercase();
    terms.iter().all(|t| lower.contains(t.as_str()))
}

pub struct NoteHit {
    pub note: usize,
    pub name: Vec<Range<usize>>,
    /// A matching tag, shown as the result's snippet when the name itself did not match.
    pub tag: Option<(String, Vec<Range<usize>>)>,
}

/// Notes whose name or tags contain every term, in library order, at most `limit`.
pub fn notes(lib: &Library, query: &str, limit: usize) -> Vec<NoteHit> {
    let terms = terms(query);
    if terms.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (i, n) in lib.notes.iter().enumerate() {
        if let Some(h) = hit(i, n, &terms) {
            out.push(h);
            if out.len() == limit {
                break;
            }
        }
    }
    out
}

fn hit(i: usize, n: &Note, terms: &[String]) -> Option<NoteHit> {
    if contains_all(&n.name, terms) {
        return Some(NoteHit { note: i, name: match_ranges(&n.name, terms), tag: None });
    }
    let joined = n.tags.iter().map(|&t| TAGS[t]).collect::<Vec<_>>().join(" ");
    if joined.is_empty() || !contains_all(&format!("{} {joined}", n.name), terms) {
        return None;
    }
    let text = n.tags.iter().map(|&t| format!("#{}", TAGS[t])).collect::<Vec<_>>().join(" ");
    let ranges = match_ranges(&text, terms);
    Some(NoteHit { note: i, name: match_ranges(&n.name, terms), tag: Some((text, ranges)) })
}
