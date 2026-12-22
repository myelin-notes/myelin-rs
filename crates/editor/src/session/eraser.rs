use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
    ops::RangeInclusive,
};

use myelin_core::{
    block::{BlockId, BlockKind, Id},
    doc::{Document, ElementHandle, LayerId},
    stroke,
    transform::Affine,
};
use web_time::Instant;

use super::{Phase, Session, Tool};
use crate::blocks::shape as shape_block;

pub const ERASER_RADIUS: RangeInclusive<f32> = 1.0..=60.0;

// Scrubbing faster than this (screen px/ms) grows the eraser; slower movement shrinks it back.
const SCRUB_SPEED: f32 = 1.0;
const SCRUB_GROWTH_PER_PX: f32 = 1.0 / 1000.0;
const SCRUB_MAX_BOOST: f32 = 3.0;
const SCRUB_SHRINK_MS: f32 = 250.0;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum EraserMode {
    /// Deletes whatever the circle touches.
    #[default]
    Stroke,
    /// Cuts strokes and shapes at the circle's edge.
    Precise,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct EraserSettings {
    pub mode: EraserMode,
    /// Screen px.
    pub radius: f32,
    pub grow: bool,
}

impl Default for EraserSettings {
    fn default() -> Self {
        Self {
            mode: EraserMode::Stroke,
            radius: 20.0,
            grow: true,
        }
    }
}

/// The eraser's size multiplier after the pointer moved `dist` screen px in `dt_ms`.
pub fn scrub(boost: f32, dist: f32, dt_ms: f32) -> f32 {
    let dt = dt_ms.max(1.0);
    if dist / dt > SCRUB_SPEED {
        (boost + dist * SCRUB_GROWTH_PER_PX).min(SCRUB_MAX_BOOST)
    } else {
        1.0 + (boost - 1.0) * (-dt / SCRUB_SHRINK_MS).exp()
    }
}

pub(super) struct Erasing {
    boost: f32,
    last: Option<([f32; 2], Instant)>,
    contact: Option<u64>,
    hover: Option<[f32; 2]>,
    /// Circles (world centre, world radius) sampled since the last flush.
    queue: Vec<([f32; 2], f32)>,
}

impl Default for Erasing {
    fn default() -> Self {
        Self {
            boost: 1.0,
            last: None,
            contact: None,
            hover: None,
            queue: Vec::new(),
        }
    }
}

impl Erasing {
    pub(super) fn reset(&mut self) {
        (self.boost, self.last, self.contact) = (1.0, None, None);
    }
}

/// Hardware eraser state, as myelin's canvas interaction controller keeps it.
#[derive(Default)]
pub(super) struct Hardware {
    /// The tool to go back to while the eraser override is in effect.
    pub saved: Option<Tool>,
    held: bool,
    applied: bool,
    pen_down: bool,
}

fn near(b: &[f32; 4], c: [f32; 2], r: f32) -> bool {
    c[0] >= b[0] - r && c[0] <= b[2] + r && c[1] >= b[1] - r && c[1] <= b[3] + r
}

/// Circles in the layout space of a transformed frame; empty when it has collapsed.
/// A stretched frame makes them ellipses, taken here as circles of the same area.
fn within_frame(
    affine: Option<Affine>,
    circles: &[([f32; 2], f32)],
) -> Cow<'_, [([f32; 2], f32)]> {
    let Some(affine) = affine else {
        return circles.into();
    };
    let Some(inverse) = affine.inverse() else {
        return Cow::default();
    };
    let [sx, sy] = inverse.stretch();
    let k = (sx * sy).sqrt();
    circles
        .iter()
        .map(|&(c, r)| (inverse.apply(c), r * k))
        .collect()
}

/// The transformed blocks. Looked up once per ink, and almost always empty.
fn transforms(doc: &Document) -> HashMap<BlockId, Affine> {
    let blocks = doc.layers().iter().flat_map(|l| doc.blocks(l.id));
    blocks.filter_map(|b| Some((b.id, b.affine()?))).collect()
}

