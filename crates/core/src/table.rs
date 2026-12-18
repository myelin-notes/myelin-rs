use yrs::{
    Any, Array, ArrayPrelim, GetString, In, Map, MapPrelim, MapRef, Out, ReadTxn, TextPrelim,
};

use crate::node::{Props, props_prelim, read_props};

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
    let text = |row: Option<&MapRef>, id: &str| match row.and_then(|r| r.get(txn, id)) {
        Some(Out::YText(t)) => t.get_string(txn),
        _ => String::new(),
    };
    let map = |v: Option<Out>| match v {
        Some(Out::YMap(m)) => Some(m),
        _ => None,
    };
    let row = |r: Option<&MapRef>| columns.iter().map(|c| text(r, c)).collect::<Vec<_>>();
    let align = map(m.get(txn, "align"));
    let align = columns
        .iter()
        .map(|c| match align.as_ref().and_then(|a| a.get(txn, c)) {
            Some(Out::Any(Any::String(s))) => Align::parse(&s),
            _ => Align::None,
        })
        .collect();
    let header = row(map(m.get(txn, "header")).as_ref());
    let rows = match m.get(txn, "rows") {
        Some(Out::YArray(rows)) => rows.iter(txn).map(|r| row(map(Some(r)).as_ref())).collect(),
        _ => Vec::new(),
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
    }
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
        (
            "rows",
            In::from(ArrayPrelim::from_iter(t.rows.iter().map(|r| {
                In::from(row_prelim(ids, r.iter().map(String::as_str)))
            }))),
        ),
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
