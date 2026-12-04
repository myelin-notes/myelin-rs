use std::ops::Range;

use super::{
    layout::{CellRef, Chip, Laid, Line, Object, TableBox, x_at},
    markdown::{Nested, Role, nested_in},
};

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

    /// `hit_in`, except that a point over an inline formula's picture is in its source, nearer the end the point is closer to.
    pub fn enter_in(&self, line: usize, x: f32) -> Hit {
        let l = &self.lines[line];
        let over = |o: &&Object| o.edit.as_ref().is_some_and(|e| l.src.start <= e.start && e.end <= l.src.end) && o.rect[0] <= x && x < o.rect[0] + o.rect[2] && o.rect[1] < l.pos[1] + l.h && l.pos[1] < o.rect[1] + o.rect[3];
        match self.objects.iter().find(over).and_then(|o| Some((o, o.edit.clone()?))) {
            Some((o, e)) if self.paras[l.para].widget.is_none() => Hit { off: if x < o.rect[0] + o.rect[2] / 2.0 { e.start } else { e.end }, end: false },
            _ => self.hit_in(line, x),
        }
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
        for t in &self.tables {
            let at = self.paras[t.para].src.start;
            if r.start <= at && at < r.end {
                out.extend(t.rows.iter().map(|&(band, y, h)| (band, [t.x, y, t.w, h])));
            }
        }
        out
    }

    /// The source of the formula or diagram whose picture is under a frame-space point.
    pub fn picture_at(&self, p: [f32; 2]) -> Option<Range<usize>> {
        let hit = |o: &&Object| p[0] >= o.rect[0] && p[0] < o.rect[0] + o.rect[2] && p[1] >= o.rect[1] && p[1] < o.rect[1] + o.rect[3];
        self.objects.iter().filter(hit).find_map(|o| o.edit.clone())
    }

    /// The formula or diagram holding all of `sel` in its source.
    pub fn nested(&self, sel: Range<usize>) -> Option<Nested> {
        nested_in(&self.paras, sel)
    }

    /// The language chip under a frame-space point.
    pub fn chip_at(&self, p: [f32; 2]) -> Option<&Chip> {
        self.chips.iter().find(|c| p[0] >= c.rect[0] && p[0] < c.rect[0] + c.rect[2] && p[1] >= c.rect[1] && p[1] < c.rect[1] + c.rect[3])
    }

    /// Range of `cells` holding the lines of a cell.
    pub fn cell_lines(&self, c: CellRef) -> Range<usize> {
        self.cells.partition_point(|l| l.cell < c)..self.cells.partition_point(|l| l.cell <= c)
    }

    /// Caret in a cell's text; `line` indexes `cells`. A wrap boundary belongs to the next line.
    pub fn cell_caret(&self, c: CellRef, off: usize) -> Option<Caret> {
        let r = self.cell_lines(c);
        let k = self.cells[r.clone()].partition_point(|l| l.line.rend.start <= off).saturating_sub(1);
        let l = &self.cells.get(r.start + k)?.line;
        Some(Caret { line: r.start + k, x: l.pos[0] + x_at(&l.stops, off.clamp(l.rend.start, l.rend.end)), y: l.pos[1], h: l.h, band: l.band })
    }

    /// Offset in cell text nearest frame x on `cells[line]`.
    pub fn cell_line_hit(&self, line: usize, x: f32) -> usize {
        let l = &self.cells[line].line;
        let local = x - l.pos[0];
        l.stops.iter().min_by(|a, b| (a.1 - local).abs().total_cmp(&(b.1 - local).abs())).map_or(l.rend.start, |s| s.0)
    }

    /// Offset in a cell's text nearest a frame point, on the line nearest in y.
    pub fn cell_hit_in(&self, c: CellRef, p: [f32; 2]) -> usize {
        let r = self.cell_lines(c);
        let dist = |l: &Line| (l.pos[1] - p[1]).max(p[1] - l.pos[1] - l.h).max(0.0);
        let best = r.clone().min_by(|a, b| dist(&self.cells[*a].line).total_cmp(&dist(&self.cells[*b].line)));
        best.map_or(0, |i| self.cell_line_hit(i, p[0]))
    }

    pub fn table_box(&self, table: usize) -> Option<&TableBox> {
        self.tables.iter().find(|t| t.table == table)
    }

    /// The cell under a frame point.
    pub fn cell_at(&self, p: [f32; 2]) -> Option<CellRef> {
        let t = self.tables.iter().find(|t| p[0] >= t.x && p[0] <= t.x + t.w && t.rows.iter().any(|r| p[1] >= r.1 && p[1] < r.1 + r.2))?;
        let row = t.rows.iter().position(|r| p[1] >= r.1 && p[1] < r.1 + r.2)?;
        Some(CellRef { table: t.table, row, col: (((p[0] - t.x) / t.col_w()) as usize).min(t.cols - 1) })
    }

    /// Column of a table under frame x.
    pub fn col_at(&self, table: usize, x: f32) -> usize {
        self.table_box(table).map_or(0, |t| (((x - t.x) / t.col_w()).max(0.0) as usize).min(t.cols - 1))
    }

    /// The table para strictly between two text lines (or the document edge) in the given direction, nearest first.
    pub fn table_beyond(&self, line: usize, up: bool) -> Option<usize> {
        let pa = self.lines.get(line)?.para;
        let tables = |r: Range<usize>| r.filter_map(|i| if let Role::Table(n) = self.paras[i].role { Some(n) } else { None });
        if up {
            let from = line.checked_sub(1).map_or(0, |p| self.lines[p].para + 1);
            tables(from..pa).next_back()
        } else {
            let to = self.lines.get(line + 1).map_or(self.paras.len(), |l| l.para);
            tables(pa + 1..to).next()
        }
    }

    /// Rectangles (band, [x, y, w, h]) over a cell's text range.
    pub fn cell_rects(&self, c: CellRef, r: Range<usize>) -> Vec<(u32, [f32; 4])> {
        self.cells[self.cell_lines(c)]
            .iter()
            .filter_map(|l| {
                let l = &l.line;
                let (a, b) = (r.start.clamp(l.rend.start, l.rend.end), r.end.clamp(l.rend.start, l.rend.end));
                (a < b).then(|| (l.band, [l.pos[0] + x_at(&l.stops, a), l.pos[1], x_at(&l.stops, b) - x_at(&l.stops, a), l.h]))
            })
            .collect()
    }
}
