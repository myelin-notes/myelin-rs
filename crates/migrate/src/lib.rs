//! Converts a Tauri canvas document to canvas version 1. See docs/canvas-migration.md.
mod canvas;
mod element;
mod ink;
mod json;
mod media;
mod objects;
pub mod output;
mod page;
mod pdf;
mod report;
pub mod repository;
mod source;
mod text;
mod verify;

pub use json::from_json;
pub use media::{Media, MediaState, MediaUse};
pub use report::{Category, Note, Report, What};
pub use source::{Legacy, Refused, Revision};
pub use verify::{Class, Finding, Verdict, verify};

use element::{Anchor, Element, Kind};
use myelin_core::{
    block::Id,
    doc::{Document, Import, ImportBlock, ImportBody, ImportError, ImportPlace},
};
use std::collections::HashMap;
use yrs::ReadTxn;

pub struct Converted {
    /// A version 1 snapshot.
    pub bytes: Vec<u8>,
    /// Content the legacy document held inline and version 1 refers to, by SHA-256.
    pub media: Vec<(String, Vec<u8>)>,
    pub report: Report,
}

/// What the element converters read and fill.
struct Cx<'a> {
    target: Document,
    colors: HashMap<[u8; 4], u8>,
    source: &'a dyn Media,
    media: HashMap<String, Vec<u8>>,
    report: Report,
}

impl Cx<'_> {
    fn note(&mut self, element: impl Into<Option<Id>>, what: What) {
        self.report.notes.push(Note {
            element: element.into(),
            what,
        });
    }

    fn color(&mut self, rgba: [u8; 4]) -> u8 {
        if let Some(&slot) = self.colors.get(&rgba) {
            return slot;
        }
        let slot = self.target.import_colors(&[rgba])[0];
        if !self.target.colors().contains(&(slot, rgba)) {
            self.note(None, What::NearestColor);
        }
        self.colors.insert(rgba, slot);
        slot
    }
}

impl Cx<'_> {
    fn refused(&mut self, errors: Vec<ImportError>) {
        for error in errors {
            let (id, why) = match error {
                ImportError::Layer => (None, "layer"),
                ImportError::Repeated(id) => (Some(id), "repeated id"),
                ImportError::Frame(id) => (Some(id), "frame"),
                ImportError::Anchor(id) => (Some(id), "anchor"),
                ImportError::Geometry(id) => (Some(id), "geometry"),
                ImportError::Content(id) => (Some(id), "content"),
            };
            self.note(id, What::Lost(why));
        }
    }
}

/// Where elements can hang, by the frame's id.
enum Frame {
    Page(page::Places),
    Pdf(pdf::Pages),
}

