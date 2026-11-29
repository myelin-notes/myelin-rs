use std::ops::Range;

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

/// Where a caret at `caret` in `old` lands once `old` has become `new`.
pub fn map_caret(old: &str, new: &str, caret: usize) -> usize {
    let (r, with) = diff(old, new);
    if caret <= r.start {
        caret
    } else if caret >= r.end {
        caret - r.len() + with.len()
    } else {
        r.start + with.len()
    }
}
