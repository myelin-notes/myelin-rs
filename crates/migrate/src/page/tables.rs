//! `fixTables` of prosemirror-tables 1.8.5, which the Tauri editor runs over what it shows.
use super::tree::{Child, Node};
use crate::element::number;
use std::collections::HashSet;
use yrs::Any;

/// Bounds the work a hostile span can ask for; far beyond any real table.
const MAX_AREA: usize = 200_000;
const MAX_COLSPAN: usize = 1000;

pub(super) enum Fixed {
    Same,
    Changed,
    /// No row holds a cell; the editor removes it.
    Empty,
    TooLarge,
}

#[derive(Clone)]
struct Cell {
    colspan: usize,
    rowspan: usize,
    colwidth: Option<Vec<f64>>,
}

pub(super) fn colwidth(node: &Node) -> Option<Vec<f64>> {
    match node.attrs.get("colwidth")? {
        Any::Array(w) => Some(w.iter().map(|v| number(v).unwrap_or(0.)).collect()),
        _ => None,
    }
}

/// Columns and rows of a cell whose spans `fix` has made whole.
pub(super) fn span(node: &Node) -> [usize; 2] {
    ["colspan", "rowspan"]
        .map(|key| (node.attrs.get(key).and_then(number)).map_or(1, |v| (v as usize).max(1)))
}

fn cells(row: &Node) -> impl Iterator<Item = &Node> {
    row.children.iter().filter_map(|c| match c {
        Child::Node(n) => Some(n),
        Child::Text(_) => None,
    })
}

/// Replaces spans that are not positive whole numbers, which mean nothing on screen either.
pub(super) fn clean_spans(table: &mut Node) -> bool {
    let mut repaired = false;
    for row in &mut table.children {
        let Child::Node(row) = row else { continue };
        for cell in &mut row.children {
            let Child::Node(cell) = cell else { continue };
            for (key, max) in [("colspan", MAX_COLSPAN), ("rowspan", MAX_AREA)] {
                let Some(v) = cell.attrs.get(key).and_then(number) else {
                    continue;
                };
                let whole = if v >= 1. && v.fract() == 0. {
                    v.min(max as f64)
                } else {
                    1.
                };
                if whole != v {
                    cell.attrs.insert(key.into(), Any::from(whole));
                    repaired = true;
                }
            }
        }
    }
    repaired
}

