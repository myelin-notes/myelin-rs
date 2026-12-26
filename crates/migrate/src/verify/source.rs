//! The legacy elements in Tauri's paint order, read with the Tauri reader's defaults.
use super::contract_reader::id_of as canonical;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Arc};
use yrs::{Any, Array, Map, Out, ReadTxn, types::ToJson};

pub(super) struct Element {
    /// The UUID it has in the result.
    pub id: Option<u128>,
    pub uuid: String,
    pub kind: u8,
    pub fields: HashMap<Arc<str>, Any>,
    pub repeated: bool,
    /// Holds a key that none of Tauri's classes reads.
    pub unknown: bool,
    /// Holds the `transcript` string that Tauri 0.2.5 wrote.
    pub old_transcript: bool,
}

impl Element {
    pub fn any(&self, key: &str) -> Option<&Any> {
        self.fields.get(key)
    }

    pub fn num(&self, key: &str) -> Option<f64> {
        number(self.any(key)?)
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        string(self.any(key)?)
    }

    pub fn is(&self, key: &str) -> bool {
        self.any(key) == Some(&Any::Bool(true))
    }

    /// A transform number: `or` when absent, 0 for null, `None` when Tauri cannot draw with it.
    fn pose_part(&self, key: &str, or: f64) -> Option<f64> {
        match self.any(key) {
            None | Some(Any::Undefined) => Some(or),
            Some(Any::Null) => Some(0.),
            Some(v) => number(v).filter(|v| (*v as f32).is_finite()),
        }
    }

    pub fn pose(&self) -> Option<([f64; 2], [f64; 2], f64)> {
        let (offset, scale, angle) = self.stored_pose()?;
        // Pages are drawn at the size of their scale and never turned.
        Some(if self.kind == 3 {
            (offset, scale.map(|s| s.abs().max(0.001)), 0.)
        } else {
            (offset, scale, angle)
        })
    }

    fn stored_pose(&self) -> Option<([f64; 2], [f64; 2], f64)> {
        Some((
            [
                self.pose_part("offsetX", 0.)?,
                self.pose_part("offsetY", 0.)?,
            ],
            [self.pose_part("scaleX", 1.)?, self.pose_part("scaleY", 1.)?],
            self.pose_part("rotation", 0.)?,
        ))
    }
}

/// The UUID the result gives a stored one: itself, or one derived from a string that is not
/// canonical, marked as version 8.
pub(super) fn id_of(uuid: &str) -> u128 {
    canonical(uuid).unwrap_or_else(|| {
        let hash = Sha256::digest([b"myelin-element:", uuid.as_bytes()].concat());
        let mut bytes: [u8; 16] = std::array::from_fn(|i| hash[i]);
        bytes[6] = bytes[6] & 0x0f | 0x80;
        bytes[8] = bytes[8] & 0x3f | 0x80;
        u128::from_be_bytes(bytes)
    })
}

/// The stored form of a reference by id, derived like an element's when it is not canonical.
pub(super) fn reference(id: &str) -> Option<String> {
    (!id.is_empty()).then(|| super::contract_reader::id_text(id_of(id)))
}

pub(super) fn number(v: &Any) -> Option<f64> {
    match v {
        Any::Number(n) => n.as_f64(),
        _ => None,
    }
}

pub(super) fn string(v: &Any) -> Option<&str> {
    match v {
        Any::String(s) => Some(s),
        _ => None,
    }
}

pub(super) fn get<'a>(v: &'a Any, key: &str) -> Option<&'a Any> {
    match v {
        Any::Map(m) => m.get(key),
        _ => None,
    }
}

pub(super) fn list(v: Option<&Any>) -> &[Any] {
    match v {
        Some(Any::Array(a)) => a,
        _ => &[],
    }
}

pub(super) struct Source {
    pub elements: Vec<Element>,
    pub entries: usize,
    /// Entries Tauri creates no element for.
    pub refused: usize,
}