/// Cuts anchored ink, the ink of each transformed frame in that frame's own space.
/// Returns what has no registered record and is left to cut by hand.
fn cut_inks(
    doc: &mut Document,
    frames: &HashMap<BlockId, Affine>,
    inks: &[(BlockId, Id)],
    circles: &[([f32; 2], f32)],
) -> Vec<(BlockId, Id)> {
    let (turned, plain): (Vec<_>, Vec<_>) = inks
        .iter()
        .copied()
        .partition(|(page, _)| frames.contains_key(page));
    let mut left = doc.cut_registered_inks(&plain, circles);
    for ink in turned {
        let circles = within_frame(frames.get(&ink.0).copied(), circles);
        left.extend(doc.cut_registered_inks(&[ink], &circles));
    }
    left
}

/// Outline records as the shape's transform shows them.
fn shown(records: Vec<[u32; 2]>, affine: Option<Affine>) -> Vec<[u32; 2]> {
    let Some(affine) = affine else {
        return records;
    };
    let [sx, sy] = affine.stretch();
    let k = (sx * sy).sqrt();
    records
        .iter()
        .map(|w| {
            let (p, color, cont) = stroke::unpack(*w);
            let [x, y] = affine.apply([p[0], p[1]]);
            stroke::pack([x, y, p[2] * k], color, cont)
        })
        .collect()
}

fn erase(doc: &mut Document, circles: &[([f32; 2], f32)], mode: EraserMode) {
    let layers: Vec<LayerId> = doc
        .layers()
        .iter()
        .filter(|l| l.visible && !doc.layer_locked(l.id))
        .map(|l| l.id)
        .collect();
    for layer in layers {
        let mut removed = BTreeSet::new();
        let mut added: Vec<Vec<[u32; 2]>> = Vec::new();
        let mut gone: Vec<BlockId> = Vec::new();
        if mode == EraserMode::Precise {
            doc.cut_strokes(layer, circles);
        }
        for &(c, r) in circles {
            if mode == EraserMode::Stroke {
                let Some(l) = doc.layers().iter().find(|l| l.id == layer) else {
                    return;
                };
                for (i, b) in l.stroke_bounds().iter().enumerate() {
                    let i = i as u32;
                    if !removed.contains(&i)
                        && near(b, c, r)
                        && !doc.is_locked(&ElementHandle::Stroke { layer, index: i })
                        && doc.stroke_hits(layer, i, c, r)
                    {
                        removed.insert(i);
                    }
                }
            }
            // Shape outlines cut earlier in this batch have yet to enter the document.
            added = std::mem::take(&mut added)
                .into_iter()
                .flat_map(|f| {
                    match near(&stroke::bounds(&f), c, r)
                        .then(|| stroke::erase_runs(&f, c, r))
                        .flatten()
                    {
                        Some(runs) => runs,
                        None => vec![f],
                    }
                })
                .collect();
            for b in doc.blocks(layer) {
                let BlockKind::Shape {
                    shape,
                    color,
                    size,
                    dashed,
                    ..
                } = &b.kind
                else {
                    continue;
                };
                if gone.contains(&b.id)
                    || !b.contains(c, r)
                    || doc.is_locked(&ElementHandle::Block(b.id))
                {
                    continue;
                }
                gone.push(b.id);
                if mode == EraserMode::Precise {
                    let mut records = Vec::new();
                    shape_block::outline(
                        shape,
                        b.rect,
                        *size,
                        *dashed,
                        u8::try_from(*color).unwrap_or(0),
                        &mut records,
                    );
                    let records = shown(records, b.affine());
                    match stroke::erase_runs(&records, c, r) {
                        Some(runs) => added.extend(runs),
                        None => added.push(records),
                    }
                }
            }
        }
        if !removed.is_empty() || !added.is_empty() {
            let removed: Vec<u32> = removed.into_iter().collect();
            doc.replace_strokes(layer, &removed, &added);
        }
        doc.remove_blocks(&gone);
        erase_ink(doc, layer, circles, mode);
    }

    let frames = transforms(doc);
    let (mut cut, mut gone) = (Vec::new(), Vec::new());
    for ink in doc.pdf_ink().into_iter().chain(doc.fallback_ink()) {
        let handle = ElementHandle::Ink {
            page: ink.page,
            id: ink.id,
        };
        let visible = doc
            .layers()
            .iter()
            .any(|layer| layer.id == ink.layer && layer.visible);
        let bounds = ink.bounds;
        if !visible || doc.is_locked(&handle) {
            continue;
        }
        let affine = frames.get(&ink.page).copied();
        let bounds = affine.and_then(Affine::inverse).map_or(bounds, |inverse| {
            let [x, y, w, h] = inverse.bounds([
                bounds[0],
                bounds[1],
                bounds[2] - bounds[0],
                bounds[3] - bounds[1],
            ]);
            [x, y, x + w, y + h]
        });
        let circles = &*within_frame(affine, circles);
        if !circles
            .iter()
            .any(|&(center, radius)| near(&bounds, center, radius))
        {
            continue;
        }
        match mode {
            EraserMode::Precise => cut.push((ink.page, ink.id)),
            EraserMode::Stroke => {
                if doc.solid_ink(ink.page, ink.id).is_some_and(|solid| {
                    circles
                        .iter()
                        .any(|&(center, radius)| solid.hits(center, radius))
                }) {
                    gone.push((ink.page, ink.id));
                }
            }
        }
    }
    cut_inks(doc, &frames, &cut, circles);
    doc.remove_inks(&gone);
}

