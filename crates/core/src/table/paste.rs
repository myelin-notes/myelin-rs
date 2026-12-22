use std::collections::HashMap;

use super::{CellData, Table, block_kind, sound};
use crate::node::{Kind, NodeData, push_run};

/// Bounds the grid a paste can ask for.
pub const MAX_PASTED_CELLS: usize = 10_000;

/// A cell on its way into a table.
#[derive(Clone, Debug)]
pub struct PastedCell {
    pub header: bool,
    /// Columns and rows covered.
    pub span: [usize; 2],
    /// Stored px widths of the covered columns; 0 is unset.
    pub widths: Vec<u32>,
    pub blocks: Vec<NodeData>,
}

impl Table {
    /// Lays cells out row by row into the first free slots, as HTML and `prosemirror-tables` do:
    /// a `rowspan` past the last row is cut, short rows are filled, and columns share their widths.
    pub fn from_rows(rows: Vec<Vec<PastedCell>>) -> Option<Self> {
        let height = rows.len();
        let mut used: Vec<Vec<bool>> = vec![Vec::new(); height];
        let (mut placed, mut width, mut area) = (Vec::new(), 0, 0);
        for (r, row) in rows.into_iter().enumerate() {
            let mut c = 0;
            for mut cell in row {
                while used[r].get(c) == Some(&true) {
                    c += 1;
                }
                let wanted = cell.span[0].clamp(1, 1000);
                let mut w = 1;
                while w < wanted && used[r].get(c + w) != Some(&true) {
                    w += 1;
                }
                let h = cell.span[1].clamp(1, height - r);
                area += w * h;
                if area > MAX_PASTED_CELLS || c + w > 1000 {
                    return None;
                }
                for line in &mut used[r..r + h] {
                    line.resize(line.len().max(c + w), false);
                    line[c..c + w].fill(true);
                }
                cell.span = [w, h];
                placed.push((r, c, cell));
                c += w;
                width = width.max(c);
            }
        }
        if width == 0 || width.checked_mul(height)? > MAX_PASTED_CELLS {
            return None;
        }
        // A missing cell takes the role of its row's first one.
        let mut first_header = vec![false; height];
        for (r, _, cell) in placed.iter().rev() {
            first_header[*r] = cell.header;
        }
        for (r, line) in used.iter_mut().enumerate() {
            line.resize(width, false);
            for (c, _) in line.iter().enumerate().filter(|(_, taken)| !**taken) {
                let cell = PastedCell {
                    header: first_header[r],
                    span: [1, 1],
                    widths: Vec::new(),
                    blocks: Vec::new(),
                };
                placed.push((r, c, cell));
            }
        }
        placed.sort_by_key(|p| (p.0, p.1));

        let mut header_row = vec![None; height];
        for (r, _, cell) in &placed {
            *header_row[*r].get_or_insert(true) &= cell.header;
        }
        let mut t = Self::blank(height - 1, width);
        t.head = (0..height)
            .filter(|&r| header_row[r] == Some(true))
            .collect();
        for (r, c, cell) in placed {
            let header = t.head.contains(&r);
            let mut data = CellData::new(r, c);
            data.span = cell.span;
            data.header = (cell.header != header).then_some(cell.header);
            let text = set_blocks(&mut data, cell.blocks);
            if r == 0 {
                t.header[c] = text;
            } else {
                t.rows[r - 1][c] = text;
            }
            if !data.is_plain() {
                t.cells.push(data);
            }
            let widths = cell.widths.into_iter().take(cell.span[0]);
            t.widths.extend(
                widths
                    .enumerate()
                    .filter(|w| w.1 > 0)
                    .map(|(i, px)| (r, c + i, px)),
            );
        }
        t.share_widths();
        Some(t)
    }

