use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::node::{Kind, Node};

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
        Kind::Code { lang } => canonicalize(lang),
        _ => None,
    }
}

/// Org-mode style: the bodies of every same-language code node up to and including `target`, in order.
pub fn concat(nodes: &[Node], target: usize) -> Option<(Lang, String)> {
    let lang = code_lang(nodes.get(target)?)?;
    let bodies: Vec<&str> = nodes[..=target].iter().filter(|n| code_lang(n) == Some(lang)).map(|n| n.text.as_str()).collect();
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
    Line { stream: Stream, text: String },
    Display { data: Map<String, Value>, metadata: Map<String, Value> },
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
const RICH_MIMES: [&str; 5] = [TABLE_MIME, "text/html", "image/png", "image/jpeg", "image/svg+xml"];

/// The richest MIME type a display renders as, or `None` when it renders as plain text.
pub fn rich_mime(item: &RunItem) -> Option<&'static str> {
    let RunItem::Display { data, .. } = item else { return None };
    RICH_MIMES.into_iter().find(|m| data.get(*m).is_some_and(|v| !v.is_null()))
}

/// Drops the MIME representations that are never rendered, which can be megabytes each.
pub fn trim_for_storage(item: &RunItem) -> RunItem {
    let RunItem::Display { data, metadata } = item else { return item.clone() };
    let mime = rich_mime(item).unwrap_or("text/plain");
    RunItem::Display {
        data: Map::from_iter([(mime.to_owned(), data.get(mime).cloned().unwrap_or(Value::Null))]),
        metadata: metadata.get(mime).map(|v| Map::from_iter([(mime.to_owned(), v.clone())])).unwrap_or_default(),
    }
}

/// A display line's `{data, metadata}` bundle; `None` when it isn't one.
pub fn parse_display(bundle: &str) -> Option<RunItem> {
    let Value::Object(mut b) = serde_json::from_str(bundle).ok()? else { return None };
    let Some(Value::Object(data)) = b.remove("data") else { return None };
    let metadata = match b.remove("metadata") {
        Some(Value::Object(m)) => m,
        None | Some(Value::Null) => Map::new(),
        _ => return None,
    };
    Some(RunItem::Display { data, metadata })
}
