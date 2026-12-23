use crate::{
    Cx, What,
    element::{Element, Fields, PageKey, field, number},
};
use hayro::hayro_syntax::Pdf;
use myelin_core::{
    block::{BlockKind, Id},
    doc::ImportBlock,
    transform::Transform,
};
use std::{
    collections::{HashMap, HashSet},
    panic::catch_unwind,
    sync::Arc,
};
use yrs::{Any, ReadTxn};

const GAP: f64 = 40.;
const DEFAULT_SIZE: [f64; 2] = [680., 880.];

enum Entry {
    Original(usize),
    Blank { id: Option<String>, size: [f64; 2] },
}

/// What is left to do once the PDF is in the document.
pub(crate) struct Plan {
    sizes: Vec<[f64; 2]>,
    order: Vec<Entry>,
    horizontal: bool,
    file_name: Option<String>,
    texts: Vec<String>,
    offset: [f64; 2],
    scale: [f64; 2],
}

/// A page as shown: `world = origin + scale · (Tauri page units)`.
pub(crate) struct Page {
    pub id: Id,
    pub origin: [f64; 2],
    pub scale: [f64; 2],
}

pub(crate) struct Pages(HashMap<PageKey, Page>);

impl Pages {
    pub fn find(&self, key: &PageKey) -> Option<&Page> {
        self.0.get(key)
    }
}

impl Plan {
    fn size(&self, entry: &Entry) -> [f64; 2] {
        match entry {
            Entry::Original(i) => self.sizes[*i],
            Entry::Blank { size, .. } => *size,
        }
    }

    /// Each shown page's top-left in layout units, and the layout's height.
    fn layout(&self) -> (Vec<[f64; 2]>, f64) {
        let main = usize::from(!self.horizontal);
        let cross = 1 - main;
        let mut total = [0.; 2];
        let mut at = Vec::with_capacity(self.order.len());
        for (i, entry) in self.order.iter().enumerate() {
            let size = self.size(entry);
            if i > 0 {
                total[main] += GAP;
            }
            let mut origin = [0.; 2];
            origin[main] = total[main];
            at.push(origin);
            total[main] += size[main];
            total[cross] = f64::max(total[cross], size[cross]);
        }
        for (origin, entry) in at.iter_mut().zip(&self.order) {
            origin[cross] = (total[cross] - self.size(entry)[cross]) / 2.;
        }
        (at, total[1])
    }

    pub fn arrange(self, cx: &mut Cx, id: Id) -> Pages {
        let originals: Vec<Id> = (cx.target.pdf_original_pages(id).unwrap_or_default())
            .iter()
            .map(|page| page.id)
            .collect();
        if originals.len() != self.sizes.len() {
            cx.note(id, What::Lost("pdf pages"));
            return Pages(HashMap::new());
        }
        if self.horizontal {
            cx.target.set_pdf_horizontal(id, true);
        }
        if let Some(name) = &self.file_name
            && !cx.target.set_pdf_file_name(id, name)
        {
            cx.note(id, What::Lost("pdf file name"));
        }
        let texts: Vec<_> = originals.iter().copied().zip(self.texts.clone()).collect();
        if !texts.is_empty() && !cx.target.set_pdf_extracted_text(id, &texts) {
            cx.note(id, What::Lost("pdf text"));
        }

        // Originals first, then blanks at their final places; omitted originals stay at the end
        // until another page is sure to remain.
        let mut shown = originals.clone();
        let kept = self.order.iter().filter_map(|entry| match entry {
            Entry::Original(i) => Some(originals[*i]),
            Entry::Blank { .. } => None,
        });
        let mut ok = true;
        for (at, page) in kept.enumerate() {
            if shown[at] != page {
                ok &= cx.target.move_pdf_page(id, page, at);
                shown.retain(|&p| p != page);
                shown.insert(at, page);
            }
        }
        for (at, entry) in self.order.iter().enumerate() {
            let Entry::Blank { size, .. } = entry else {
                continue;
            };
            match cx.target.insert_pdf_blank(id, at, size.map(|v| v as f32)) {
                Some(page) => shown.insert(at, page),
                None => ok = false,
            }
        }
        for &page in shown.iter().skip(self.order.len()) {
            ok &= cx.target.remove_pdf_page(id, page);
        }
        if !ok {
            cx.note(id, What::Lost("pdf page order"));
        }

        let (at, _) = self.layout();
        let pages = (self.order.iter().zip(at).zip(shown)).filter_map(|((entry, at), page)| {
            let key = match entry {
                Entry::Original(i) => PageKey::Original(*i),
                Entry::Blank { id, .. } => PageKey::Blank(id.clone()?),
            };
            let shown = Page {
                id: page,
                origin: std::array::from_fn(|i| self.offset[i] + at[i] * self.scale[i]),
                scale: self.scale,
            };
            Some((key, shown))
        });
        // A repeated blank id names its last page, as Tauri's lookup does.
        Pages(pages.collect())
    }
}

fn page_size(value: &Any) -> Option<[f64; 2]> {
    let side = |key| {
        let v = number(field(value, key)?)?;
        // Narrowing must not turn it into zero or infinity.
        (v as f32 > 0. && (v as f32).is_finite()).then_some(v)
    };
    Some([side("w")?, side("h")?])
}

/// The stored sizes, unless any is unusable or they are only Tauri's placeholder.
fn stored_sizes(value: Option<&Any>) -> Option<Vec<[f64; 2]>> {
    let Some(Any::Array(items)) = value else {
        return None;
    };
    let sizes: Vec<_> = items.iter().map(page_size).collect::<Option<_>>()?;
    (!sizes.is_empty() && sizes != [DEFAULT_SIZE]).then_some(sizes)
}

