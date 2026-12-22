use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    block::Id,
    node::{Kind, Node},
};

pub const DEFAULT_SIZE: [f32; 2] = [360.0, 220.0];
pub const MAX_FIT: [f32; 2] = [720.0, 520.0];
pub const MIN_SIZE: [f32; 2] = [220.0, 96.0];
pub const ATTACH_GAP: f32 = 24.0;
pub const DETACH_NUDGE: f32 = 24.0;
pub const SPAWN_GAP: f32 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    Python,
    JavaScript,
    TypeScript,
    Ruby,
    Bash,
    Go,
    Rust,
    C,
    Cpp,
}

impl Lang {
    pub fn name(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::JavaScript => "javascript",
            Self::TypeScript => "typescript",
            Self::Ruby => "ruby",
            Self::Bash => "bash",
            Self::Go => "go",
            Self::Rust => "rust",
            Self::C => "c",
            Self::Cpp => "cpp",
        }
    }
}

/// A fence info token, or an alias of one, as a runnable language.
pub fn canonicalize(token: &str) -> Option<Lang> {
    Some(match token.trim().to_lowercase().as_str() {
        "python" | "py" => Lang::Python,
        "javascript" | "js" | "node" => Lang::JavaScript,
        "typescript" | "ts" => Lang::TypeScript,
        "ruby" | "rb" => Lang::Ruby,
        "bash" | "sh" | "shell" => Lang::Bash,
        "go" | "golang" => Lang::Go,
        "rust" | "rs" => Lang::Rust,
        "c" => Lang::C,
        "cpp" | "c++" | "cxx" | "cc" => Lang::Cpp,
        _ => return None,
    })
}

fn code_lang(n: &Node) -> Option<Lang> {
    match &n.kind {
        Kind::Code { lang, .. } => canonicalize(lang),
        _ => None,
    }
}

/// A code block among a page's nodes: node `node`, or in that table the cell block at (row, column, first byte).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodeAt {
    pub node: usize,
    pub cell: Option<(usize, usize, usize)>,
}

impl From<usize> for CodeAt {
    fn from(node: usize) -> Self {
        Self { node, cell: None }
    }
}

/// The block `id` names. A pasted cell block keeps its id, so the first in document order wins.
pub fn find(nodes: &[Node], id: Id) -> Option<CodeAt> {
    nodes.iter().enumerate().find_map(|(node, n)| {
        if n.id == id {
            return Some(node.into());
        }
        let Kind::Table(t) = &n.kind else { return None };
        let c = t.code_blocks().find(|c| c.id == Some(id))?;
        Some(CodeAt {
            node,
            cell: Some((c.row, c.column, c.at)),
        })
    })
}

