use std::ops::Range;

use myelin_core::{
    anchor::{Hang, TextSpot},
    block::Id,
    node::Pos,
};

use super::layout::{CELL_PAD, CellRef, Chip, Laid, Line, Object, TableBox, x_at};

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
    pub pos: Pos,
    /// The caret sits at the end of its visual line rather than the start of the next one.
    pub end: bool,
}

impl Laid {
    fn atom(&self, node: usize) -> bool {
        self.paras.get(node).is_some_and(|p| p.role.atom())
    }

    /// The lines of a node; none for a table or a page break.
    pub fn node_lines(&self, node: usize) -> Range<usize> {
        self.lines.partition_point(|l| l.para < node)
            ..self.lines.partition_point(|l| l.para <= node)
    }

    /// The visual line holding `pos`; a wrap boundary belongs to the next line unless `end`.
    pub fn line_for(&self, pos: Pos, end: bool) -> Option<usize> {
        let r = self.node_lines(pos.node);
        let lines = &self.lines[r.clone()];
        let i = lines
            .partition_point(|l| l.span.end < pos.at)
            .min(lines.len().checked_sub(1)?);
        let next_starts_here = lines
            .get(i + 1)
            .is_some_and(|n| n.span.start == pos.at && lines[i].span.end == pos.at);
        Some(r.start + if next_starts_here && !end { i + 1 } else { i })
    }

    pub fn caret(&self, pos: Pos, end: bool) -> Option<Caret> {
        let line = self.line_for(pos, end)?;
        let l = &self.lines[line];
        Some(Caret {
            line,
            x: l.pos[0] + x_at(&l.stops, pos.at.clamp(l.span.start, l.span.end)),
            y: l.pos[1],
            h: l.h,
            band: l.band,
        })
    }

    /// Frame x of the caret, or of a table's left edge when the caret is on one.
    pub fn caret_x(&self, pos: Pos, end: bool) -> f32 {
        self.caret(pos, end)
            .map_or_else(|| self.table_box(pos.node).map_or(0.0, |t| t.x), |c| c.x)
    }

    /// The position nearest a frame-space point; a point in a table or on a picture is on the node as a whole.
    pub fn hit(&self, p: [f32; 2]) -> Hit {
        if let Some(c) = self.cell_at(p) {
            return Hit {
                pos: Pos {
                    node: c.node,
                    at: 0,
                },
                end: false,
            };
        }
        let Some(last) = self.lines.len().checked_sub(1) else {
            return Hit {
                pos: Pos { node: 0, at: 0 },
                end: false,
            };
        };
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
        let at = if self.atom(l.para) {
            0
        } else {
            l.stops
                .iter()
                .min_by(|a, b| (a.1 - local).abs().total_cmp(&(b.1 - local).abs()))
                .map_or(l.span.start, |s| s.0)
        };
        Hit {
            pos: Pos { node: l.para, at },
            end: at == l.span.end
                && self
                    .lines
                    .get(line + 1)
                    .is_some_and(|n| n.para == l.para && n.span.start == at),
        }
    }

    /// The stop a visual line above or below `from`, at frame x `goal`: the next line of its node, else the nearest node that can hold the caret. `None` at the page's edge.
    pub fn step_line(&self, from: Pos, end: bool, goal: f32, up: bool) -> Option<Hit> {
        if !self.atom(from.node) {
            let (line, r) = (self.line_for(from, end)?, self.node_lines(from.node));
            if up && line > r.start {
                return Some(self.hit_in(line - 1, goal));
            }
            if !up && line + 1 < r.end {
                return Some(self.hit_in(line + 1, goal));
            }
        }
        let mut nodes: Box<dyn Iterator<Item = usize>> = if up {
            Box::new((0..from.node).rev())
        } else {
            Box::new(from.node + 1..self.paras.len())
        };
        nodes.find_map(|n| {
            let r = self.node_lines(n);
            if self.atom(n) {
                Some(Hit {
                    pos: Pos { node: n, at: 0 },
                    end: false,
                })
            } else if r.is_empty() {
                None
            } else {
                Some(self.hit_in(if up { r.end - 1 } else { r.start }, goal))
            }
        })
    }

