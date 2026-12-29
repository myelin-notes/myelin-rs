//! A version 1 note JSON file, as the Tauri document it was exported from.
use crate::{
    Legacy, Media, convert,
    source::{ELEMENTS, FRAGMENT, STYLE},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use myelin_core::doc::Document;
use serde_json::Value;
use yrs::{
    Any, Array, Doc, Map, MapPrelim, OffsetKind, Options, ReadTxn, StateVector, Text, Transact,
    TransactionMut, WriteTxn, Xml, XmlElementPrelim, XmlFragment, XmlTextPrelim, types::Attrs,
};

const PAGE_FRAME: u64 = 3;
const MAX_TILE: f64 = 256.;
/// Formulas nest deeper than a worker thread's stack holds.
const STACK_BYTES: usize = 64 << 20;

fn any(value: &Value) -> Result<Any, String> {
    Ok(match value {
        Value::Null => Any::Null,
        Value::Bool(v) => Any::from(*v),
        Value::Number(v) => Any::from(v.as_f64().unwrap_or(f64::NAN)),
        Value::String(v) => Any::from(v.as_str()),
        Value::Array(v) => Any::Array(v.iter().map(any).collect::<Result<_, _>>()?),
        Value::Object(v) => match v.get("__bytes__") {
            Some(Value::String(bytes)) => {
                Any::Buffer(STANDARD.decode(bytes).map_err(|e| e.to_string())?.into())
            }
            _ => Any::Map(std::sync::Arc::new(
                v.iter()
                    .map(|(k, v)| Ok((k.clone(), any(v)?)))
                    .collect::<Result<_, String>>()?,
            )),
        },
    })
}

/// What Tauri reads of a style in a file: the rest is dropped, not repaired.
fn style_field(key: &str, value: &Value) -> bool {
    match key {
        "pattern"
        | "backgroundColorMode"
        | "backgroundColor"
        | "patternColorMode"
        | "patternColor" => value.is_string(),
        "image" => {
            let png = value["src"].as_str().is_some_and(|src| {
                src.strip_prefix("data:image/png;base64,")
                    .is_some_and(|b| STANDARD.decode(b).is_ok_and(|b| !b.is_empty()))
            });
            let sized =
                |key: &str| value[key].as_f64().is_some_and(|v| v > 0. && v <= MAX_TILE);
            value.is_null() || (png && sized("width") && sized("height"))
        }
        _ => false,
    }
}

fn push(txn: &mut TransactionMut, into: &impl XmlFragment, node: &Value) -> Result<(), String> {
    let name = node["type"].as_str().ok_or("a page node has no type")?;
    let element = into.push_back(txn, XmlElementPrelim::empty(name));
    for (key, value) in node["attrs"].as_object().into_iter().flatten() {
        if !value.is_null() {
            element.insert_attribute(txn, key.as_str(), any(value)?);
        }
    }
    let mut text = None;
    for child in node["content"].as_array().into_iter().flatten() {
        let Some(run) = child["text"].as_str() else {
            text = None;
            push(txn, &element, child)?;
            continue;
        };
        let text = text.get_or_insert_with(|| element.push_back(txn, XmlTextPrelim::new("")));
        let mut marks = Attrs::new();
        for mark in child["marks"].as_array().into_iter().flatten() {
            let name = mark["type"].as_str().ok_or("a mark has no type")?;
            let attrs = match &mark["attrs"] {
                Value::Null => Any::Map(Default::default()),
                attrs => any(attrs)?,
            };
            marks.insert(name.into(), attrs);
        }
        let end = text.len(txn);
        text.insert_with_attributes(txn, end, run, marks);
    }
    Ok(())
}

fn legacy(note: &Value) -> Result<Vec<u8>, String> {
    let elements = note["elements"].as_array().ok_or("malformed note")?;
    let doc = Doc::with_options(Options {
        offset_kind: OffsetKind::Utf16,
        ..Options::default()
    });
    let mut txn = doc.transact_mut();
    let list = txn.get_or_insert_array(ELEMENTS);
    let style = txn.get_or_insert_map(STYLE);
    for (key, value) in note["canvasStyle"].as_object().into_iter().flatten() {
        if style_field(key, value) {
            style.insert(&mut txn, key.as_str(), any(value)?);
        }
    }
    for element in elements {
        let (Some(kind), Some(uuid)) = (element["type"].as_u64(), element["uuid"].as_str())
        else {
            continue;
        };
        let fields = element.as_object().into_iter().flatten();
        let fields = fields
            .filter(|(key, _)| *key != "content")
            .map(|(key, value)| Ok((key.as_str(), any(value)?)))
            .collect::<Result<Vec<_>, String>>()?;
        list.push_back(&mut txn, MapPrelim::from_iter(fields));
        if kind == PAGE_FRAME && element["content"].is_object() {
            let page = txn.get_or_insert_xml_fragment(format!("{FRAGMENT}{uuid}"));
            for block in element["content"]["content"]
                .as_array()
                .into_iter()
                .flatten()
            {
                push(&mut txn, &page, block)?;
            }
        }
    }
    Ok(txn.encode_state_as_update_v1(&StateVector::default()))
}

/// Converts an exported note from before version 1 of the canvas, with the media it holds.
pub fn from_json(note: &Value, media: &(dyn Media + Sync)) -> Result<Document, String> {
    if note["version"].as_u64() != Some(1) {
        return Err(format!("unsupported note version {}", note["version"]));
    }
    let bytes = legacy(note)?;
    let work = || {
        let legacy = Legacy::open(Some(&bytes), &[] as &[&[u8]])
            .map_err(|e| format!("could not read the note: {e:?}"))?;
        let done = convert(&legacy, media)
            .map_err(|e| format!("could not convert the note: {e:?}"))?;
        let mut doc = Document::load(&done.bytes).map_err(|e| e.to_string())?;
        for (_, bytes) in done.media {
            doc.blobs.insert(bytes.into());
        }
        for used in done.report.media {
            if doc.blobs.get(&used.digest).is_none()
                && let Ok(Some(bytes)) = media.read(&used.digest)
            {
                doc.blobs.insert(bytes.into());
            }
        }
        Ok(doc)
    };
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(STACK_BYTES)
            .spawn_scoped(scope, work)
            .map_err(|e| e.to_string())?
            .join()
            .map_err(|_| "the conversion failed".to_owned())?
    })
}