/// Ink hung in the layer's pages: points are relative to the page and the ink's origin, so circles are moved into that space.
fn erase_ink(
    doc: &mut Document,
    layer: LayerId,
    circles: &[([f32; 2], f32)],
    mode: EraserMode,
) {
    struct Cut {
        page: BlockId,
        id: Id,
        at: [f32; 2],
        frags: Vec<Vec<[u32; 2]>>,
    }
    let frames = transforms(doc);
    let mut cuts: Vec<Cut> = Vec::new();
    for b in doc.blocks(layer) {
        let BlockKind::Page(p) = &b.kind else {
            continue;
        };
        for ink in &p.ink {
            if doc.is_locked(&ElementHandle::Ink {
                page: b.id,
                id: ink.id,
            }) {
                continue;
            }
            let o = doc.origin(ink.id);
            let at = [b.rect[0] + o[0], b.rect[1] + o[1]];
            let circles = &*within_frame(b.affine(), circles);
            let reaches = circles
                .iter()
                .any(|&(c, r)| near(&ink.bounds, [c[0] - at[0], c[1] - at[1]], r));
            if !reaches {
                continue;
            }
            // Anchored ink is tested on its solid centreline, like free ink.
            if let Some(solid) = doc.solid_ink(b.id, ink.id) {
                if mode == EraserMode::Precise || circles.iter().any(|&(c, r)| solid.hits(c, r))
                {
                    cuts.push(Cut {
                        page: b.id,
                        id: ink.id,
                        at,
                        frags: Vec::new(),
                    });
                }
                continue;
            }
            if !ink.wide.is_empty() {
                if circles.iter().any(|&(c, r)| {
                    let c = [c[0] - at[0], c[1] - at[1]];
                    near(&ink.bounds, c, r) && ink.hits(c, r)
                }) {
                    cuts.push(Cut {
                        page: b.id,
                        id: ink.id,
                        at,
                        frags: Vec::new(),
                    });
                }
                continue;
            }
            let mut cut: Option<Cut> = None;
            for &(c, r) in circles {
                let c = [c[0] - at[0], c[1] - at[1]];
                match &mut cut {
                    None if near(&ink.bounds, c, r) => match mode {
                        EraserMode::Stroke if stroke::hits(&ink.points, c, r) => {
                            cut = Some(Cut {
                                page: b.id,
                                id: ink.id,
                                at,
                                frags: Vec::new(),
                            })
                        }
                        EraserMode::Precise => {
                            if let Some(frags) = stroke::erase_runs(&ink.points, c, r) {
                                cut = Some(Cut {
                                    page: b.id,
                                    id: ink.id,
                                    at,
                                    frags,
                                });
                            }
                        }
                        EraserMode::Stroke => {}
                    },
                    Some(cut) => {
                        cut.frags = std::mem::take(&mut cut.frags)
                            .into_iter()
                            .flat_map(|f| {
                                stroke::erase_runs(&f, c, r).unwrap_or_else(|| vec![f])
                            })
                            .collect();
                    }
                    None => {}
                }
            }
            cuts.extend(cut);
        }
    }
    let all: Vec<_> = cuts.iter().map(|cut| (cut.page, cut.id)).collect();
    if mode == EraserMode::Stroke {
        doc.remove_inks(&all);
        return;
    }
    let legacy: HashSet<_> = cut_inks(doc, &frames, &all, circles).into_iter().collect();
    for cut in cuts
        .into_iter()
        .filter(|cut| legacy.contains(&(cut.page, cut.id)))
    {
        let Some(ink) = doc.ink(cut.page, cut.id) else {
            continue;
        };
        if mode == EraserMode::Precise && !ink.wide.is_empty() {
            continue;
        }
        let place = ink.place.clone();
        let (node, origin) = (doc.page_resolve(cut.page, &place.pos), doc.origin(cut.id));
        doc.remove_ink(cut.page, cut.id);
        let Some(node) = node else { continue };
        for frag in cut.frags {
            let world: Vec<[u32; 2]> = frag
                .iter()
                .map(|w| {
                    let (p, color, cont) = stroke::unpack(*w);
                    stroke::pack([p[0] + cut.at[0], p[1] + cut.at[1], p[2]], color, cont)
                })
                .collect();
            doc.add_anchored_stroke(
                cut.page,
                &world,
                node,
                origin,
                place.makes_space,
                place.space_before,
            );
        }
    }
}

