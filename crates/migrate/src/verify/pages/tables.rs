//! `fixTables` of prosemirror-tables 1.8.5, which decides the table Tauri shows.
use super::{Kind, Unit};
use std::collections::BTreeMap;
use yrs::branch::BranchID;

/// Larger grids are not laid out.
const MAX_AREA: usize = 100_000;

#[derive(Default)]
pub(super) struct RawCell {
    pub span: [usize; 2],
    pub header: bool,
    pub widths: Vec<Option<u32>>,
    pub blocks: Vec<(Kind, Vec<Unit>)>,
    pub places: Vec<(BranchID, Vec<u32>)>,
    /// The bytes of each formula or diagram in the cell's text.
    pub formulas: Vec<(u32, u32)>,
    pub at: (usize, usize),
    /// Absent for a cell the repair adds.
    pub id: Option<BranchID>,
}

impl RawCell {
    /// The byte where a block starts in the cell's text, or where the text ends.
    pub fn start(&self, block: usize) -> u32 {
        let through: u32 = (self.blocks.iter().take(block))
            .map(|b| b.1.iter().map(super::old::length).sum::<usize>() as u32 + 1)
            .sum();
        through - u32::from(block > 0 && block >= self.blocks.len())
    }
}

#[derive(Default)]
pub(super) struct STable {
    pub size: [usize; 2],
    pub cells: Vec<RawCell>,
    pub ratios: Vec<f64>,
    pub widths: BTreeMap<(usize, usize), u32>,
    /// Too large, or still irregular after one repair.
    pub broken: bool,
}

/// The column each cell starts in, and the grid's width.
fn starts(rows: &[Vec<RawCell>]) -> Option<(Vec<Vec<usize>>, usize)> {
    // Cells reaching down from earlier rows, by the row where they end.
    let mut ending = vec![0; rows.len() + 1];
    let (mut hanging, mut width, mut area) = (0, 0, 0);
    for (r, row) in rows.iter().enumerate() {
        hanging -= ending[r];
        let mut own = 0;
        for cell in row {
            let [w, h] = cell.span;
            own += w;
            area += w * h;
        }
        width = width.max(hanging + own);
        for cell in row.iter().filter(|c| c.span[1] > 1) {
            hanging += cell.span[0];
            ending[(r + cell.span[1]).min(rows.len())] += cell.span[0];
        }
    }
    if area > MAX_AREA || width * rows.len() > MAX_AREA {
        return None;
    }
    let mut taken = vec![false; width * rows.len()];
    let mut all = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        let mut at = r * width;
        let mut starts = Vec::new();
        for cell in row {
            while taken.get(at) == Some(&true) {
                at += 1;
            }
            starts.push(at.saturating_sub(r * width));
            for h in 0..cell.span[1].min(rows.len() - r) {
                for w in 0..cell.span[0] {
                    if let Some(slot) = taken.get_mut(at + h * width + w) {
                        *slot = true;
                    }
                }
            }
            at += cell.span[0];
        }
        all.push(starts);
    }
    Some((all, width))
}

/// Shrinks colliding and overlong cells and pads short rows. False when it stays irregular.
fn repair(rows: &mut [Vec<RawCell>]) -> bool {
    let Some((starts, width)) = starts(rows) else {
        return false;
    };
    let height = rows.len();
    let mut taken = vec![false; width * height];
    let mut add = vec![0; height];
    let mut shrink = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        for (i, cell) in row.iter().enumerate() {
            let [w, h] = cell.span;
            let mut clash = None;
            for y in 0..h.min(height - r) {
                for x in 0..w {
                    match taken.get_mut((r + y) * width + starts[r][i] + x) {
                        Some(slot) if !*slot => *slot = true,
                        Some(_) => {
                            let n = w - x;
                            add.iter_mut().skip(r).take(h).for_each(|a| *a += n);
                            clash = Some(n);
                        }
                        None => {}
                    }
                }
            }
            if clash.is_some() || r + h > height {
                shrink.push((r, i, clash.unwrap_or(0)));
            }
        }
        add[r] += (r * width..(r + 1) * width).filter(|&i| !taken[i]).count();
    }
    for (r, i, n) in shrink {
        let cell = &mut rows[r][i];
        cell.span[0] -= n.min(cell.span[0]);
        cell.span[1] = cell.span[1].min(height - r);
        cell.widths.truncate(cell.span[0]);
    }
    let first = add.iter().position(|&a| a > 0);
    let last = add.iter().rposition(|&a| a > 0);
    for (r, row) in rows.iter_mut().enumerate() {
        if add[r] == 0 {
            continue;
        }
        let header = row.first().is_some_and(|c| c.header);
        let pad = std::iter::repeat_with(|| RawCell {
            span: [1, 1],
            header,
            blocks: vec![(Kind::paragraph(), Vec::new())],
            ..RawCell::default()
        });
        // A lone short first row, or the row after it, is padded in front.
        let front = (r == 0 || first == Some(r - 1)) && last == Some(r);
        let at = if front { 0 } else { row.len() };
        row.splice(at..at, pad.take(add[r].min(MAX_AREA)));
    }
    true
}

/// A column's width as `computeMap` picks it, given to every cell of the column once one lacks it.
fn widths(cells: &mut [RawCell], height: usize) -> BTreeMap<(usize, usize), u32> {
    let mut columns: BTreeMap<usize, (u32, usize)> = BTreeMap::new();
    for cell in cells.iter() {
        for _ in 0..cell.span[1] {
            for (x, width) in cell.widths.iter().enumerate().take(cell.span[0]) {
                let Some(width) = *width else { continue };
                let found = columns.entry(cell.at.1 + x).or_insert((width, 0));
                if found.0 == width {
                    found.1 += 1;
                } else if found.1 == 1 {
                    *found = (width, 1);
                }
            }
        }
    }
    let uneven = columns.values().any(|c| c.1 < height);
    let mut out = BTreeMap::new();
    for cell in cells {
        for x in 0..cell.span[0] {
            let own = cell.widths.get(x).copied().flatten();
            let shared = columns.get(&(cell.at.1 + x)).map(|c| c.0);
            if let Some(width) = shared.filter(|_| uneven).or(own) {
                out.insert((cell.at.0, cell.at.1 + x), width);
            }
        }
    }
    out
}

pub(super) fn fix(mut rows: Vec<Vec<RawCell>>) -> STable {
    let mut table = STable {
        broken: true,
        ..STable::default()
    };
    if !repair(&mut rows) {
        table.cells = rows.into_iter().flatten().collect();
        return table;
    }
    let Some((starts, width)) = starts(&rows) else {
        table.cells = rows.into_iter().flatten().collect();
        return table;
    };
    let height = rows.len();
    let mut taken = vec![false; width * height];
    let mut regular = width > 0 && height > 0;
    for (r, (row, starts)) in rows.into_iter().zip(starts).enumerate() {
        for (mut cell, c) in row.into_iter().zip(starts) {
            cell.at = (r, c);
            let [w, h] = cell.span;
            regular &= w > 0 && c + w <= width && r + h <= height;
            if regular {
                for y in r..r + h {
                    for slot in &mut taken[y * width + c..y * width + c + w] {
                        regular &= !std::mem::replace(slot, true);
                    }
                }
            }
            table.cells.push(cell);
        }
    }
    table.size = [width, height];
    table.broken = !(regular && taken.iter().all(|t| *t));
    if !table.broken {
        table.widths = widths(&mut table.cells, height);
    }
    table
}