/// Whether Tauri's class for this element type reads `key`.
fn known(kind: u8, key: &str) -> bool {
    const ALL: &str = "type uuid zOrder offsetX offsetY scaleX scaleY rotation locked pageAnchor \
                       makesSpace";
    let own = match kind {
        0 => "color dashed hasPressure simulatePressure points size stabilization",
        1 => "bold boxHeight boxWidth color fontFamily fontSize italic richText text",
        2 => "cropH cropW cropX cropY imageData naturalHeight naturalWidth sourceUrl",
        3 => {
            "contentFormat displayName lineSpacing pageHeight pageLayout pageMargin pagePreset \
             pageWidth showPageNumbers"
        }
        4 => "fileName pageLayout pageOrder pageOrderCustom pageSizes pdfData pdfText",
        5 => "color dashed filled geom shapeType size",
        6 => "latex",
        7 => {
            "audioData creatorPeerId duration fileName mimeType transcribingPeerId \
             transcriptSegments"
        }
        8 => "autoSize blockId detached frameUuid height savedOutput width",
        9 => "flagTypeId label",
        _ => "autoSize height html state width",
    };
    (ALL.split_whitespace().chain(own.split_whitespace())).any(|k| k == key)
}

pub(super) fn read(txn: &impl ReadTxn) -> Source {
    let mut out = Source {
        elements: Vec::new(),
        entries: 0,
        refused: 0,
    };
    let Some(array) = txn.get_array("elements") else {
        return out;
    };
    let mut keyed = Vec::new();
    for (index, value) in array.iter(txn).enumerate() {
        out.entries += 1;
        let Out::YMap(map) = value else {
            out.refused += 1;
            continue;
        };
        let fields: HashMap<Arc<str>, Any> = map
            .iter(txn)
            .filter_map(|(k, v)| match v {
                Out::Any(v) => Some((Arc::from(k), v)),
                // Early strokes kept their points in a shared array.
                Out::YArray(a) if k == "points" => Some((Arc::from(k), a.to_json(txn))),
                _ => None,
            })
            .collect();
        let kind = fields.get("type").and_then(number);
        let kind = kind.filter(|k| k.fract() == 0. && (0. ..=10.).contains(k));
        let uuid = fields.get("uuid").and_then(string).map(str::to_owned);
        let (Some(kind), Some(uuid)) = (kind, uuid) else {
            out.refused += 1;
            continue;
        };
        // Keys holding shared types are not among `fields`.
        let old_transcript =
            kind == 7. && matches!(fields.get("transcript"), Some(Any::String(_)));
        let unknown = map
            .keys(txn)
            .any(|k| !known(kind as u8, k) && !(old_transcript && k == "transcript"));
        let z = fields.get("zOrder").and_then(number);
        let z = z.filter(|z| z.is_finite()).unwrap_or(index as f64);
        let front = kind != 3. && kind != 4.;
        keyed.push((
            (front, z, index),
            Element {
                id: Some(id_of(&uuid)),
                uuid,
                kind: kind as u8,
                fields,
                repeated: false,
                unknown,
                old_transcript,
            },
        ));
    }
    // Tauri shows the later element of a repeated UUID.
    let last: HashMap<String, usize> = keyed
        .iter()
        .map(|((_, _, i), e)| (e.uuid.clone(), *i))
        .collect();
    let repeated: std::collections::HashSet<String> = keyed
        .iter()
        .filter(|((_, _, i), e)| last[&e.uuid] != *i)
        .map(|(_, e)| e.uuid.clone())
        .collect();
    keyed.retain(|((_, _, i), e)| last[&e.uuid] == *i);
    keyed.sort_by(|(a, _), (b, _)| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    out.elements = keyed
        .into_iter()
        .map(|(_, mut e)| {
            e.repeated = repeated.contains(&e.uuid);
            e
        })
        .collect();
    out
}