    /// The pin's `fixTables`: when a column's width is not on every row, the commonest goes on all of it.
    pub(crate) fn share_widths(&mut self) {
        if self.widths.is_empty() {
            return;
        }
        let (height, width) = (self.row_count(), self.columns.len());
        let anchors: Vec<Vec<(usize, usize)>> = {
            let mut grid: Vec<Vec<_>> = (0..height)
                .map(|r| (0..width).map(|c| (r, c)).collect())
                .collect();
            for d in self.cells.iter().filter(|d| d.span != [1, 1]) {
                for line in grid.iter_mut().skip(d.row).take(d.span[1]) {
                    for slot in line.iter_mut().skip(d.column).take(d.span[0]) {
                        *slot = (d.row, d.column);
                    }
                }
            }
            grid
        };
        let own: HashMap<(usize, usize), u32> =
            self.widths.iter().map(|w| ((w.0, w.1), w.2)).collect();
        let mut columns: Vec<Option<(u32, usize)>> = vec![None; width];
        for line in &anchors {
            for (c, &(r, _)) in line.iter().enumerate() {
                let Some(&px) = own.get(&(r, c)) else {
                    continue;
                };
                match &mut columns[c] {
                    Some((prev, n)) if *prev == px => *n += 1,
                    Some((_, n)) if *n != 1 => {}
                    slot => *slot = Some((px, 1)),
                }
            }
        }
        if columns.iter().flatten().all(|c| c.1 >= height) {
            return;
        }
        let mut widths = Vec::new();
        for (r, line) in anchors.iter().enumerate() {
            for (c, anchor) in line.iter().enumerate() {
                if anchor.0 != r {
                    continue;
                }
                if let Some(px) = columns[c]
                    .map(|w| w.0)
                    .or_else(|| own.get(&(r, c)).copied())
                {
                    widths.push((r, c, px));
                }
            }
        }
        self.widths = widths;
    }

    /// The cell anchored at a position, ready to be written elsewhere.
    pub fn pasted_cell(&self, row: usize, col: usize) -> PastedCell {
        let span = self.span(row, col);
        PastedCell {
            header: self.is_header(row, col),
            span,
            widths: (col..col + span[0])
                .map(|c| self.width(row, c).unwrap_or(0))
                .collect(),
            blocks: self.blocks(row, col),
        }
    }

    /// The pin's `clipCells`: cuts or repeats these cells to cover `width` columns and `height` rows.
    pub fn clipped(&self, width: usize, height: usize) -> Option<Self> {
        if width.checked_mul(height)? > MAX_PASTED_CELLS {
            return None;
        }
        let source: Vec<Vec<PastedCell>> = (0..self.row_count())
            .map(|r| {
                (0..self.columns.len())
                    .filter(|&c| self.anchor(r, c) == (r, c))
                    .map(|c| self.pasted_cell(r, c))
                    .collect()
            })
            .collect();
        // Columns of each row that a taller cell above already fills.
        let mut taken = vec![0; source.len()];
        let mut rows = Vec::with_capacity(source.len());
        for (r, line) in source.iter().enumerate() {
            let (mut col, mut out) = (taken[r], Vec::new());
            for cell in line.iter().cycle() {
                if col >= width {
                    break;
                }
                let mut cell = cell.clone();
                cell.span[0] = cell.span[0].min(width - col);
                col += cell.span[0];
                for below in taken.iter_mut().skip(r + 1).take(cell.span[1] - 1) {
                    *below += cell.span[0];
                }
                out.push(cell);
            }
            rows.push(out);
        }
        let rows = (0..height)
            .map(|r| {
                let mut line = rows[r % rows.len()].clone();
                for cell in &mut line {
                    if r + cell.span[1] > height {
                        // As the pin's `clipCells`, which takes the span from the height, not the row.
                        cell.span[1] = height.saturating_sub(cell.span[1]).max(1);
                    }
                }
                line
            })
            .collect();
        Self::from_rows(rows)
    }
}

/// Puts `blocks` into a cell's record and returns its text.
fn set_blocks(data: &mut CellData, blocks: Vec<NodeData>) -> String {
    let mut text = String::new();
    let mut marked = false;
    let mut runs = Vec::new();
    for (i, block) in blocks.into_iter().enumerate() {
        let mut block = sound(block);
        let kind = block_kind(&block.kind);
        if !matches!(kind, Kind::Code { .. } | Kind::Math | Kind::Mermaid) {
            block.text = block.text.replace(['\n', '\r'], " ");
        }
        if i > 0 {
            data.breaks.push((text.len(), kind));
            text.push('\n');
            push_run(&mut runs, 1, Default::default());
        } else if kind != Kind::Para {
            data.kind = Some(kind);
        }
        let at = text.len();
        for (len, m) in block.runs() {
            marked |= m != Default::default();
            push_run(&mut runs, len, m);
        }
        data.objects
            .extend(block.objects.into_iter().map(|(o, v)| (o + at, v)));
        data.inline
            .extend(block.inline.into_iter().map(|(o, v)| (o + at, v)));
        text.push_str(&block.text);
    }
    if marked {
        data.runs = runs;
    }
    text
}
