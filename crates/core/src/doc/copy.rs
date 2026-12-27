use super::*;
use crate::{
    stroke::{self, Geometry, palette_index},
    transform::Affine,
};
use std::rc::Rc;
use yrs::{
    In, Text,
    types::{AsPrelim, Delta},
};

/// Detached copies of elements in drawing order, with the media they reference.
#[derive(Clone, Default)]
pub struct Clip {
    items: Vec<Item>,
    media: Vec<Arc<[u8]>>,
    /// The custom colours the items use, by their index in the source document.
    colors: Vec<(u8, [u8; 4])>,
}

#[derive(Clone)]
enum Item {
    Stroke {
        /// A world record, keeping the pen style and any retained samples.
        body: Vec<u8>,
        locked: bool,
    },
    /// The raw record, so fields this version does not read are copied too.
    Block {
        rect: [f32; 4],
        fields: MapPrelim,
        /// The ink attached to a copied page or PDF.
        ink: Vec<page_ink::InkCopy>,
    },
}

impl Clip {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// A node without text may still hold the words it had; a copy leaves them behind.
fn drop_hidden_text(fields: &mut MapPrelim, nodes: &[crate::node::Node]) {
    let Some(In::Map(records)) = fields.get_mut(block::NODES) else {
        return;
    };
    for node in nodes.iter().filter(|n| !n.kind.is_text()) {
        if let Some(In::Map(record)) = records.get_mut(node.id.to_string().as_str()) {
            record.remove("text");
        }
    }
}

fn block_color(fields: &MapPrelim) -> Option<u8> {
    let Some(In::Any(Any::Number(color))) = fields.get("color") else {
        return None;
    };
    let color = color.as_f64()?;
    (color.fract() == 0. && (0. ..256.).contains(&color)).then_some(color as u8)
}

fn run_color(attrs: Option<&yrs::types::Attrs>) -> Option<u8> {
    crate::node::read_marks(attrs?).extra().color
}

/// The colours of the marked text anywhere inside `value`.
fn run_colors(value: &In, out: &mut Vec<u8>) {
    match value {
        In::Map(map) => map.values().for_each(|v| run_colors(v, out)),
        In::Array(array) => array.iter().for_each(|v| run_colors(v, out)),
        In::Text(text) => out.extend(text.iter().filter_map(|delta| match delta {
            Delta::Inserted(_, attrs) => run_color(attrs.as_deref()),
            _ => None,
        })),
        _ => {}
    }
}

/// Repoints the marked text inside a pasted record at this document's palette.
fn recolor_runs(txn: &mut TransactionMut, value: Out, color: &impl Fn(u8) -> u8) {
    match value {
        Out::YMap(map) => {
            let values: Vec<_> = map.iter(txn).map(|(_, v)| v).collect();
            values.into_iter().for_each(|v| recolor_runs(txn, v, color));
        }
        Out::YArray(array) => {
            let values: Vec<_> = array.iter(txn).collect();
            values.into_iter().for_each(|v| recolor_runs(txn, v, color));
        }
        Out::YText(text) => {
            let mut at = 0;
            let mut changes = Vec::new();
            for delta in text.diff(txn, |_| ()) {
                let len = match &delta.insert {
                    Out::Any(Any::String(s)) => s.len() as u32,
                    _ => 1,
                };
                if let Some(from) = run_color(delta.attributes.as_deref())
                    && color(from) != from
                {
                    changes.push((at, len, color(from)));
                }
                at += len;
            }
            for (at, len, to) in changes {
                let attrs = crate::node::MarkEdit::Color(Some(to)).attrs();
                text.format(txn, at, len, attrs);
            }
        }
        _ => {}
    }
}

impl Item {
    fn colors(&self) -> impl Iterator<Item = u8> {
        let (own, ink) = match self {
            Self::Stroke { body, .. } => {
                (stroke::first_color(body).map(palette_index), &[][..])
            }
            Self::Block { fields, ink, .. } => (block_color(fields), &ink[..]),
        };
        let mut text = Vec::new();
        if let Self::Block { fields, .. } = self {
            fields.values().for_each(|v| run_colors(v, &mut text));
        }
        own.into_iter()
            .chain(text)
            .chain(ink.iter().filter_map(page_ink::InkCopy::color))
    }
}

impl Document {
    /// `displayed` overrides stored rects, for cards the editor places itself.
    pub fn copy_elements(
        &self,
        elements: &[ElementHandle],
        displayed: &HashMap<BlockId, [f32; 4]>,
    ) -> Clip {
        let (mut blocks, mut inks) = (HashSet::new(), HashSet::new());
        let mut strokes = HashMap::<LayerId, HashSet<u32>>::new();
        for element in elements {
            match *element {
                ElementHandle::Block(id) => {
                    blocks.insert(id);
                }
                ElementHandle::Stroke { layer, index } => {
                    strokes.entry(layer).or_default().insert(index);
                }
                ElementHandle::Ink { page, id } => {
                    inks.insert((page, id));
                }
            }
        }
        let (fallback, pdf) = (self.fallback_ink(), self.pdf_ink());
        let txn = self.doc.transact();
        let mut clip = Clip::default();
        let mut blobs = HashSet::new();
        let rects = std::cell::RefCell::new(pdf::PdfRects::default());
        let ink_locked = |page, id| {
            if let Some(locked) = self.projected_ink_locked(&txn, page, id) {
                return locked;
            }
            let rects = &mut *rects.borrow_mut();
            self.registered_stroke_lock(&txn, page, id, rects)
        };
        let world = |ink: &FallbackInk, affine: Option<Affine>, items: &mut Vec<Item>| {
            let body = self.detached_ink(&txn, ink.id).unwrap_or_else(|| {
                let geometry = if ink.wide.is_empty() {
                    Geometry::Packed(ink.points.clone())
                } else {
                    Geometry::Wide(ink.wide.clone())
                };
                geometry.bytes().into_owned()
            });
            let body = match affine {
                Some(affine) => affine.record(&body),
                None => Some(body),
            };
            let Some(body) = body else {
                return;
            };
            items.push(Item::Stroke {
                body,
                locked: ink_locked(ink.page, ink.id),
            });
        };
        let pdf_by_id: HashMap<_, _> = pdf.iter().map(|ink| (ink.id, ink)).collect();
        // Each page's ink with its place in `page.ink`, built once however many runs it is in.
        let mut page_ink = HashMap::new();
        for layer in &self.layers {
            let by_id: HashMap<_, _> = layer.blocks.iter().map(|b| (b.id, b)).collect();
            // Each wholly copied frame's item, the nodes it holds and its page slots.
            let mut frames = HashMap::new();
            for run in layer.paint_order() {
                let id = match run {
                    PaintRun::Strokes(range) => {
                        if let Some(picked) = strokes.get(&layer.id) {
                            for index in range.filter(|i| picked.contains(i)) {
                                let Some((id, _)) = layer.bases.get(index) else {
                                    continue;
                                };
                                if let Some(body) = layer.bases.detached(index) {
                                    clip.items.push(Item::Stroke {
                                        body,
                                        locked: self.stroke_lock(&txn, layer, id),
                                    });
                                }
                            }
                        }
                        continue;
                    }
                    PaintRun::Block(id) => id,
                    PaintRun::Ink(id, run) => {
                        let Some(block) = by_id.get(&id) else {
                            continue;
                        };
                        let frame = frames.get(&id);
                        let page = page_ink.entry(id).or_insert_with(|| match &block.kind {
                            BlockKind::Page(page) => page
                                .ink
                                .iter()
                                .enumerate()
                                .map(|(i, k)| (k.id, (i, k)))
                                .collect(),
                            _ => HashMap::new(),
                        });
                        for &ink_id in run.iter() {
                            if frame.is_none() && !inks.contains(&(id, ink_id)) {
                                continue;
                            }
                            let after = clip.items.len();
                            let attached = frame.and_then(
                                |(_, nodes, slots): &(
                                    usize,
                                    HashSet<Id>,
                                    Vec<crate::anchor::Slot>,
                                )| {
                                    if let Some(&(i, ink)) = page.get(&ink_id) {
                                        self.copy_page_ink(
                                            &txn,
                                            block,
                                            nodes,
                                            ink,
                                            slots[i].node,
                                        )
                                    } else {
                                        let rects = &mut *rects.borrow_mut();
                                        self.copy_pdf_ink(&txn, id, ink_id, rects)
                                    }
                                },
                            );
                            if let (Some(mut copy), Some(&(item, ..))) = (attached, frame)
                                && let Some(Item::Block { ink, .. }) = clip.items.get_mut(item)
                            {
                                copy.after = after;
                                ink.push(copy);
                            } else if let Some(ink) = pdf_by_id.get(&ink_id) {
                                world(ink, block.affine(), &mut clip.items);
                            } else if let Some(body) = self.detached_ink(&txn, ink_id)
                                && let Some(body) = match block.affine() {
                                    Some(affine) => affine.record(&body),
                                    None => Some(body),
                                }
                            {
                                clip.items.push(Item::Stroke {
                                    body,
                                    locked: ink_locked(id, ink_id),
                                });
                            }
                        }
                        continue;
                    }
                };
                let whole = blocks.contains(&id);
                let Some(block) = by_id.get(&id) else {
                    continue;
                };
                if whole && let Some(map) = self.block_map(layer.id, id) {
                    let mut fields = map.as_prelim(&txn);
                    if let BlockKind::Page(page) = &block.kind {
                        drop_hidden_text(&mut fields, &page.nodes);
                    }
                    for value in fields.values() {
                        self.collect_media(value, &mut blobs, &mut clip.media);
                    }
                    let rect = displayed.get(&id).copied().unwrap_or(block.rect);
                    let (nodes, slots) = match &block.kind {
                        BlockKind::Page(page) => (
                            page.nodes.iter().map(|n| n.id).collect(),
                            self.page_slots(id),
                        ),
                        _ => Default::default(),
                    };
                    frames.insert(id, (clip.items.len(), nodes, slots));
                    clip.items.push(Item::Block {
                        rect,
                        fields,
                        ink: Vec::new(),
                    });
                }
            }
            for ink in fallback.iter().filter(|ink| ink.layer == layer.id) {
                if blocks.contains(&ink.page) || inks.contains(&(ink.page, ink.id)) {
                    world(ink, None, &mut clip.items);
                }
            }
        }
        let used: HashSet<_> = clip.items.iter().flat_map(Item::colors).collect();
        clip.colors = self.colors();
        clip.colors.retain(|c| used.contains(&c.0));
        clip
    }

