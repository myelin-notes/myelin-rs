use std::ops::Range;

use super::layout::{Laid, Line, x_at};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Caret {
    pub line: usize,
    /// Frame coordinates of the caret's top.
    pub x: f32,
    pub y: f32,
    pub h: f32,
    pub band: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Hit {
    pub off: usize,
    /// The caret sits at the end of its visual line rather than the start of the next one.
    pub end: bool,
}

impl Laid {
    /// The visual line holding source byte `off`; a wrap boundary belongs to the next line unless `end`.
    pub fn line_for(&self, off: usize, end: bool) -> Option<usize> {
        let i = self.lines.partition_point(|l| l.src.end < off).min(self.lines.len().checked_sub(1)?);
        let next_starts_here = self.lines.get(i + 1).is_some_and(|n| n.src.start == off && self.lines[i].src.end == off);
        Some(if next_starts_here && !end { i + 1 } else { i })
    }

    pub fn caret(&self, off: usize, end: bool) -> Option<Caret> {
        let line = self.line_for(off, end)?;
        let l = &self.lines[line];
        let r = self.paras[l.para].rendered_at(off).clamp(l.rend.start, l.rend.end);
        Some(Caret { line, x: l.pos[0] + x_at(&l.stops, r), y: l.pos[1], h: l.h, band: l.band })
    }

    /// The source offset nearest a frame-space point.
    pub fn hit(&self, p: [f32; 2]) -> Hit {
        let Some(last) = self.lines.len().checked_sub(1) else { return Hit { off: 0, end: false } };
        let i = self.lines.partition_point(|l| l.pos[1] <= p[1]);
        let dist = |l: &Line| (l.pos[1] - p[1]).max(p[1] - l.pos[1] - l.h).max(0.0);
        let line = match i {
            0 => 0,
            n if n > last => last,
            n if dist(&self.lines[n - 1]) <= dist(&self.lines[n]) => n - 1,
            n => n,
        };
        self.hit_in(line, p[0])
    }

    pub fn hit_in(&self, line: usize, x: f32) -> Hit {
        let l = &self.lines[line];
        let local = x - l.pos[0];
        let best = l.stops.iter().min_by(|a, b| (a.1 - local).abs().total_cmp(&(b.1 - local).abs())).map_or(l.rend.start, |s| s.0);
        let off = self.paras[l.para].source_at(best);
        Hit { off, end: best == l.rend.end && self.lines.get(line + 1).is_some_and(|n| n.src.start == off) }
    }

    /// Per-line rectangles (band, [x, y, w, h]) covering source range `r`; lines the range continues past get a little extra width.
    pub fn rects(&self, r: Range<usize>) -> Vec<(u32, [f32; 4])> {
        const NEWLINE: f32 = 4.0;
        let mut out = Vec::new();
        let first = self.lines.partition_point(|l| l.src.end < r.start);
        for l in self.lines[first..].iter().take_while(|l| l.src.start <= r.end) {
            let p = &self.paras[l.para];
            let (a, b) = (r.start.max(l.src.start), r.end.min(l.src.end));
            if a > b || (a == b && r.end <= l.src.end) {
                continue;
            }
            let (xa, xb) = (x_at(&l.stops, p.rendered_at(a).clamp(l.rend.start, l.rend.end)), x_at(&l.stops, p.rendered_at(b).clamp(l.rend.start, l.rend.end)));
            let more = if r.end > l.src.end { NEWLINE } else { 0.0 };
            out.push((l.band, [l.pos[0] + xa, l.pos[1], xb - xa + more, l.h]));
        }
        out
    }
}