pub(super) fn fix(table: &mut Node) -> Fixed {
    let rows: Vec<Vec<Cell>> = cells(table)
        .map(|row| {
            cells(row)
                .map(|c| {
                    let [colspan, rowspan] = span(c);
                    Cell {
                        colspan,
                        rowspan,
                        colwidth: colwidth(c),
                    }
                })
                .collect()
        })
        .collect();
    let height = rows.len();

    // Rows spanned into from above widen a row; `ending` drops them again.
    let mut ending = vec![0usize; height + 1];
    let (mut width, mut carried, mut work) = (0usize, 0usize, 0usize);
    for (r, row) in rows.iter().enumerate() {
        carried -= ending[r];
        let own: usize = row.iter().map(|c| c.colspan).sum();
        width = width.max(own + carried);
        for c in row {
            work = work.saturating_add(c.colspan.saturating_mul(c.rowspan.min(height)));
            if c.rowspan > 1 {
                carried += c.colspan;
                ending[(r + c.rowspan).min(height)] += c.colspan;
            }
        }
    }
    if width == 0 || height == 0 {
        return Fixed::Empty;
    }
    if width.saturating_mul(height) > MAX_AREA || work > 2 * MAX_AREA {
        return Fixed::TooLarge;
    }

    let area = width * height;
    // The number of the cell at each place, from 1; 0 is free.
    let mut map = vec![0usize; area];
    let all: Vec<&Cell> = rows.iter().flatten().collect();
    let mut updates: Vec<Option<Cell>> = vec![None; all.len()];
    let mut later = Vec::new();
    let mut must_add = vec![0usize; height];
    let mut widths: Vec<(f64, usize)> = vec![(0., 0); width];
    let (mut pos, mut number_of) = (0usize, 0usize);
    for (r, row) in rows.iter().enumerate() {
        for i in 0.. {
            while pos < area && map[pos] != 0 {
                pos += 1;
            }
            let Some(cell) = row.get(i) else { break };
            let k = number_of;
            number_of += 1;
            for h in 0..cell.rowspan {
                if h + r >= height {
                    let mut new = cell.clone();
                    new.rowspan -= cell.rowspan - h;
                    later.push((k, new));
                    break;
                }
                let start = pos + h * width;
                for w in 0..cell.colspan {
                    if map.get(start + w) == Some(&0) {
                        map[start + w] = k + 1;
                    } else {
                        let n = cell.colspan - w;
                        let mut new = cell.clone();
                        new.colspan -= n;
                        if let Some(list) = &mut new.colwidth {
                            let from = new.colspan.min(list.len());
                            list.drain(from..(from + n).min(list.len()));
                        }
                        new.colwidth = new.colwidth.filter(|l| l.iter().any(|w| *w > 0.));
                        for j in 0..cell.rowspan.min(height - r) {
                            must_add[r + j] += n;
                        }
                        later.push((k, new));
                    }
                    let px = cell.colwidth.as_ref().and_then(|l| l.get(w).copied());
                    if let Some(px) = px.filter(|v| *v != 0. && !v.is_nan()) {
                        let column = &mut widths[(start + w) % width];
                        if column.1 == 0 || column.0 != px && column.1 == 1 {
                            *column = (px, 1);
                        } else if column.0 == px {
                            column.1 += 1;
                        }
                    }
                }
            }
            pos += cell.colspan;
        }
        while pos < (r + 1) * width {
            must_add[r] += usize::from(map.get(pos) == Some(&0));
            pos += 1;
        }
    }

    if widths.iter().any(|c| c.1 != 0 && c.1 < height) {
        let mut seen = vec![false; all.len()];
        for (i, &k) in map.iter().enumerate() {
            let Some(k) = k.checked_sub(1) else { continue };
            if std::mem::replace(&mut seen[k], true) {
                continue;
            }
            let cell = all[k];
            let mut new: Option<Vec<f64>> = None;
            for j in 0..cell.colspan {
                let (px, n) = widths[(i + j) % width];
                let old = cell.colwidth.as_ref().and_then(|l| l.get(j).copied());
                if n != 0 && old != Some(px) {
                    let list = new.get_or_insert_with(|| {
                        (cell.colwidth.clone()).unwrap_or_else(|| vec![0.; cell.colspan])
                    });
                    list.resize(list.len().max(j + 1), 0.);
                    list[j] = px;
                }
            }
            if let Some(list) = new {
                updates[k] = Some(Cell {
                    colwidth: Some(list),
                    ..cell.clone()
                });
            }
        }
    }
    let reshaped = !later.is_empty();
    // Each problem rewrites a cell from its stored attributes, so the last one wins.
    for (k, new) in later {
        updates[k] = Some(new);
    }
    if updates.iter().all(Option::is_none) && must_add.iter().all(|n| *n == 0) {
        return Fixed::Same;
    }
    let reshaped = reshaped || must_add.iter().any(|n| *n > 0);

    let first = must_add.iter().position(|n| *n > 0);
    let last = must_add.iter().rposition(|n| *n > 0);
    let mut updates = updates.into_iter();
    let stored = table.children.iter_mut().filter_map(|c| match c {
        Child::Node(n) => Some(n),
        Child::Text(_) => None,
    });
    for (r, row) in stored.enumerate() {
        let role = cells(row).next().map(|c| c.name.clone());
        for cell in &mut row.children {
            let Child::Node(cell) = cell else { continue };
            let Some(new) = updates.next().flatten() else {
                continue;
            };
            cell.attrs
                .insert("colspan".into(), Any::from(new.colspan as f64));
            cell.attrs
                .insert("rowspan".into(), Any::from(new.rowspan as f64));
            let list = new.colwidth.map(|l| l.into_iter().map(Any::from).collect());
            cell.attrs
                .insert("colwidth".into(), list.map_or(Any::Null, Any::Array));
        }
        let name = role.unwrap_or_else(|| "table_cell".into());
        let added = (0..must_add[r]).map(|_| Child::Node(blank(&name)));
        let at_start = (r == 0 || first.map(|f| f + 1) == Some(r)) && last == Some(r);
        if at_start {
            row.children.splice(0..0, added);
        } else {
            row.children.extend(added);
        }
    }
    // Giving each cell of a column its width is not a repair worth a note.
    if reshaped {
        Fixed::Changed
    } else {
        Fixed::Same
    }
}

/// A cell and where it lands once earlier spans have taken their places.
pub(super) struct Placed<'a> {
    pub row: usize,
    pub column: usize,
    /// Columns and rows covered.
    pub span: [usize; 2],
    pub node: &'a Node,
}

/// The cells in document order, and the number of columns.
pub(super) fn place(table: &Node) -> (Vec<Placed<'_>>, usize) {
    let height = cells(table).count();
    let mut taken = HashSet::new();
    let mut placed = Vec::new();
    let mut columns = 0;
    for (r, row) in cells(table).enumerate() {
        let mut c = 0;
        for node in cells(row) {
            while taken.contains(&(r, c)) {
                c += 1;
            }
            let [colspan, rowspan] = span(node);
            let w = 1
                + (1..colspan)
                    .take_while(|w| !taken.contains(&(r, c + w)))
                    .count();
            let h = 1
                + (1..rowspan.min(height - r))
                    .take_while(|h| (c..c + w).all(|c| !taken.contains(&(r + h, c))))
                    .count();
            taken.extend((r..r + h).flat_map(|r| (c..c + w).map(move |c| (r, c))));
            placed.push(Placed {
                row: r,
                column: c,
                span: [w, h],
                node,
            });
            c += w;
            columns = columns.max(c);
        }
    }
    (placed, columns)
}

fn blank(name: &str) -> Node {
    let paragraph = Node {
        name: "paragraph".into(),
        attrs: Default::default(),
        children: Vec::new(),
    };
    Node {
        name: name.into(),
        attrs: Default::default(),
        children: vec![Child::Node(paragraph)],
    }
}