    /// Frame y of a node's top and bottom; `None` for a page break.
    pub fn extent(&self, node: usize) -> Option<(f32, f32)> {
        if let Some(t) = self.table_box(node) {
            let (first, last) = (t.rows.first()?, t.rows.last()?);
            return Some((first.1, last.1 + last.2));
        }
        let r = self.node_lines(node);
        let (first, last) = (
            self.lines.get(r.start).filter(|_| !r.is_empty())?,
            &self.lines[r.end - 1],
        );
        Some((first.pos[1], last.pos[1] + last.h))
    }

    /// Frame y of the top of `node`; a node without a place (a page break, or past the last node) takes its nearest neighbour's.
    pub fn node_top(&self, node: usize) -> f32 {
        (node..self.paras.len())
            .find_map(|n| self.extent(n))
            .or_else(|| {
                (0..node.min(self.paras.len()))
                    .rev()
                    .find_map(|n| self.extent(n))
            })
            .map_or(0.0, |e| e.0)
    }

    /// Bottom of the last node that has a place, and the space its paragraph keeps below it.
    pub fn end(&self) -> Option<(f32, f32)> {
        (0..self.paras.len())
            .rev()
            .find_map(|n| Some((self.extent(n)?.1, self.paras[n].bottom)))
    }

    /// Per-line rectangles (band, [x, y, w, h]) covering `from..to`; lines the range continues past get a little extra width, and a node that is not text is covered whole once the range reaches it.
    pub fn rects(&self, from: Pos, to: Pos) -> Vec<(u32, [f32; 4])> {
        const NEWLINE: f32 = 4.0;
        let mut out = Vec::new();
        for node in from.node..=to.node.min(self.paras.len().saturating_sub(1)) {
            if self.atom(node) {
                if node == from.node || node < to.node {
                    out.extend(self.node_rects(node));
                }
                continue;
            }
            let (start, end) = (
                if node == from.node { from.at } else { 0 },
                if node == to.node { to.at } else { usize::MAX },
            );
            for l in &self.lines[self.node_lines(node)] {
                let (a, b) = (start.max(l.span.start), end.min(l.span.end));
                if a > b || (a == b && end <= l.span.end) {
                    continue;
                }
                let (xa, xb) = (x_at(&l.stops, a), x_at(&l.stops, b));
                let more = if end > l.span.end { NEWLINE } else { 0.0 };
                out.push((l.band, [l.pos[0] + xa, l.pos[1], xb - xa + more, l.h]));
            }
        }
        out
    }

    /// What marks a node that is selected as a whole: a table's rows, a picture, a rule.
    pub fn node_rects(&self, node: usize) -> Vec<(u32, [f32; 4])> {
        if let Some(t) = self.table_box(node) {
            return t
                .rows
                .iter()
                .map(|&(band, y, h)| (band, [t.x, y, t.w, h]))
                .collect();
        }
        if let Some(o) = self
            .objects
            .iter()
            .find(|o| o.node == node && o.at.is_none())
        {
            return vec![(o.band, o.rect)];
        }
        let rule = |l: &Line| {
            (
                l.band,
                [
                    l.pos[0],
                    l.pos[1] - 6.0,
                    self.width - 2.0 * l.pos[0],
                    l.h + 12.0,
                ],
            )
        };
        self.lines[self.node_lines(node)].iter().map(rule).collect()
    }

    /// The picture under a frame-space point.
    pub fn picture_at(&self, p: [f32; 2]) -> Option<&Object> {
        self.objects.iter().find(|o| {
            p[0] >= o.rect[0]
                && p[0] < o.rect[0] + o.rect[2]
                && p[1] >= o.rect[1]
                && p[1] < o.rect[1] + o.rect[3]
        })
    }