/// Org-mode style: the bodies of every same-language code block up to and including `target`, in document order, cells among them.
pub fn concat(nodes: &[Node], target: impl Into<CodeAt>) -> Option<(Lang, String)> {
    let target = target.into();
    let n = nodes.get(target.node)?;
    let lang = match (target.cell, &n.kind) {
        (None, _) => code_lang(n)?,
        (Some((row, col, at)), Kind::Table(t)) => t
            .code_blocks()
            .find(|c| (c.row, c.column, c.at) == (row, col, at))
            .and_then(|c| canonicalize(c.lang))?,
        _ => return None,
    };
    let mut bodies: Vec<&str> = Vec::new();
    for (i, n) in nodes.iter().enumerate().take(target.node + 1) {
        if code_lang(n) == Some(lang) {
            bodies.push(n.text.as_str());
        }
        let Kind::Table(t) = &n.kind else { continue };
        let end = target.cell.filter(|_| i == target.node);
        bodies.extend(
            t.code_blocks()
                .filter(|c| end.is_none_or(|end| (c.row, c.column, c.at) <= end))
                .filter(|c| canonicalize(c.lang) == Some(lang))
                .map(|c| t.block_text(c.row, c.column, c.at)),
        );
    }
    Some((lang, bodies.join("\n")))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    Stdout,
    Stderr,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum RunItem {
    Line {
        stream: Stream,
        text: String,
    },
    Display {
        data: Map<String, Value>,
        metadata: Map<String, Value>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunResult {
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub error: Option<String>,
    pub cancelled: bool,
}

/// The part of a run an output card shows; what a detached card keeps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunOutput {
    pub language: Lang,
    pub items: Vec<RunItem>,
    /// Items dropped off the front of `items` at the cap.
    pub dropped: u64,
    pub result: Option<RunResult>,
}

pub const TABLE_MIME: &str = "application/vnd.dataresource+json";
pub const RICH_MIMES: [&str; 5] = [
    TABLE_MIME,
    "text/html",
    "image/png",
    "image/jpeg",
    "image/svg+xml",
];

/// The richest MIME type a display renders as, or `None` when it renders as plain text.
pub fn rich_mime(item: &RunItem) -> Option<&'static str> {
    let RunItem::Display { data, .. } = item else {
        return None;
    };
    RICH_MIMES
        .into_iter()
        .find(|m| data.get(*m).is_some_and(|v| !v.is_null()))
}

/// Drops the MIME representations that are never rendered, which can be megabytes each.
pub fn trim_for_storage(item: &RunItem) -> RunItem {
    let RunItem::Display { data, metadata } = item else {
        return item.clone();
    };
    let mime = rich_mime(item).unwrap_or("text/plain");
    RunItem::Display {
        data: Map::from_iter([(
            mime.to_owned(),
            data.get(mime).cloned().unwrap_or(Value::Null),
        )]),
        metadata: metadata
            .get(mime)
            .map(|v| Map::from_iter([(mime.to_owned(), v.clone())]))
            .unwrap_or_default(),
    }
}

/// A display line's `{data, metadata}` bundle; `None` when it isn't one.
pub fn parse_display(bundle: &str) -> Option<RunItem> {
    let Value::Object(mut b) = serde_json::from_str(bundle).ok()? else {
        return None;
    };
    let Some(Value::Object(data)) = b.remove("data") else {
        return None;
    };
    let metadata = match b.remove("metadata") {
        Some(Value::Object(m)) => m,
        None | Some(Value::Null) => Map::new(),
        _ => return None,
    };
    Some(RunItem::Display { data, metadata })
}

pub struct Column {
    pub name: String,
    pub numeric: bool,
    pub index: bool,
}

pub struct Cell {
    pub text: String,
    pub num: Option<f64>,
    pub missing: bool,
}

/// A `dataresource` bundle as rows of display text.
pub struct Table {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Cell>>,
    /// Rows in the full frame, which exceeds `rows.len()` when the bootstrap truncated it.
    pub total: usize,
}

fn cell(v: Option<&Value>) -> Cell {
    match v {
        None | Some(Value::Null) => Cell {
            text: "NaN".into(),
            num: None,
            missing: true,
        },
        Some(Value::String(s)) => Cell {
            text: s.clone(),
            num: None,
            missing: false,
        },
        Some(Value::Number(n)) => Cell {
            text: n.as_f64().map_or_else(|| n.to_string(), |f| f.to_string()),
            num: n.as_f64(),
            missing: false,
        },
        Some(v) => Cell {
            text: v.to_string(),
            num: None,
            missing: false,
        },
    }
}

impl Table {
    /// The table a display item renders as, or `None` when its bundle isn't a well-formed dataresource.
    pub fn from_item(item: &RunItem) -> Option<Self> {
        let RunItem::Display { data, metadata } = item else {
            return None;
        };
        let table = data.get(TABLE_MIME)?;
        let fields = table.pointer("/schema/fields")?.as_array()?;
        let index: Vec<&str> = table
            .pointer("/schema/primaryKey")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let columns: Vec<Column> = fields
            .iter()
            .map(|f| {
                let name = f.get("name")?.as_str()?.to_owned();
                let numeric = matches!(
                    f.get("type").and_then(Value::as_str),
                    Some("integer" | "number")
                );
                Some(Column {
                    index: index.contains(&name.as_str()),
                    name,
                    numeric,
                })
            })
            .collect::<Option<_>>()?;
        let rows: Vec<Vec<Cell>> = table
            .get("data")?
            .as_array()?
            .iter()
            .map(|r| columns.iter().map(|c| cell(r.get(&c.name))).collect())
            .collect();
        let total = metadata
            .get(TABLE_MIME)
            .and_then(|m| m.get("totalRows"))
            .and_then(Value::as_u64)
            .map_or(0, |n| n as usize)
            .max(rows.len());
        Some(Self {
            columns,
            rows,
            total,
        })
    }

    /// Row indices in display order: ascending, descending, or as sent. Missing values sort after present ones, before them when descending.
    pub fn order(&self, sort: Option<(usize, bool)>) -> Vec<usize> {
        let mut ix: Vec<usize> = (0..self.rows.len()).collect();
        if let Some((col, desc)) = sort.filter(|s| s.0 < self.columns.len()) {
            ix.sort_by(|&a, &b| {
                let (a, b) = (&self.rows[a][col], &self.rows[b][col]);
                let o = match (a.missing, b.missing) {
                    (true, true) => std::cmp::Ordering::Equal,
                    (true, false) => std::cmp::Ordering::Greater,
                    (false, true) => std::cmp::Ordering::Less,
                    _ => match (a.num, b.num) {
                        (Some(x), Some(y)) => x.total_cmp(&y),
                        _ => natural_cmp(&a.text, &b.text),
                    },
                };
                if desc { o.reverse() } else { o }
            });
        }
        ix
    }

    /// The widest line in a column, header included, in characters.
    pub fn col_chars(&self, col: usize) -> usize {
        let head = self.columns[col].name.chars().count() + 2;
        self.rows
            .iter()
            .map(|r| r[col].text.chars().count())
            .fold(head, usize::max)
    }
}

/// Compares text with digit runs by value and letters ignoring case, like `localeCompare` with `numeric`.
// ponytail: no locale collation; accents and non-Latin scripts compare by code point.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let run = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.next_if(char::is_ascii_digit) {
                        s.push(c);
                    }
                    s.trim_start_matches('0').to_owned()
                };
                let (x, y) = (run(&mut a), run(&mut b));
                match x.len().cmp(&y.len()).then_with(|| x.cmp(&y)) {
                    std::cmp::Ordering::Equal => {}
                    o => return o,
                }
            }
            (Some(x), Some(y)) => {
                let (x, y) = (
                    x.to_lowercase().next().unwrap_or(x),
                    y.to_lowercase().next().unwrap_or(y),
                );
                a.next();
                b.next();
                if x != y {
                    return x.cmp(&y);
                }
            }
        }
    }
}