impl Session {
    pub(super) fn flush_erase(&mut self, doc: &mut Document) {
        if self.erasing.queue.is_empty() {
            return;
        }
        let circles = std::mem::take(&mut self.erasing.queue);
        erase(doc, &circles, self.eraser.mode);
        self.erasing.queue = circles;
        self.erasing.queue.clear();
    }

    /// Where to draw the eraser circle and its radius, both in screen px.
    pub fn eraser_cursor(&self) -> Option<([f32; 2], f32)> {
        let at = self.erasing.hover.filter(|_| self.tool == Tool::Eraser)?;
        Some((at, self.eraser.radius * self.erasing.boost))
    }

    pub(super) fn eraser_pointer(&mut self, id: u64, phase: Phase, pos: [f32; 2], at: Instant) {
        let e = &mut self.erasing;
        e.hover = (phase != Phase::Cancelled).then_some(pos);
        match phase {
            Phase::Started if e.contact.is_none() => {
                (e.boost, e.last, e.contact) = (1.0, Some((pos, at)), Some(id));
                self.queue_erase(pos);
            }
            Phase::Moved | Phase::Ended if e.contact == Some(id) => {
                if let Some((from, then)) = e.last.filter(|_| self.eraser.grow) {
                    let ms = at.saturating_duration_since(then).as_secs_f32() * 1000.0;
                    e.boost = scrub(e.boost, (pos[0] - from[0]).hypot(pos[1] - from[1]), ms);
                    e.last = Some((pos, at));
                }
                self.queue_erase(pos);
                if phase == Phase::Ended {
                    self.erasing.reset();
                }
            }
            Phase::Cancelled if e.contact == Some(id) => e.reset(),
            _ => {}
        }
    }

    fn queue_erase(&mut self, pos: [f32; 2]) {
        let radius = self.eraser.radius * self.erasing.boost / self.camera.zoom;
        self.erasing
            .queue
            .push((self.camera.screen_to_world(pos), radius));
    }

    fn in_flight(&self) -> bool {
        self.live.is_some()
            || self.snapped.is_some()
            || !self.sel.is_idle()
            || self.erasing.contact.is_some()
    }

