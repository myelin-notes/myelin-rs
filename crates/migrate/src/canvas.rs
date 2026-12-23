use crate::{
    Cx, What,
    element::{
        Anchor, Element, Fields, Kind, PageKey, PdfAnchor, Pose, TextAnchor, field, id_of,
        number,
    },
    source::{ELEMENTS, STYLE},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use myelin_core::{
    anchor::SharedGap,
    block::Id,
    doc::{CanvasColorMode, CanvasPattern, CanvasStyleEdit, CanvasTile},
};
use std::collections::HashMap;
use yrs::{Any, Array, Map, MapRef, Out, ReadTxn};

const MAX_TILE: f64 = 256.;
const COMMON: [&str; 11] = [
    "type",
    "uuid",
    "zOrder",
    "offsetX",
    "offsetY",
    "scaleX",
    "scaleY",
    "rotation",
    "locked",
    "pageAnchor",
    "makesSpace",
];

pub(crate) fn style(cx: &mut Cx, txn: &impl ReadTxn) {
    let Some(map) = txn.get_map(STYLE) else {
        return;
    };
    let text = |key| map.string(txn, key);
    let mut edits = Vec::new();
    // An unknown name shows the same as no name in Rust: the device's setting.
    let mut named = |key, edit: Option<CanvasStyleEdit>| match edit {
        Some(edit) => edits.push(edit),
        None if map.contains_key(txn, key) => cx.note(None, What::Repaired(key)),
        None => {}
    };
    let pattern = text("pattern").and_then(|v| CanvasPattern::parse(&v));
    named(
        "pattern",
        pattern.map(|v| CanvasStyleEdit::Pattern(Some(v))),
    );
    let mode = |key| text(key).and_then(|v| CanvasColorMode::parse(&v));
    named(
        "backgroundColorMode",
        mode("backgroundColorMode").map(|v| CanvasStyleEdit::BackgroundMode(Some(v))),
    );
    named(
        "patternColorMode",
        mode("patternColorMode").map(|v| CanvasStyleEdit::PatternMode(Some(v))),
    );
    named(
        "backgroundColor",
        text("backgroundColor").map(|v| CanvasStyleEdit::Background(Some(v))),
    );
    named(
        "patternColor",
        text("patternColor").map(|v| CanvasStyleEdit::PatternColor(Some(v))),
    );
    if let Some(image) = map.any(txn, "image") {
        let tile = tile(cx, &image);
        if tile.is_none() && image != Any::Null {
            cx.note(None, What::Repaired("image"));
        }
        // A stored image that is null or broken still hides the device's own.
        edits.push(CanvasStyleEdit::Tile(Some(tile)));
    }
    for edit in edits {
        if !cx.target.edit_canvas_style(edit) {
            cx.note(None, What::Lost("canvas style"));
        }
    }
}

fn tile(cx: &mut Cx, image: &Any) -> Option<CanvasTile> {
    let size = |key| {
        let v = number(field(image, key)?)?;
        // The narrowed value must stay in range too.
        (v > 0. && v <= MAX_TILE && v as f32 > 0.).then_some(v as f32)
    };
    let world_size = [size("width")?, size("height")?];
    let Any::String(src) = field(image, "src")? else {
        return None;
    };
    let bytes = STANDARD
        .decode(src.strip_prefix("data:image/png;base64,")?)
        .ok()
        .filter(|b| !b.is_empty())?;
    let blob = cx.inline(None, bytes).digest.as_str().into();
    Some(CanvasTile { blob, world_size })
}

/// The elements Tauri shows, back to front.
pub(crate) fn elements(cx: &mut Cx, txn: &impl ReadTxn) -> Vec<Element> {
    let Some(array) = txn.get_array(ELEMENTS) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    // Tauri shows the later of two elements with one id.
    let mut later: HashMap<Id, usize> = HashMap::new();
    for (index, value) in array.iter(txn).enumerate() {
        if let Out::YMap(map) = value
            && map.num(txn, "type").and_then(Kind::read).is_some()
            && let Some(uuid) = map.string(txn, "uuid")
        {
            later.insert(id_of(&uuid), index);
        }
    }
    for (index, value) in array.iter(txn).enumerate() {
        let Out::YMap(map) = value else {
            cx.note(None, What::Unreadable("not an element"));
            continue;
        };
        let uuid = map.string(txn, "uuid");
        let id = uuid.as_deref().map(id_of);
        let kind = map.num(txn, "type").and_then(Kind::read);
        let (Some(id), Some(kind)) = (id, kind) else {
            cx.note(id, What::Undecided("unknown element"));
            continue;
        };
        if later.get(&id) != Some(&index) {
            cx.note(id, What::Undecided("repeated id"));
            continue;
        }
        let order = (map.num(txn, "zOrder"))
            .filter(|z| z.is_finite())
            .unwrap_or(index as f64);
        let Some(element) = element(cx, txn, id, kind, map) else {
            continue;
        };
        for (key, value) in element.map.iter(txn) {
            let known = COMMON.contains(&key) || kind.keys().contains(&key);
            if !known && !matches!(value, Out::Any(Any::Null | Any::Undefined)) {
                cx.note(
                    id,
                    What::Undecided(match (kind, key) {
                        // Release 0.2.5 stored one string; later ones ignore it.
                        (Kind::Audio, "transcript") => "old transcript",
                        _ => "unknown field",
                    }),
                );
            }
        }
        let front = !matches!(kind, Kind::Page | Kind::Pdf);
        found.push((front, order, element));
    }
    // Stable, so equal places keep their order in the array.
    found.sort_by(|a, b| (a.0.cmp(&b.0)).then(a.1.total_cmp(&b.1)));
    found.into_iter().map(|(_, _, element)| element).collect()
}

fn element(
    cx: &mut Cx,
    txn: &impl ReadTxn,
    id: Id,
    kind: Kind,
    map: MapRef,
) -> Option<Element> {
    // `null` multiplies as zero in JavaScript, so it hides a scaled element.
    let coordinate = |key, absent| match map.any(txn, key) {
        None | Some(Any::Undefined) => absent,
        Some(Any::Null) => 0.,
        Some(value) => number(&value).unwrap_or(f64::NAN),
    };
    let pose = Pose {
        offset: [coordinate("offsetX", 0.), coordinate("offsetY", 0.)],
        scale: [coordinate("scaleX", 1.), coordinate("scaleY", 1.)],
        angle: coordinate("rotation", 0.),
    };
    if !pose.is_finite() {
        cx.note(id, What::Invisible("position"));
        return None;
    }
    let default_space = kind != Kind::Stroke;
    let stored_space = match map.any(txn, "makesSpace") {
        Some(Any::Bool(on)) => on,
        _ => default_space,
    };
    let makes_space = stored_space && kind != Kind::Flag;
    let anchor = match map.any(txn, "pageAnchor") {
        None | Some(Any::Null | Any::Undefined) => None,
        Some(_) if matches!(kind, Kind::Page | Kind::Pdf) => None,
        Some(value) => {
            let anchor = anchor(&value);
            if anchor.is_none() {
                cx.note(id, What::Repaired("pageAnchor"));
            }
            anchor
        }
    };
    if !matches!(anchor, Some(Anchor::Text(_))) && stored_space != default_space {
        cx.note(id, What::SpaceWithoutText);
    }
    Some(Element {
        id,
        locked: map.is(txn, "locked", true),
        map,
        kind,
        pose,
        makes_space,
        anchor,
    })
}

fn anchor(value: &Any) -> Option<Anchor> {
    let num = |key| field(value, key).and_then(number).filter(|v| v.is_finite());
    let Any::String(frame) = field(value, "frameId")? else {
        return None;
    };
    let frame = id_of(frame);
    let at = [num("x")?, num("y")?];
    if let Some(Any::String(kind)) = field(value, "kind")
        && kind.as_ref() == "pdf"
    {
        let page = match field(value, "page")? {
            Any::String(id) => PageKey::Blank(id.to_string()),
            other => {
                let index = number(other)?;
                (index >= 0. && index.fract() == 0.)
                    .then_some(PageKey::Original(index as usize))?
            }
        };
        return Some(Anchor::Pdf(PdfAnchor {
            frame,
            page,
            at,
            scale: [num("scaleX")?, num("scaleY")?],
        }));
    }
    let shared = field(value, "sharedGap").and_then(|gap| {
        let Any::String(id) = field(gap, "id")? else {
            return None;
        };
        let height = number(field(gap, "height")?)? as f32;
        (height.is_finite() && height >= 0.).then_some(SharedGap {
            id: id_of(id),
            height,
        })
    });
    Some(Anchor::Text(TextAnchor {
        frame,
        position: bytes(field(value, "position")),
        block: bytes(field(value, "blockPosition")),
        space_before: num("spaceBefore").unwrap_or(0.).max(0.),
        offset: at,
        shared,
    }))
}

fn bytes(value: Option<&Any>) -> Option<Vec<u8>> {
    let Any::Array(items) = value? else {
        return None;
    };
    items
        .iter()
        .map(|v| {
            let v = number(v)?;
            (v.fract() == 0. && (0. ..=255.).contains(&v)).then_some(v as u8)
        })
        .collect()
}
