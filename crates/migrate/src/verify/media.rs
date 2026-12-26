use super::{
    Check, Class,
    source::{Element, list},
};
use crate::{Converted, Media};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};
use yrs::Any;

pub(super) fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn data_url(src: &str) -> Option<Vec<u8>> {
    let (head, body) = src.strip_prefix("data:")?.split_once(',')?;
    head.ends_with(";base64").then_some(())?;
    base64::engine::general_purpose::STANDARD.decode(body).ok()
}

/// A binary value of the legacy document: its digest, and whether the bytes were in the document.
pub(super) fn source_blob(value: &[u8]) -> (String, bool) {
    let reference = value
        .strip_prefix(b"\0myelin-media:")
        .and_then(|h| std::str::from_utf8(h).ok())
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b"0123456789abcdef".contains(&b)));
    match reference {
        Some(digest) => (digest.to_owned(), false),
        None => (hex(value), true),
    }
}

/// Tauri draws the decoded picture, so its own size counts where the stored one differs.
pub(super) fn image_size(e: &mut Element, media: &dyn Media) {
    let Some(Any::Buffer(value)) = e.any("imageData") else {
        return;
    };
    let Some([w, h]) = held(value, media).and_then(|b| upright(&b)) else {
        return;
    };
    for (key, side) in [("naturalWidth", w), ("naturalHeight", h)] {
        e.fields.insert(key.into(), Any::from(f64::from(side)));
    }
}

/// The bytes a binary value stands for, if they are there and intact.
fn held(value: &[u8], media: &dyn Media) -> Option<Vec<u8>> {
    let (digest, inline) = source_blob(value);
    if inline {
        return Some(value.to_vec());
    }
    let bytes = media.read(&digest).ok()??;
    (hex(&bytes) == digest).then_some(bytes)
}

/// Pixel size once the EXIF orientation is applied. Orientations 5 to 8 swap the sides.
fn upright(bytes: &[u8]) -> Option<[u32; 2]> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut decoder = reader.with_guessed_format().ok()?.into_decoder().ok()?;
        let (w, h) = image::ImageDecoder::dimensions(&decoder);
        let turned = image::ImageDecoder::orientation(&mut decoder)
            .ok()?
            .to_exif()
            >= 5;
        (w > 0 && h > 0).then_some(if turned { [h, w] } else { [w, h] })
    }))
    .ok()?
}

/// Stands in for stored page sizes that are missing or do not fit the file.
pub(super) const FROM_FILE: &str = "sizes from the file";

/// Tauri measures the file again when the sizes it saved are not one for each page.
pub(super) fn pdf_sizes(e: &mut Element, media: &dyn Media) {
    let Some(Any::Buffer(value)) = e.any("pdfData") else {
        return;
    };
    let Some(bytes) = held(value, media) else {
        return;
    };
    let Ok(pdf) = hayro::hayro_syntax::Pdf::new(Arc::new(bytes)) else {
        return;
    };
    let side = |v: f64| Any::from(v);
    let sizes: Vec<Any> = (pdf.pages().iter())
        .map(|page| {
            let (w, h) = page.render_dimensions();
            let unit: Option<f64> = page.raw().get(b"UserUnit".as_slice());
            let unit = unit.filter(|u| *u > 0.).unwrap_or(1.);
            (f64::from(w) * unit, f64::from(h) * unit)
        })
        .map(|(w, h)| {
            Any::Map(Arc::new(
                [("w".into(), side(w)), ("h".into(), side(h))].into(),
            ))
        })
        .collect();
    let stored = list(e.any("pageSizes"));
    let placeholder = stored.len() == 1 && super::geometry::is_placeholder(&stored[0]);
    if stored.len() != sizes.len() || placeholder {
        e.fields
            .insert("pageSizes".into(), Any::Array(sizes.into()));
        e.fields.insert(FROM_FILE.into(), Any::Bool(true));
    }
}

#[derive(Default)]
pub(super) struct Used {
    /// What the source holds: digest to whether it is inline.
    pub source: BTreeMap<String, bool>,
    /// What the result refers to, with the element.
    pub target: Vec<(Option<u128>, String)>,
}

pub(super) fn compare(
    check: &mut Check,
    used: &Used,
    converted: &Converted,
    media: &dyn Media,
) {
    let mut own = HashMap::new();
    for (digest, bytes) in &converted.media {
        check.eq(None, "media digest", hex(bytes) == *digest);
        check.eq(None, "media added", used.source.contains_key(digest));
        own.insert(digest.as_str(), hex(bytes) == *digest);
    }
    let mut seen = HashMap::new();
    for (who, digest) in &used.target {
        let Some(&inline) = used.source.get(digest) else {
            check.eq(*who, "media reference", false);
            continue;
        };
        let held = *seen.entry(digest.as_str()).or_insert_with(|| {
            own.get(digest.as_str()) == Some(&true)
                || matches!(media.read(digest), Ok(Some(b)) if hex(&b) == *digest)
        });
        if held {
            check.0.exact += 1;
        } else if inline {
            check.eq(*who, "media bytes", false);
        } else {
            check.push(*who, "media content", Class::Unavailable("missing media"));
        }
    }
}
