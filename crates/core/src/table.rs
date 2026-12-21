use yrs::{
    Any, Array, ArrayPrelim, In, Map, MapPrelim, MapRef, Out, ReadTxn, Text, TextPrelim,
    TransactionMut,
};

use crate::{
    block::Id,
    doc::Marker,
    node::{Marks, Props, mark_attrs, props_prelim, push_run, read_marks, read_props},
};

pub(crate) const ROW_ORDER: &str = "rowOrder";
pub(crate) const ROW_RECORDS: &str = "rowRecords";
pub(crate) const ROW_TOKEN: &str = "placement";

#[derive(
    serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash,
)]
pub enum Align {
    #[default]
    None,
    Left,
    Center,
    Right,
}

impl Align {
    fn name(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "left" => Self::Left,
            "center" => Self::Center,
            "right" => Self::Right,
            _ => Self::None,
        }
    }
}

/// A table read from its shared type; `header`, `align`, `col_style` and each row are in `columns` order, missing cells empty.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub columns: Vec<String>,
    pub align: Vec<Align>,
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub col_style: Vec<Props>,
    /// Sparse rich-text runs, indexed by projected row and column for copying.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cell_marks: Vec<CellMarks>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct CellMarks {
    pub row: usize,
    pub column: usize,
    pub runs: Vec<(usize, Marks)>,
}

impl Table {
    /// Row 0 is the header, row `i + 1` is body row `i`.
    pub fn cell(&self, row: usize, col: usize) -> Option<&str> {
        let r = if row == 0 {
            &self.header
        } else {
            self.rows.get(row - 1)?
        };
        r.get(col).map(String::as_str)
    }

    pub fn row_count(&self) -> usize {
        self.rows.len() + 1
    }

    /// Column ids stay empty until the table is inserted.
    pub fn blank(body_rows: usize, cols: usize) -> Self {
        let cols = cols.max(1);
        Self {
            columns: vec![String::new(); cols],
            align: vec![Align::None; cols],
            header: vec![String::new(); cols],
            rows: vec![vec![String::new(); cols]; body_rows],
            col_style: vec![Props::new(); cols],
            cell_marks: Vec::new(),
        }
    }
}

pub(crate) fn read_table(txn: &impl ReadTxn, m: &MapRef) -> Table {
    let Some(Out::YArray(ids)) = m.get(txn, "columns") else {
        return Table::default();
    };
    let mut columns: Vec<String> = Vec::new();
    for v in ids.iter(txn) {
        if let Out::Any(Any::String(id)) = v
            && !columns.iter().any(|c| **c == *id)
        {
            columns.push(id.to_string());
        }
    }
    let mut cell_marks = Vec::new();
    let mut read_row = |row: usize, record: Option<&MapRef>| {
        columns
            .iter()
            .enumerate()
            .map(|(column, id)| {
                let Some(Out::YText(text)) = record.and_then(|record| record.get(txn, id))
                else {
                    return String::new();
                };
                let mut value = String::new();
                let mut runs = Vec::new();
                for run in text.diff(txn, |_| ()) {
                    let Out::Any(Any::String(part)) = run.insert else {
                        continue;
                    };
                    value.push_str(&part);
                    push_run(
                        &mut runs,
                        part.len(),
                        run.attributes
                            .as_deref()
                            .map_or_else(Marks::default, read_marks),
                    );
                }
                if runs.iter().any(|(_, mark)| *mark != Marks::default()) {
                    cell_marks.push(CellMarks { row, column, runs });
                }
                value
            })
            .collect::<Vec<_>>()
    };
    let map = |v: Option<Out>| match v {
        Some(Out::YMap(m)) => Some(m),
        _ => None,
    };
    let align = map(m.get(txn, "align"));
    let align = columns
        .iter()
        .map(|c| match align.as_ref().and_then(|a| a.get(txn, c)) {
            Some(Out::Any(Any::String(s))) => Align::parse(&s),
            _ => Align::None,
        })
        .collect();
    let header = read_row(0, map(m.get(txn, "header")).as_ref());
    let rows = if let Some((order, records)) = row_storage(txn, m) {
        ordered_rows(txn, &order, &records)
            .iter()
            .enumerate()
            .map(|(index, (_, _, record))| read_row(index + 1, Some(record)))
            .collect()
    } else {
        match m.get(txn, "rows") {
            Some(Out::YArray(rows)) => rows
                .iter(txn)
                .enumerate()
                .map(|(index, row)| read_row(index + 1, map(Some(row)).as_ref()))
                .collect(),
            _ => Vec::new(),
        }
    };
    let styles = map(m.get(txn, "col_style"));
    let col_style = columns
        .iter()
        .map(|c| read_props(txn, styles.as_ref().and_then(|s| s.get(txn, c))))
        .collect();
    Table {
        columns,
        align,
        header,
        rows,
        col_style,
        cell_marks,
    }
}