fn parse(bytes: Vec<u8>) -> Option<Vec<[f64; 2]>> {
    catch_unwind(move || {
        let pdf = Pdf::new(Arc::new(bytes)).ok()?;
        let sizes: Vec<_> = (pdf.pages().iter())
            .map(|page| {
                let (w, h) = page.render_dimensions();
                let unit = page.raw().get::<f64>(b"UserUnit").filter(|u| *u > 0.);
                [w, h].map(|side| f64::from(side) * unit.unwrap_or(1.))
            })
            .collect();
        let usable = sizes.iter().flatten().all(|v| v.is_finite() && *v > 0.);
        (!sizes.is_empty() && usable).then_some(sizes)
    })
    .ok()
    .flatten()
}

/// Tauri's `normalizePdfPageOrder`; true when it did not take the stored order as it was.
fn page_order(value: Option<&Any>, count: usize, custom: bool) -> (Vec<Entry>, bool) {
    let all = || (0..count).map(Entry::Original).collect();
    let Some(Any::Array(items)) = value else {
        return (all(), !matches!(value, None | Some(Any::Null)));
    };
    let mut changed = false;
    let mut entries = Vec::new();
    for item in items.iter() {
        let kind = match field(item, "kind") {
            Some(Any::String(kind)) => kind.as_ref(),
            _ => "",
        };
        match kind {
            "blank" => {
                let size = field(item, "size").and_then(page_size);
                changed |= size.is_none();
                let id = match field(item, "id") {
                    Some(Any::String(id)) => Some(id.to_string()),
                    _ => None,
                };
                let size = size.unwrap_or(DEFAULT_SIZE);
                entries.push(Entry::Blank { id, size });
            }
            "pdf" => match field(item, "originalIndex").and_then(number) {
                Some(i) if i >= 0. && i.fract() == 0. && i < count as f64 => {
                    entries.push(Entry::Original(i as usize));
                }
                _ => changed = true,
            },
            _ => changed = true,
        }
    }
    let mut seen = HashSet::new();
    let mut unique = true;
    for entry in &entries {
        if let Entry::Original(i) = entry {
            unique &= seen.insert(*i);
        }
    }
    let reset = if custom {
        entries.is_empty() || !unique
    } else {
        seen.len() != count || !unique
    };
    if reset {
        (all(), true)
    } else {
        (entries, changed)
    }
}

pub(crate) fn convert(
    cx: &mut Cx,
    txn: &impl ReadTxn,
    e: &Element,
) -> Option<(ImportBlock, Plan)> {
    let Some(Any::Buffer(data)) = e.map.any(txn, "pdfData") else {
        cx.note(e.id, What::Invisible("no pdf data"));
        return None;
    };
    let blob = cx.blob(e.id, &data);
    let stored = stored_sizes(e.map.any(txn, "pageSizes").as_ref());
    let sizes = match blob.bytes {
        // ponytail: every PDF is parsed for its page count; cache by digest if documents repeat one.
        Some(bytes) => match (parse(bytes), stored) {
            (Some(parsed), Some(stored)) if parsed.len() == stored.len() => stored,
            (Some(parsed), stored) => {
                if stored.is_some() {
                    cx.note(e.id, What::Repaired("pageSizes"));
                }
                parsed
            }
            (None, Some(stored)) => {
                cx.note(e.id, What::NotShown("unreadable pdf"));
                stored
            }
            (None, None) => {
                cx.note(e.id, What::Undecided("unreadable pdf"));
                return None;
            }
        },
        None => match stored {
            Some(stored) => stored,
            None => {
                cx.note(e.id, What::Unreadable("size of missing media"));
                return None;
            }
        },
    };
    let order = e.map.any(txn, "pageOrder");
    let custom = e.map.is(txn, "pageOrderCustom", true);
    let (order, changed) = page_order(order.as_ref(), sizes.len(), custom);
    if changed {
        cx.note(e.id, What::Repaired("pageOrder"));
    }
    let texts = match e.map.any(txn, "pdfText") {
        Some(Any::Array(items)) => {
            if items.len() > sizes.len() {
                cx.note(e.id, What::Lost("text of pages the pdf does not have"));
            }
            (items.iter().take(sizes.len()))
                .map(|v| match v {
                    Any::String(s) => s.to_string(),
                    _ => String::new(),
                })
                .collect()
        }
        _ => Vec::new(),
    };
    if e.pose.angle != 0. {
        cx.note(e.id, What::Repaired("rotation"));
    }
    let plan = Plan {
        sizes,
        order,
        horizontal: e.map.string(txn, "pageLayout").as_deref() == Some("horizontal"),
        file_name: e.map.string(txn, "fileName").filter(|n| !n.is_empty()),
        texts,
        offset: e.pose.offset,
        scale: e.pose.scale.map(|v| v.abs().max(0.001)),
    };
    let [x, y] = plan.scale;
    let width = plan.sizes.iter().map(|p| p[0]).fold(0., f64::max);
    let height = plan.layout().1;
    let rect = [plan.offset[0], plan.offset[1], width * x, height * x].map(|v| v as f32);
    // Core scales pages evenly from the width, so a stretch is a transform about the corner.
    let stretch = Transform::new([0.; 2], [1., (y / x) as f32], 0.);
    let (true, Some(stretch)) = (rect.iter().all(|v| v.is_finite()), stretch) else {
        cx.note(e.id, What::Invisible("size"));
        return None;
    };
    let kind = BlockKind::Pdf {
        blob: blob.digest.as_str().into(),
        pages: plan.sizes.iter().map(|p| p.map(|v| v as f32)).collect(),
    };
    let mut block = ImportBlock::new(rect, kind);
    block.transform = stretch;
    Some((block, plan))
}