    fn collect_media(&self, value: &In, seen: &mut HashSet<String>, out: &mut Vec<Arc<[u8]>>) {
        let mut add = |id: &str| {
            if let Some(bytes) = self.blobs.get(id)
                && seen.insert(id.to_owned())
            {
                out.push(bytes);
            }
        };
        match value {
            In::Any(value) => {
                let mut stack = vec![value];
                while let Some(value) = stack.pop() {
                    match value {
                        Any::Buffer(bytes) => {
                            if let Some(id) = block::media_digest(bytes) {
                                add(&id);
                            }
                        }
                        Any::Array(values) => stack.extend(values.iter()),
                        Any::Map(values) => stack.extend(values.values()),
                        _ => {}
                    }
                }
            }
            In::Map(map) => map.values().for_each(|v| self.collect_media(v, seen, out)),
            In::Array(array) => array.iter().for_each(|v| self.collect_media(v, seen, out)),
            In::Text(text) => {
                for delta in text.iter() {
                    if let Delta::Inserted(value, _) = delta {
                        self.collect_media(value, seen, out);
                    }
                }
            }
            _ => {}
        }
    }

    /// Appends `clip` above `layer` in one undo step, moved by `shift`. Anchors are dropped except
    /// for ink that travels with its page or PDF, and every copy gets a new UUID. Returns nothing
    /// when the layer is missing or locked; a page or PDF carries its ink, which is not listed.
    pub fn paste_elements(
        &mut self,
        clip: &Clip,
        layer: LayerId,
        [dx, dy]: [f32; 2],
    ) -> Vec<ElementHandle> {
        if clip.is_empty()
            || self.layer_locked(layer)
            || !self.layers.iter().any(|l| l.id == layer)
            || !(dx.is_finite() && dy.is_finite())
        {
            return Vec::new();
        }
        let Some(map) = self.bucket_map(layer) else {
            return Vec::new();
        };
        for bytes in &clip.media {
            self.blobs.insert(bytes.clone());
        }
        let mut order = self
            .blocks(layer)
            .iter()
            .map(|block| block.order)
            .max()
            .map_or(0, |order| order.saturating_add(1));
        self.canvas_undo_boundary();
        let (slots, colors) = self.adopt_colors(&clip.colors);
        // A colour the source had lost showed as theme ink, and must not pick up one from here.
        let paste_color = |index: u8| match slots.get(&index) {
            Some(slot) => *slot,
            None if index < FIRST_CUSTOM => index,
            None => 0,
        };
        let mut txn = self.doc.transact_mut_with(CUT);
        for color in &colors {
            color.write(&mut txn);
        }
        let array = match map.get(&txn, "strokes") {
            Some(Out::YArray(array)) => array,
            _ => map.insert(&mut txn, "strokes", ArrayPrelim::default()),
        };
        let child = |txn: &mut TransactionMut, key: &'static str| match map.get(txn, key) {
            Some(Out::YMap(child)) => child,
            _ => map.insert(txn, key, MapPrelim::default()),
        };
        let blocks = child(&mut txn, "blocks");
        let active = child(&mut txn, placement::ACTIVE);
        let at = array.len(&txn);
        let peer = Any::from(&*self.peer);
        // One insert: yrs walks the array to find the end for each separate push.
        let mut values = Vec::with_capacity(clip.items.len());
        let mut pasted = Vec::new();
        // Attached copies wait until the items below them are in the array.
        let mut waiting = Vec::new();
        for (at_item, item) in clip
            .items
            .iter()
            .enumerate()
            .map(Some)
            .chain([None])
            .map(|v| match v {
                Some((i, item)) => (i, Some(item)),
                None => (clip.items.len(), None),
            })
        {
            waiting.retain(
                |(after, frame, order, ink): &(
                    usize,
                    Rc<page_ink::PastedFrame>,
                    u32,
                    &page_ink::InkCopy,
                )| {
                    if *after > at_item {
                        return true;
                    }
                    if let Some((id, record)) =
                        self.paste_page_ink(&mut txn, frame, ink, *order, paste_color)
                    {
                        values.push(record);
                        if ink.locked {
                            map.insert(&mut txn, format!("locked:{id}"), true);
                        }
                    }
                    false
                },
            );
            let Some(item) = item else {
                break;
            };
            match item {
                Item::Stroke { body, locked } => {
                    let color = item
                        .colors()
                        .next()
                        .filter(|&c| paste_color(c) != c)
                        .map(paste_color);
                    let Some(body) = stroke::posed(body, 1., [dx, dy], color, None) else {
                        continue;
                    };
                    let id = Id::new();
                    values.push(stroke_blob_bytes(id, &body));
                    if *locked {
                        map.insert(&mut txn, format!("locked:{id}"), true);
                    }
                    pasted.push((id, false));
                }
                Item::Block { rect, fields, ink } => {
                    let rect = [rect[0] + dx, rect[1] + dy, rect[2], rect[3]];
                    if !block::valid_rect(rect) {
                        continue;
                    }
                    let id = Id::new();
                    let mut fields = fields.clone();
                    fields.remove("anchorTarget");
                    for (key, value) in block::rect_fields(rect) {
                        fields.insert(key.into(), value.into());
                    }
                    fields.insert("order".into(), Any::from(f64::from(order)).into());
                    order = order.saturating_add(1);
                    if let Some(color) = block_color(&fields) {
                        let color = Any::from(f64::from(paste_color(color)));
                        fields.insert("color".into(), color.into());
                    }
                    let kind = match fields.get("kind") {
                        Some(In::Any(Any::String(kind))) => kind.clone(),
                        _ => "".into(),
                    };
                    let mut pdf_pages = HashMap::new();
                    match &*kind {
                        "pdf" => pdf_pages = fresh_pdf_pages(&mut fields),
                        // The paster owns an empty recording slot; transcription stays with
                        // the source.
                        "audio" => {
                            fields.insert(audio::CREATOR.into(), peer.clone().into());
                            fields.remove(audio::CLAIM);
                        }
                        _ => {}
                    }
                    let mut runs = Vec::new();
                    fields.values().for_each(|v| run_colors(v, &mut runs));
                    let record = blocks.insert(&mut txn, id.to_string(), fields);
                    if runs.into_iter().any(|c| paste_color(c) != c) {
                        recolor_runs(&mut txn, Out::YMap(record.clone()), &paste_color);
                    }
                    if kind.as_ref() == "page" {
                        crate::table::settle_embeds(&mut txn, Out::YMap(record.clone()));
                    }
                    let (marker, value) = placement::Marker::new(at + values.len() as u32, id);
                    active.insert(&mut txn, id.to_string(), marker.token_bytes());
                    values.push(value);
                    pasted.push((id, true));
                    if !ink.is_empty() {
                        let nodes =
                            block::node_storage(&txn, &record).map(|(order, records)| {
                                let markers =
                                    crate::doc::placement::ordered(&txn, &order, &records)
                                        .into_iter()
                                        .filter_map(|(id, at, _)| Some((id, at?)))
                                        .collect();
                                (order, markers, records)
                            });
                        let frame = Rc::new(page_ink::PastedFrame {
                            layer,
                            frame: id,
                            pdf_pages,
                            nodes,
                            shift: [dx, dy],
                        });
                        let later = ink.iter().zip(0..);
                        waiting
                            .extend(later.map(|(ink, i)| (ink.after, frame.clone(), i, ink)));
                    }
                }
            }
        }
        array.insert_range(&mut txn, at, values);
        drop(txn);
        self.project_pending();
        self.canvas_undo_boundary();
        let Some(target) = self.layers.iter().find(|l| l.id == layer) else {
            return Vec::new();
        };
        pasted
            .into_iter()
            .filter_map(|(id, is_block)| {
                if is_block {
                    Some(ElementHandle::Block(id))
                } else {
                    let index = target.stroke_index(id)?;
                    Some(ElementHandle::Stroke { layer, index })
                }
            })
            .collect()
    }
}

