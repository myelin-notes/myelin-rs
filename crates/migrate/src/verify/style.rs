use super::{Check, contract_reader::Canvas, media, source};
use std::collections::HashSet;
use yrs::{Any, Map, Out, ReadTxn};

pub(super) fn tile_source(txn: &impl ReadTxn) -> Option<Any> {
    match txn.get_map("canvasStyle")?.get(txn, "image")? {
        Out::Any(v) => Some(v),
        _ => None,
    }
}

/// The tile's image bytes and size, when Tauri would draw it.
pub(super) fn tile(value: &Any) -> Option<(Vec<u8>, [f64; 2])> {
    let src = source::get(value, "src").and_then(source::string)?;
    let size = ["width", "height"].map(|k| source::get(value, k).and_then(source::number));
    let [Some(w), Some(h)] = size else {
        return None;
    };
    let fits = |v: f64| v > 0. && v <= 256.;
    let bytes = media::data_url(src)?;
    (src.starts_with("data:image/png") && fits(w) && fits(h)).then_some((bytes, [w, h]))
}

/// `noted` holds the keys of the canvas style repairs.
pub(super) fn compare(
    check: &mut Check,
    txn: &impl ReadTxn,
    canvas: &Canvas,
    noted: &HashSet<&str>,
) {
    const KEYS: [(&str, &str); 6] = [
        ("pattern", "pattern"),
        ("backgroundColorMode", "backgroundMode"),
        ("backgroundColor", "background"),
        ("patternColorMode", "patternMode"),
        ("patternColor", "patternColor"),
        ("image", "tile"),
    ];
    let source = txn.get_map("canvasStyle");
    let mut expected = 0;
    for (from, to) in KEYS {
        let value = match source.as_ref().and_then(|m| m.get(txn, from)) {
            Some(Out::Any(v)) => v,
            _ => {
                check.eq(None, "canvas style added", !canvas.style.contains_key(to));
                continue;
            }
        };
        let got = canvas.style.get(to);
        expected += usize::from(got.is_some());
        if from == "image" {
            match (tile(&value), got) {
                (Some((bytes, size)), Some(Any::Array(a))) if a.len() == 3 => {
                    let digest = super::contract_reader::digest(&a[0]);
                    let got = [1, 2].map(|i| source::number(&a[i]));
                    check.eq(None, "tile image", digest == Some(media::hex(&bytes)));
                    let same = (0..2).all(|i| got[i] == Some(size[i]));
                    check.eq(None, "tile size", same);
                }
                (None, Some(Any::Null)) => check.eq(None, "tile", true),
                _ => check.eq(None, "tile", false),
            }
            continue;
        }
        let Some(text) = source::string(&value) else {
            check.unavailable(None, "canvas style", "value of another type");
            continue;
        };
        let listed: &[&str] = match from {
            "pattern" => &["grid", "dots", "lines", "blank", "image"],
            "backgroundColorMode" | "patternColorMode" => &["theme", "custom"],
            _ => &[],
        };
        if !listed.is_empty() && !listed.contains(&text) {
            // An unknown name shows as no name does.
            if got.is_none() && noted.contains(from) {
                check.approved(None, "canvas style");
            } else {
                check.eq(None, "canvas style", false);
            }
        } else {
            check.eq(None, "canvas style", got == Some(&value));
        }
    }
    check.eq(None, "canvas style added", canvas.style.len() <= expected);
}