    /// A pen sample, with the hardware eraser state it carried.
    #[allow(clippy::too_many_arguments)]
    pub fn pen_input(
        &mut self,
        doc: &mut Document,
        id: u64,
        phase: Phase,
        eraser: bool,
        pos: [f32; 2],
        pressure: f32,
        predicted: bool,
        at: Instant,
    ) {
        if predicted {
            return self.pointer_at(doc, id, phase, pos, pressure, predicted, at);
        }
        match phase {
            Phase::Started | Phase::Moved => {
                self.sync_pen_eraser(doc, eraser, id, phase, pos, pressure, at);
                self.hardware.pen_down |= phase == Phase::Started;
                self.pointer_at(doc, id, phase, pos, pressure, false, at);
            }
            Phase::Ended => {
                self.pointer_at(doc, id, phase, pos, pressure, false, at);
                self.sync_pen_eraser(doc, eraser, id, phase, pos, pressure, at);
                self.hardware.pen_down = false;
            }
            Phase::Cancelled => {
                self.pointer_at(doc, id, phase, pos, pressure, false, at);
                self.hardware.held = false;
                self.apply_eraser(doc, false, id, pos, pressure, false, at);
                self.hardware.pen_down = false;
            }
        }
    }

    /// A mouse sample; `tablet_eraser` is the native eraser state of a tablet pen that reports as a mouse.
    pub fn mouse_input(
        &mut self,
        doc: &mut Document,
        id: u64,
        phase: Phase,
        tablet_eraser: bool,
        pos: [f32; 2],
        at: Instant,
    ) {
        let sync = |s: &mut Self, doc: &mut Document| {
            if tablet_eraser == s.hardware.held || (s.in_flight() && !s.pen_barrel_immediate) {
                return;
            }
            s.hardware.held = tablet_eraser;
            s.apply_eraser(
                doc,
                tablet_eraser,
                id,
                pos,
                0.5,
                matches!(phase, Phase::Started | Phase::Moved),
                at,
            );
        };
        if matches!(phase, Phase::Started | Phase::Moved) {
            sync(self, doc);
            self.pointer_at(doc, id, phase, pos, 0.5, false, at);
        } else {
            self.pointer_at(doc, id, phase, pos, 0.5, false, at);
            sync(self, doc);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_pen_eraser(
        &mut self,
        doc: &mut Document,
        eraser: bool,
        id: u64,
        phase: Phase,
        pos: [f32; 2],
        pressure: f32,
        at: Instant,
    ) {
        let contact =
            phase == Phase::Started || (phase == Phase::Moved && self.hardware.pen_down);
        let lifted = self.hardware.pen_down && !contact;
        if contact {
            self.hardware.held = eraser;
        }
        if self.pen_barrel_immediate || !self.hardware.pen_down || lifted {
            self.apply_eraser(doc, self.hardware.held, id, pos, pressure, contact, at);
        }
    }

    /// Swaps the active tool to the eraser, or back; a stroke in flight ends and restarts under the new tool while the pen is down.
    #[allow(clippy::too_many_arguments)]
    fn apply_eraser(
        &mut self,
        doc: &mut Document,
        applied: bool,
        id: u64,
        pos: [f32; 2],
        pressure: f32,
        contact: bool,
        at: Instant,
    ) {
        if applied == self.hardware.applied {
            return;
        }
        self.hardware.applied = applied;
        let saved = self.hardware.saved;
        if (applied && (saved.is_some() || self.tool == Tool::Eraser))
            || (!applied && saved.is_none())
        {
            return;
        }
        let in_flight = self.in_flight();
        if in_flight {
            self.pointer_at(doc, id, Phase::Ended, pos, pressure, false, at);
        }
        if applied {
            self.hardware.saved = Some(self.tool);
            self.activate(Tool::Eraser);
        } else if let Some(tool) = self.hardware.saved.take() {
            self.activate(tool);
        }
        if in_flight && contact {
            self.pointer_at(doc, id, Phase::Started, pos, pressure, false, at);
        }
    }

    /// Apple Pencil gesture: the eraser, or back to the tool before it.
    pub fn switch_eraser(&mut self) {
        let back = self.previous.unwrap_or(Tool::Pen);
        self.set_tool(if self.selected_tool() == Tool::Eraser {
            back
        } else {
            Tool::Eraser
        });
    }

    pub fn switch_previous(&mut self) {
        if let Some(tool) = self.previous {
            self.set_tool(tool);
        }
    }
}