/// D52: a copied PDF gets new page UUIDs, with its order, blanks and text following them. Returns
/// each old page id's replacement.
fn fresh_pdf_pages(fields: &mut MapPrelim) -> HashMap<[u8; 16], Id> {
    let mut ids = HashMap::<[u8; 16], Id>::new();
    let fresh = |ids: &mut HashMap<[u8; 16], Id>, bytes: &mut [u8]| {
        if let Ok(old) = <[u8; 16]>::try_from(&*bytes)
            && let Some(new) = ids.get(&old)
        {
            bytes.copy_from_slice(new.as_bytes());
        }
    };
    let Some(In::Any(Any::Array(source))) = fields.get("pdfSource") else {
        return ids;
    };
    let [blob, Any::Buffer(records)] = source.as_ref() else {
        return ids;
    };
    let (blob, mut records) = (blob.clone(), records.to_vec());
    for record in records.chunks_exact_mut(24) {
        let old: [u8; 16] = record[..16].try_into().unwrap();
        record[..16].copy_from_slice(ids.entry(old).or_insert_with(Id::new).as_bytes());
    }
    let source = vec![blob, Any::Buffer(records.into())];
    fields.insert("pdfSource".into(), Any::from(source).into());
    if let Some(In::Map(order)) = fields.get_mut(pdf::ORDER) {
        if let Some(In::Map(blanks)) = order.get("blanks") {
            for key in blanks.keys() {
                if let Ok(id) = key.parse::<Id>() {
                    ids.entry(*id.as_bytes()).or_insert_with(Id::new);
                }
            }
        }
        for name in ["active", "removed", "blanks"] {
            let Some(In::Map(map)) = order.get_mut(name) else {
                continue;
            };
            rekey(map, &ids);
            if name == "blanks" {
                for value in map.values_mut() {
                    if let In::Any(Any::Buffer(bytes)) = value
                        && bytes.len() >= 16
                    {
                        let mut next = bytes.to_vec();
                        fresh(&mut ids, &mut next[..16]);
                        *bytes = next.into();
                    }
                }
            }
        }
        if let Some(In::Array(markers)) = order.get("markers") {
            let markers: Vec<In> = markers
                .iter()
                .map(|marker| match marker {
                    In::Any(Any::Buffer(bytes)) if bytes.len() == 49 => {
                        let mut next = bytes.to_vec();
                        fresh(&mut ids, &mut next[1..17]);
                        fresh(&mut ids, &mut next[33..]);
                        In::Any(Any::Buffer(next.into()))
                    }
                    other => other.clone(),
                })
                .collect();
            order.insert("markers".into(), In::Array(ArrayPrelim::from(markers)));
        }
    }
    if let Some(In::Map(text)) = fields.get_mut(pdf::PAGE_TEXT) {
        rekey(text, &ids);
    }
    ids
}

fn rekey(map: &mut MapPrelim, ids: &HashMap<[u8; 16], Id>) {
    let renamed: Vec<_> = map
        .keys()
        .filter_map(|key| {
            let id = key.parse::<Id>().ok()?;
            Some((key.clone(), ids.get(id.as_bytes())?.to_string()))
        })
        .collect();
    for (old, new) in renamed {
        if let Some(value) = map.remove(&old) {
            map.insert(new.into(), value);
        }
    }
}
