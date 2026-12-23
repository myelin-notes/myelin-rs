use crate::{
    Cx, What,
    element::{Element, Fields, field, number},
};
use myelin_core::{
    block::{BlockKind, Id},
    doc::{ImportBlock, TextFace},
    node::{Marks, push_run},
    transform::Transform,
};
use yrs::{Any, ReadTxn};

/// The colour Tauri gives a text box. It is kept literally; whether it should follow the theme
/// like the ink colour is undecided.
const DEFAULT_COLOR: &str = "#1a1a1a";
const DEFAULT_SIZE: f32 = 24.;
const LINE_HEIGHT: f32 = 1.3;
const DEFAULT_BOX: [f32; 2] = [200., 80.];

pub(crate) fn convert(cx: &mut Cx, txn: &impl ReadTxn, e: &Element) -> Option<ImportBlock> {
    let map = &e.map;
    let positive = |cx: &mut Cx, key, default: f32| match map.num(txn, key) {
        Some(v) if (v as f32).is_finite() && v as f32 > 0. => v as f32,
        _ => {
            if map.any(txn, key).is_some() {
                cx.note(e.id, What::Repaired(key));
            }
            default
        }
    };
    let box_width = positive(cx, "boxWidth", DEFAULT_BOX[0]);
    // A OneNote import stores 0 and leaves the height to the text.
    let measured = map.num(txn, "boxHeight") == Some(0.);
    let box_height = if measured {
        0.
    } else {
        positive(cx, "boxHeight", DEFAULT_BOX[1])
    };
    let size = positive(cx, "fontSize", DEFAULT_SIZE);
    // A box's scale widens what it wraps at; its letters keep their size and are never mirrored.
    let scale = e
        .pose
        .scale
        .map(|s| if s == 0. { 1. } else { s.abs() as f32 });
    let [x, y] = e.pose.offset.map(|v| v as f32);
    let mut rect = [x, y, box_width * scale[0], box_height * scale[1]];
    if !rect.iter().all(|v| v.is_finite()) {
        cx.note(e.id, What::Invisible("size"));
        return None;
    }

    let color = map.string(txn, "color");
    if color.is_none() && map.any(txn, "color").is_some() {
        cx.note(e.id, What::Repaired("color"));
    }
    let color = color.as_deref().unwrap_or(DEFAULT_COLOR);
    let color = crate::ink::css_opaque(cx, e.id, color).unwrap_or(0);

    let stored = map.string(txn, "text");
    if stored.is_none() && map.any(txn, "text").is_some() {
        cx.note(e.id, What::Repaired("text"));
    }
    let mut text = stored.unwrap_or_default();
    let mut runs = Vec::new();
    if let Some(rich) = map.any(txn, "richText") {
        match parse(&rich) {
            Some(parts) => {
                text = parts.iter().map(|p| p.0).collect();
                for (part, attrs) in parts {
                    let marks = attrs.map_or_else(Marks::default, |a| marks(cx, e.id, a));
                    push_run(&mut runs, part.len(), marks);
                }
                if runs.iter().all(|r| r.1 == Marks::default()) {
                    runs.clear();
                }
            }
            None => cx.note(e.id, What::Repaired("richText")),
        }
    }

    if measured {
        // Without its wrapped lines, which the editor adds when it lays the box out.
        rect[3] = text.split('\n').count() as f32 * size * LINE_HEIGHT;
    }
    let kind = BlockKind::Text {
        text,
        size,
        color: color.into(),
    };
    let mut block = ImportBlock::new(rect, kind);
    block.face = TextFace {
        family: map
            .string(txn, "fontFamily")
            .filter(|f| !f.is_empty() && f != "sans-serif")
            .map(Into::into),
        bold: map.is(txn, "bold", true),
        italic: map.is(txn, "italic", true),
    };
    block.runs = runs;
    block.transform = Transform::new([0.; 2], [1.; 2], e.pose.angle as f32)?;
    Some(block)
}

/// The text of a `richText` document with each part's style; `None` where Tauri rejects it and
/// shows the plain `text` instead.
fn parse(doc: &Any) -> Option<Vec<(&str, Option<&Any>)>> {
    fn string<'a>(value: &'a Any, key: &str) -> Option<&'a str> {
        match field(value, key)? {
            Any::String(s) => Some(s),
            _ => None,
        }
    }
    if string(doc, "type")? != "doc" {
        return None;
    }
    let content = match field(doc, "content") {
        None | Some(Any::Null) => return Some(Vec::new()),
        Some(Any::Array(content)) => content,
        Some(_) => return None,
    };
    content
        .iter()
        .map(|node| {
            let style = match field(node, "marks") {
                None | Some(Any::Null) => None,
                Some(Any::Array(marks)) => {
                    let known = |m| string(m, "type") == Some("textStyle");
                    if !marks.iter().all(known) {
                        return None;
                    }
                    marks.last().and_then(|m| field(m, "attrs"))
                }
                Some(_) => return None,
            };
            match string(node, "type")? {
                "hardBreak" => Some(("\n", style)),
                "text" => Some((string(node, "text").filter(|s| !s.is_empty())?, style)),
                _ => None,
            }
        })
        .collect()
}

fn marks(cx: &mut Cx, element: Id, attrs: &Any) -> Marks {
    let string = |key| match field(attrs, key) {
        Some(Any::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    };
    let flag = |key| match field(attrs, key) {
        Some(Any::Bool(on)) => Some(*on),
        _ => None,
    };
    let (bold, italic) = (flag("bold"), flag("italic"));
    let color = string("color").and_then(|c| crate::ink::css_opaque(cx, element, &c));
    let size = field(attrs, "fontSize").and_then(number).and_then(|v| {
        if !(v > 0. && v.is_finite()) {
            cx.note(element, What::Repaired("fontSize"));
            return None;
        }
        let whole = v.round().clamp(1., f64::from(u16::MAX));
        if whole != v {
            cx.note(element, What::FontSize);
        }
        Some(whole as u16)
    });
    Marks {
        bold: bold == Some(true),
        italic: italic == Some(true),
        unbold: bold == Some(false),
        unitalic: italic == Some(false),
        ..Marks::default()
    }
    .with(|e| {
        e.color = color;
        e.size = size;
        e.family = string("fontFamily");
    })
}