pub(crate) fn restore_cell_marks(txn: &mut TransactionMut, node: &MapRef, table: &Table) {
    if table.cell_marks.is_empty() {
        return;
    }
    let Some((order, records)) = row_storage(txn, node) else {
        return;
    };
    let rows = ordered_rows(txn, &order, &records);
    for cell in &table.cell_marks {
        let record = if cell.row == 0 {
            node.get(txn, "header").and_then(|record| match record {
                Out::YMap(record) => Some(record),
                _ => None,
            })
        } else {
            rows.get(cell.row - 1).map(|row| row.2.clone())
        };
        let Some(Out::YText(text)) =
            record.and_then(|row| row.get(txn, table.columns.get(cell.column)?))
        else {
            continue;
        };
        let Some(value) = table.cell(cell.row, cell.column) else {
            continue;
        };
        let mut start = 0usize;
        for (length, mark) in &cell.runs {
            let Some(end) = start.checked_add(*length) else {
                break;
            };
            if !value.is_char_boundary(start)
                || !value.is_char_boundary(end)
                || u32::try_from(end).is_err()
            {
                break;
            }
            if *length > 0 && *mark != Marks::default() {
                text.format(txn, start as u32, *length as u32, mark_attrs(mark));
            }
            start = end;
        }
    }
}

pub(crate) fn row_storage(
    txn: &impl ReadTxn,
    table: &MapRef,
) -> Option<(yrs::ArrayRef, MapRef)> {
    match (table.get(txn, ROW_ORDER), table.get(txn, ROW_RECORDS)) {
        (Some(Out::YArray(order)), Some(Out::YMap(records))) => Some((order, records)),
        _ => None,
    }
}

/// The winning placement gives the row's sequence position. Unplaced rows
/// remain visible in UUID order while their marker is missing.
pub(crate) fn ordered_rows(
    txn: &impl ReadTxn,
    order: &yrs::ArrayRef,
    records: &MapRef,
) -> Vec<(Id, Option<u32>, MapRef)> {
    let mut seen = std::collections::HashSet::new();
    let mut ordered = Vec::new();
    for (at, value) in order.iter(txn).enumerate() {
        let Some(marker) = Marker::read(at as u32, &value) else {
            continue;
        };
        let Some(Out::YMap(record)) = records.get(txn, &marker.id.to_string()) else {
            continue;
        };
        if record.get(txn, ROW_TOKEN) == Some(Out::Any(marker.token_bytes()))
            && seen.insert(marker.id)
        {
            ordered.push((marker.id, Some(marker.at), record));
        }
    }
    let mut unplaced = Vec::new();
    for (key, value) in records.iter(txn) {
        if let (Ok(id), Out::YMap(record)) = (key.parse::<Id>(), value)
            && !seen.contains(&id)
        {
            unplaced.push((id, None, record));
        }
    }
    unplaced.sort_unstable_by_key(|(id, _, _)| *id);
    ordered.extend(unplaced);
    ordered
}

pub(crate) fn row_prelim<'a>(
    ids: &[String],
    texts: impl IntoIterator<Item = &'a str>,
) -> MapPrelim {
    MapPrelim::from_iter(
        ids.iter()
            .zip(texts.into_iter().chain(std::iter::repeat("")))
            .map(|(id, t)| (id.clone(), In::from(TextPrelim::new(t)))),
    )
}

pub(crate) fn prelim(t: &Table, ids: &[String]) -> MapPrelim {
    let align = ids
        .iter()
        .zip(&t.align)
        .filter(|(_, a)| **a != Align::None)
        .map(|(id, a)| (id.clone(), Any::from(a.name())));
    let mut order = Vec::with_capacity(t.rows.len());
    let mut records = Vec::with_capacity(t.rows.len());
    for row in &t.rows {
        let id = Id::new();
        let (marker, value) = Marker::new(0, id);
        let mut record = row_prelim(ids, row.iter().map(String::as_str));
        record.insert(ROW_TOKEN.into(), In::from(marker.token_bytes()));
        order.push(value);
        records.push((id.to_string(), In::from(record)));
    }
    MapPrelim::from_iter([
        (
            "columns",
            In::from(ArrayPrelim::from_iter(
                ids.iter().map(|c| Any::from(c.as_str())),
            )),
        ),
        (
            "header",
            In::from(row_prelim(ids, t.header.iter().map(String::as_str))),
        ),
        (ROW_ORDER, In::from(ArrayPrelim::from_iter(order))),
        (ROW_RECORDS, In::from(MapPrelim::from_iter(records))),
        ("align", In::from(MapPrelim::from_iter(align))),
        (
            "col_style",
            In::from(MapPrelim::from_iter(
                ids.iter()
                    .zip(&t.col_style)
                    .filter(|(_, p)| !p.is_empty())
                    .map(|(id, p)| (id.clone(), In::from(props_prelim(p)))),
            )),
        ),
    ])
}

pub(crate) fn set_align(txn: &mut yrs::TransactionMut, m: &MapRef, id: &str, a: Align) {
    let map = match m.get(txn, "align") {
        Some(Out::YMap(x)) => x,
        _ => m.insert(txn, "align", MapPrelim::default()),
    };
    if a == Align::None {
        map.remove(txn, id);
    } else {
        map.insert(txn, id, a.name());
    }
}