    /// The code box a chip heads, in frame space.
    pub fn code_box(&self, c: &Chip) -> [f32; 4] {
        self.decos[c.deco].rect
    }

    /// The code box of the code node `id`, in frame space.
    pub fn code_box_of(&self, id: Id) -> Option<[f32; 4]> {
        self.chips
            .iter()
            .find(|c| self.paras.get(c.para).is_some_and(|p| p.id == id))
            .map(|c| self.code_box(c))
    }

    /// The box of the cell block spanning `text` bytes of a cell, in frame space.
    pub fn cell_code_box(&self, cell: CellRef, text: Range<usize>) -> Option<[f32; 4]> {
        let table = self.table_box(cell.node)?;
        let (_, [x, _, w, _]) = table.cell_box(cell.row, cell.col)?;
        let mut lines = self.cells[self.cell_lines(cell)]
            .iter()
            .map(|l| &l.line)
            .filter(|l| (text.start..=text.end).contains(&l.span.start));
        let first = lines.next()?;
        let last = lines.next_back().unwrap_or(first);
        Some([
            x + CELL_PAD[0],
            first.pos[1],
            w - 2.0 * CELL_PAD[0],
            last.pos[1] + last.h - first.pos[1],
        ])
    }

    /// The language chip under a frame-space point.
    pub fn chip_at(&self, p: [f32; 2]) -> Option<&Chip> {
        self.chips.iter().find(|c| {
            p[0] >= c.rect[0]
                && p[0] < c.rect[0] + c.rect[2]
                && p[1] >= c.rect[1]
                && p[1] < c.rect[1] + c.rect[3]
        })
    }

    /// Range of `cells` holding the lines of a cell.
    pub fn cell_lines(&self, c: CellRef) -> Range<usize> {
        self.cells.partition_point(|l| l.cell < c)..self.cells.partition_point(|l| l.cell <= c)
    }

    /// Caret in a cell's text; `line` indexes `cells`. A wrap boundary belongs to the next line.
    pub fn cell_caret(&self, c: CellRef, off: usize) -> Option<Caret> {
        let r = self.cell_lines(c);
        let k = self.cells[r.clone()]
            .partition_point(|l| l.line.span.start <= off)
            .saturating_sub(1);
        let l = &self.cells.get(r.start + k)?.line;
        Some(Caret {
            line: r.start + k,
            x: l.pos[0] + x_at(&l.stops, off.clamp(l.span.start, l.span.end)),
            y: l.pos[1],
            h: l.h,
            band: l.band,
        })
    }

    /// Offset in cell text nearest frame x on `cells[line]`.
    pub fn cell_line_hit(&self, line: usize, x: f32) -> usize {
        let l = &self.cells[line].line;
        let local = x - l.pos[0];
        l.stops
            .iter()
            .min_by(|a, b| (a.1 - local).abs().total_cmp(&(b.1 - local).abs()))
            .map_or(l.span.start, |s| s.0)
    }

    /// Offset in a cell's text nearest a frame point, on the line nearest in y.
    pub fn cell_hit_in(&self, c: CellRef, p: [f32; 2]) -> usize {
        self.cell_line_at(c, p[1])
            .map_or(0, |i| self.cell_line_hit(i, p[0]))
    }

    fn cell_line_at(&self, c: CellRef, y: f32) -> Option<usize> {
        let dist = |l: &Line| (l.pos[1] - y).max(y - l.pos[1] - l.h).max(0.0);
        self.cell_lines(c)
            .min_by(|a, b| dist(&self.cells[*a].line).total_cmp(&dist(&self.cells[*b].line)))
    }