pub fn convert(legacy: &Legacy, media: &dyn Media) -> Result<Converted, ImportError> {
    let mut target = Document::new();
    let layer = target.add_layer();
    let mut cx = Cx {
        target,
        colors: HashMap::new(),
        source: media,
        media: HashMap::new(),
        report: Report::default(),
    };
    let txn = &legacy.read();
    canvas::style(&mut cx, txn);
    let elements = canvas::elements(&mut cx, txn);
    let (frames, rest): (Vec<_>, Vec<_>) =
        (elements.into_iter()).partition(|e| matches!(e.kind, Kind::Page | Kind::Pdf));
    // Tauri clears such text when it saves, and shows it nowhere.
    let owned = |name: &str| {
        let mut pages = frames.iter().filter(|e| e.kind == Kind::Page);
        pages.any(|e| {
            use element::Fields;
            e.map.string(txn, "uuid").as_deref() == Some(name)
        })
    };
    for (name, _) in txn.root_refs() {
        if let Some(name) = name.strip_prefix(source::FRAGMENT)
            && !owned(name)
            && txn
                .get_xml_fragment(format!("{}{name}", source::FRAGMENT).as_str())
                .is_some_and(|f| yrs::XmlFragment::len(&f, txn) > 0)
        {
            cx.note(None, What::Invisible("text without a page"));
        }
    }
    let mut places = HashMap::new();
    let mut locked = Vec::new();
    let mut items = Vec::new();
    let mut pdfs = Vec::new();
    for e in &frames {
        let block = if e.kind == Kind::Page {
            page::convert(&mut cx, txn, e).map(|(block, found)| {
                places.insert(e.id, Frame::Page(found));
                block
            })
        } else {
            pdf::convert(&mut cx, txn, e).map(|(block, plan)| {
                pdfs.push((e.id, plan));
                block
            })
        };
        let Some(block) = block else { continue };
        items.push(canvas_item(e.id, block));
        locked.extend(e.locked.then_some(e.id));
    }
    let refused = cx.target.import(layer, std::mem::take(&mut items))?;
    cx.refused(refused);
    for (id, plan) in pdfs {
        let pages = plan.arrange(&mut cx, id);
        places.insert(id, Frame::Pdf(pages));
    }
    let mut recordings = Vec::new();
    for mut e in rest {
        let place = place(&mut cx, txn, &places, &mut e);
        let body = match e.kind {
            Kind::Stroke => ink::stroke(&mut cx, txn, &e).map(ImportBody::Stroke),
            Kind::Audio => objects::audio(&mut cx, txn, &e).map(|(block, recording)| {
                recordings.push((e.id, recording));
                ImportBody::Block(Box::new(block))
            }),
            _ => object(&mut cx, txn, &e).map(|block| ImportBody::Block(Box::new(block))),
        };
        let Some(body) = body else { continue };
        locked.extend(e.locked.then_some(e.id));
        items.push(Import {
            id: e.id,
            place,
            body,
        });
    }
    let refused = cx.target.import(layer, items)?;
    cx.refused(refused);
    for (id, recording) in recordings {
        recording.write(&mut cx, id);
    }
    cx.target.import_locks(layer, &locked)?;
    cx.report.elements = legacy.count();
    let bytes = cx.target.encode();
    let mut media: Vec<_> = cx.media.into_iter().collect();
    media.sort_unstable();
    Ok(Converted {
        bytes,
        media,
        report: cx.report,
    })
}

fn canvas_item(id: Id, block: ImportBlock) -> Import {
    Import {
        id,
        place: ImportPlace::Canvas,
        body: ImportBody::Block(Box::new(block)),
    }
}

fn object(cx: &mut Cx, txn: &impl ReadTxn, e: &Element) -> Option<ImportBlock> {
    match e.kind {
        Kind::Text => text::convert(cx, txn, e),
        Kind::Image => objects::image(cx, txn, e),
        Kind::Shape => ink::shape(cx, txn, e),
        Kind::Latex => objects::latex(cx, txn, e),
        Kind::Output => objects::output(cx, txn, e),
        Kind::Flag => objects::flag(cx, txn, e),
        Kind::Widget => objects::widget(cx, txn, e),
        Kind::Stroke | Kind::Page | Kind::Pdf | Kind::Audio => unreachable!(),
    }
}

/// Where `e` hangs. An element on a PDF page is given the pose it shows at, because its own is
/// only a stale fallback.
fn place(
    cx: &mut Cx,
    txn: &impl ReadTxn,
    frames: &HashMap<Id, Frame>,
    e: &mut Element,
) -> ImportPlace {
    let Some(anchor) = e.anchor.take() else {
        return ImportPlace::Canvas;
    };
    match (&anchor, frames.get(&anchor.frame())) {
        (Anchor::Text(anchor), Some(Frame::Page(places))) => {
            let at = places.resolve(cx, txn, e.id, anchor, e.makes_space);
            ImportPlace::Text {
                page: anchor.frame,
                at,
                from: e.pose.offset.map(|v| v as f32),
                offset: anchor.offset.map(|v| v as f32),
                space_before: anchor.space_before as f32,
                makes_space: e.makes_space,
                shared: anchor.shared.filter(|_| e.makes_space),
            }
        }
        (Anchor::Pdf(anchor), Some(Frame::Pdf(pages))) => match pages.find(&anchor.page) {
            Some(page) => {
                e.pose.offset =
                    std::array::from_fn(|i| page.origin[i] + anchor.at[i] * page.scale[i]);
                e.pose.scale = std::array::from_fn(|i| anchor.scale[i] * page.scale[i]);
                ImportPlace::Pdf {
                    frame: anchor.frame,
                    page: page.id,
                }
            }
            None => {
                cx.note(e.id, What::AnchorTargetGone);
                ImportPlace::Canvas
            }
        },
        _ => {
            cx.note(e.id, What::AnchorTargetGone);
            ImportPlace::Canvas
        }
    }
}
