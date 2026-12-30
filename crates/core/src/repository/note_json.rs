//! One note as a JSON file, as Tauri's exports and templates have it.
use std::{collections::BTreeMap, io};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Node, TYPE_DOC, refs};
use crate::doc::Document;

pub const VERSION: u64 = 2;

#[derive(Serialize, Deserialize)]
struct Bytes {
    #[serde(rename = "__bytes__")]
    base64: String,
}

impl Bytes {
    fn new(bytes: &[u8]) -> Self {
        Self {
            base64: STANDARD.encode(bytes),
        }
    }

    fn decode(&self) -> io::Result<Vec<u8>> {
        STANDARD.decode(&self.base64).map_err(invalid)
    }
}

// ponytail: Tauri also writes `contents`, a readable copy that no import reads; add it with the workspace export.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Export<'a> {
    version: u64,
    name: &'a str,
    file_type: &'a str,
    tags: &'a [String],
    created_at: u64,
    modified_at: u64,
    canvas: Bytes,
    media: BTreeMap<String, Bytes>,
}

#[derive(Deserialize)]
struct Import {
    canvas: Bytes,
    #[serde(default)]
    media: Option<BTreeMap<String, Bytes>>,
}

fn invalid(e: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

pub fn write(node: &Node, doc: &Document) -> io::Result<Vec<u8>> {
    let canvas = doc.encode();
    let media = refs(&canvas)?
        .into_iter()
        .filter_map(|id| {
            let bytes = Bytes::new(&doc.blobs.get(&id)?);
            Some((id, bytes))
        })
        .collect();
    let mut json = serde_json::to_vec_pretty(&Export {
        version: VERSION,
        name: &node.name,
        file_type: TYPE_DOC,
        tags: &node.tags,
        created_at: node.created_at,
        modified_at: node.modified_at,
        canvas: Bytes::new(&canvas),
        media,
    })?;
    json.push(b'\n');
    Ok(json)
}

/// The canvas of a version 2 file with its media; `migrate` reads version 1.
pub fn read(note: &Value) -> io::Result<Document> {
    let version = &note["version"];
    if version.as_u64() != Some(VERSION) {
        return Err(invalid(format!("unsupported note version {version}")));
    }
    let note = Import::deserialize(note)?;
    let mut doc = Document::load(&note.canvas.decode()?).map_err(invalid)?;
    for bytes in note.media.unwrap_or_default().values() {
        doc.blobs.insert(bytes.decode()?.into());
    }
    Ok(doc)
}