    /// The node under a frame point and, in text, the character that holds its line.
    pub fn hang_at(&self, p: [f32; 2]) -> Hang {
        // A wrap boundary would name the next line, so the character before it is taken.
        let on_line = |l: &Line, next: Option<&Line>, at: usize| {
            if next.is_some_and(|n| n.span.start == at) {
                let mut before = l.stops.iter().rev().map(|s| s.0);
                before.find(|s| *s < at).unwrap_or(l.span.start)
            } else {
                at
            }
        };
        let (node, cell, at) = if let Some(c) = self.cell_at(p) {
            let Some(i) = self.cell_line_at(c, p[1]) else {
                return c.node.into();
            };
            let next = self.cells.get(i + 1).filter(|l| l.cell == c);
            let at = on_line(
                &self.cells[i].line,
                next.map(|l| &l.line),
                self.cell_line_hit(i, p[0]),
            );
            (c.node, Some((c.row, c.col)), at)
        } else {
            let hit = self.hit(p);
            let at = match self.line_for(hit.pos, hit.end) {
                Some(i) => {
                    let next = self.lines.get(i + 1).filter(|l| l.para == hit.pos.node);
                    on_line(&self.lines[i], next, hit.pos.at)
                }
                None => return hit.pos.node.into(),
            };
            (hit.pos.node, None, at)
        };
        let spot = TextSpot {
            cell,
            at,
            drop: 0.0,
        };
        Hang {
            node,
            spot: self.spot_line(node, &spot).map(|y| TextSpot {
                drop: y - self.node_top(node),
                ..spot
            }),
        }
    }

    /// Frame y of the line a spot is on; `None` where its text is not shown as lines.
    fn spot_line(&self, node: usize, spot: &TextSpot) -> Option<f32> {
        let caret = match spot.cell {
            Some((row, col)) => {
                let cell = CellRef { node, row, col };
                (!self.cell_lines(cell).is_empty())
                    .then(|| self.cell_caret(cell, spot.at))
                    .flatten()
            }
            None if self.atom(node) => None,
            None => self.caret(Pos { node, at: spot.at }, false),
        };
        Some(caret?.y)
    }

    /// Frame y that what hangs at `node` is placed from.
    pub fn hang_top(&self, node: usize, spot: Option<&TextSpot>) -> f32 {
        spot.and_then(|s| Some(self.spot_line(node, s)? - s.drop))
            .unwrap_or_else(|| self.node_top(node))
    }

    pub fn table_box(&self, node: usize) -> Option<&TableBox> {
        self.tables.iter().find(|t| t.node == node)
    }

    /// The cell under a frame point.
    pub fn cell_at(&self, p: [f32; 2]) -> Option<CellRef> {
        let t = self.tables.iter().find(|t| {
            p[0] >= t.x
                && p[0] <= t.x + t.w
                && t.rows.iter().any(|r| p[1] >= r.1 && p[1] < r.1 + r.2)
        })?;
        let row = t
            .rows
            .iter()
            .position(|r| p[1] >= r.1 && p[1] < r.1 + r.2)?;
        let [row, col, ..] = t.cover(row, t.col_at(p[0]));
        Some(CellRef {
            node: t.node,
            row,
            col,
        })
    }

    /// Column of a table under frame x.
    pub fn col_at(&self, node: usize, x: f32) -> usize {
        self.table_box(node).map_or(0, |t| t.col_at(x))
    }

    /// Rectangles (band, [x, y, w, h]) over a cell's text range.
    pub fn cell_rects(&self, c: CellRef, r: Range<usize>) -> Vec<(u32, [f32; 4])> {
        self.cells[self.cell_lines(c)]
            .iter()
            .filter_map(|l| {
                let l = &l.line;
                let (a, b) = (
                    r.start.clamp(l.span.start, l.span.end),
                    r.end.clamp(l.span.start, l.span.end),
                );
                (a < b).then(|| {
                    (
                        l.band,
                        [
                            l.pos[0] + x_at(&l.stops, a),
                            l.pos[1],
                            x_at(&l.stops, b) - x_at(&l.stops, a),
                            l.h,
                        ],
                    )
                })
            })
            .collect()
    }
}
