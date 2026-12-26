use std::f32::consts::PI;

use myelin_core::{
    block::{Block, BlockId, BlockKind, Id},
    doc::{Document, ElementHandle},
    stroke::P3,
    transform::{Affine, Transform},
};

use super::{
    Handle, Session,
    selection::{Gesture, anchored_geometry},
};
use crate::blocks::latex;

/// Screen px from the selection outline up to the rotate knob.
const KNOB_PX: f32 = 20.0;
const ROTATE_SNAP: f32 = PI / 12.0;
/// The pin's `MIN_SCALE`.
pub(super) const MIN_SCALE: f32 = 0.05;
/// World units per em of a formula at scale 1, which its font size is counted in.
const LATEX_BASE: f32 = 16.0;
pub const LATEX_SIZE: std::ops::RangeInclusive<f32> = 12.0..=72.0;
pub const LATEX_STEP: f32 = 2.0;

/// What a gesture does to every element it holds: `center + turn(by * (p - center)) + shift`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Similarity {
    center: [f32; 2],
    by: f32,
    turn: f32,
    shift: [f32; 2],
}

impl Similarity {
    pub const IDENTITY: Self = Self {
        center: [0.0; 2],
        by: 1.0,
        turn: 0.0,
        shift: [0.0; 2],
    };

    pub fn point(self, p: [f32; 2]) -> [f32; 2] {
        let (sine, cosine) = self.turn.sin_cos();
        let [x, y] = [0, 1].map(|i| (p[i] - self.center[i]) * self.by);
        [
            self.center[0] + x * cosine - y * sine + self.shift[0],
            self.center[1] + x * sine + y * cosine + self.shift[1],
        ]
    }

    /// The same as one world map; `None` when nothing changes.
    pub fn affine(self) -> Option<Affine> {
        Transform::new(self.shift, [self.by; 2], self.turn)?.around(self.center)
    }

    pub fn turn(self) -> f32 {
        self.turn
    }

    /// The shift of a plain move.
    pub fn moved(self) -> Option<[f32; 2]> {
        (self.by == 1.0 && self.turn == 0.0).then_some(self.shift)
    }

    /// A free box, or a stroke's: its corner carried along, its size scaled.
    pub fn boxed(self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        if let Some([dx, dy]) = self.moved() {
            return [x + dx, y + dy, w, h];
        }
        let [x, y] = self.point([x, y]);
        [x, y, w * self.by, h * self.by]
    }

    /// Where a block laid out at `rect` with `transform` goes.
    pub fn block(
        self,
        b: &Block,
        rect: [f32; 4],
        transform: Transform,
    ) -> ([f32; 4], Transform) {
        if let Some([dx, dy]) = self.moved() {
            return ([rect[0] + dx, rect[1] + dy, rect[2], rect[3]], transform);
        }
        let t = transform.translation();
        let origin = [rect[0] + t[0], rect[1] + t[1]];
        let to = self.point(origin);
        let d = [to[0] - origin[0], to[1] - origin[1]];
        // Pages and flags only move: ink cannot follow a page transform yet, a flag has no size.
        // A card scales as drawn, the rest re-lay out in a larger box.
        let (size, scale) = match b.kind {
            BlockKind::Page(_) | BlockKind::Flag { .. } => (1.0, 1.0),
            BlockKind::CodeOutput { .. } | BlockKind::Widget { .. } => (1.0, self.by),
            _ => (self.by, 1.0),
        };
        // A turn goes into the transform alone, so a concurrent move of the rect survives it.
        let (xy, t) = if self.by == 1.0 {
            ([rect[0], rect[1]], [t[0] + d[0], t[1] + d[1]])
        } else {
            ([rect[0] + d[0], rect[1] + d[1]], t)
        };
        let to = Transform::new(
            t,
            transform.scale().map(|s| s * scale),
            transform.radians() + self.turn,
        );
        (
            [xy[0], xy[1], rect[2] * size, rect[3] * size],
            to.unwrap_or(transform),
        )
    }
}

#[derive(Clone, Copy)]
pub(super) enum Grip {
    Move,
    /// The corner held still and the one under the pointer.
    Scale {
        anchor: [f32; 2],
        dragged: [f32; 2],
    },
    /// The pointer's angle at grab, and the angle a snapped turn is measured from.
    Rotate {
        pivot: [f32; 2],
        from: f32,
        base: f32,
    },
}

impl Grip {
    pub fn rotate(pivot: [f32; 2], world: [f32; 2], base: f32) -> Self {
        let from = (world[1] - pivot[1]).atan2(world[0] - pivot[0]);
        Self::Rotate { pivot, from, base }
    }

    pub fn to(self, start: [f32; 2], world: [f32; 2], shift: bool) -> Similarity {
        let d = [world[0] - start[0], world[1] - start[1]];
        match self {
            Self::Move => Similarity {
                shift: d,
                ..Similarity::IDENTITY
            },
            Self::Scale { anchor, dragged } => {
                let by = [0, 1]
                    .into_iter()
                    .filter(|&i| dragged[i] != anchor[i])
                    .map(|i| 1.0 + d[i] / (dragged[i] - anchor[i]))
                    .reduce(|a, b| if b.abs() > a.abs() { b } else { a });
                Similarity {
                    center: anchor,
                    by: by.filter(|v| v.is_finite()).unwrap_or(1.0).max(MIN_SCALE),
                    ..Similarity::IDENTITY
                }
            }
            Self::Rotate { pivot, from, base } => {
                let mut turn = (world[1] - pivot[1]).atan2(world[0] - pivot[0]) - from;
                if shift {
                    turn = ((base + turn) / ROTATE_SNAP).round() * ROTATE_SNAP - base;
                }
                Similarity {
                    center: pivot,
                    turn,
                    ..Similarity::IDENTITY
                }
            }
        }
    }
}

/// The selection's box: a layout rect and the map that shows it.
#[derive(Clone, Copy, Debug)]
pub struct Outline {
    pub rect: [f32; 4],
    pub affine: Option<Affine>,
}

impl Outline {
    fn axes(&self) -> [[f32; 2]; 2] {
        let Some(affine) = self.affine else {
            return [[1.0, 0.0], [0.0, 1.0]];
        };
        [[1.0, 0.0], [0.0, 1.0]].map(|axis| {
            let [x, y] = affine.vector(axis);
            let len = x.hypot(y);
            if len > 0.0 && len.is_finite() {
                [x / len, y / len]
            } else {
                [0.0; 2]
            }
        })
    }

    /// The shown position of a box fraction, pushed `pad` world units out past its edges.
    pub fn point(&self, [fx, fy]: [f32; 2], pad: f32) -> [f32; 2] {
        let [x, y, w, h] = self.rect;
        let p = [x + w * fx, y + h * fy];
        let p = self.affine.map_or(p, |a| a.apply(p));
        let [ax, ay] = self.axes();
        let out = [fx, fy].map(|f| (2.0 * f - 1.0) * pad);
        [0, 1].map(|i| p[i] + out[0] * ax[i] + out[1] * ay[i])
    }

    pub fn handle(&self, h: Handle, pad: f32) -> [f32; 2] {
        self.point(h.at(), pad)
    }

    /// `handle`, but a side longer than the `view` (world min and max) has its handle midway along the part in view.
    fn handle_in(&self, h: Handle, pad: f32, (min, max): ([f32; 2], [f32; 2])) -> [f32; 2] {
        let at = self.handle(h, pad);
        let Some(along) = h.at().iter().position(|&f| f == 0.5) else {
            return at;
        };
        let (dir, length) = (self.axes()[along], self.size()[along]);
        if (0..2).all(|i| dir[i].abs() * length <= max[i] - min[i]) {
            return at;
        }
        let (mut start, mut end) = (-length / 2.0, length / 2.0);
        for i in (0..2).filter(|&i| dir[i].abs() > 1e-6) {
            let (a, b) = ((min[i] - at[i]) / dir[i], (max[i] - at[i]) / dir[i]);
            start = start.max(a.min(b));
            end = end.min(a.max(b));
        }
        if start >= end {
            return at;
        }
        [0, 1].map(|i| at[i] + dir[i] * (start + end) / 2.0)
    }

    /// The rotate knob `reach` above the top edge's outline.
    pub fn knob(&self, pad: f32, reach: f32) -> [f32; 2] {
        let top = self.handle(Handle::Top, pad);
        let up = self.axes()[1];
        [0, 1].map(|i| top[i] - up[i] * reach)
    }

    /// Whether `world` is on the box itself, grown to at least `min` world units each way.
    pub fn covers(&self, world: [f32; 2], min: f32) -> bool {
        let (p, stretch) = match self.affine {
            None => (world, [1.0; 2]),
            Some(a) => match a.inverse() {
                Some(inverse) => (inverse.apply(world), a.stretch()),
                None => return false,
            },
        };
        let [x, y, w, h] = self.rect;
        let grow = [0, 1].map(|i| (min / stretch[i] - [w, h][i]).max(0.0) / 2.0);
        p[0] >= x - grow[0]
            && p[0] <= x + w + grow[0]
            && p[1] >= y - grow[1]
            && p[1] <= y + h + grow[1]
    }

    /// Box size as shown, in world units.
    pub fn size(&self) -> [f32; 2] {
        let k = self.affine.map_or([1.0; 2], |a| a.stretch());
        [self.rect[2] * k[0], self.rect[3] * k[1]]
    }
}

impl Session {
    /// A block's transform, with any rotation or group scale in progress applied.
    pub fn block_transform(&self, b: &Block) -> Transform {
        match self.sel.group_by(&ElementHandle::Block(b.id)) {
            Some(by) if by.moved().is_none() => by.block(b, self.base_rect(b), b.transform).1,
            _ => b.transform,
        }
    }

    /// The map a block is drawn through. One being typed into is drawn upright, where the
    /// text input, carets and selection over it can follow.
    pub fn block_affine(&self, b: &Block) -> Option<Affine> {
        // Every frame asks this of every block, and nearly all of them have no transform.
        if b.transform == Transform::IDENTITY
            && !matches!(self.sel.gesture, Gesture::Group { .. })
        {
            return None;
        }
        let rect = self.block_rect(b);
        let affine = b.affine_at(rect, self.block_transform(b))?;
        // Gpui controls can't turn, so their blocks show upright, as does one being typed into.
        let upright = self.editing() == Some(b.id)
            || matches!(
                b.kind,
                BlockKind::CodeOutput { .. } | BlockKind::Audio { .. }
            );
        Some(if upright && !affine.is_upright() {
            affine.upright([rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0])
        } else {
            affine
        })
    }

    /// The camera an overlay laid out over `b`'s layout rect uses: screen = (p + offset) * zoom.
    pub fn block_view(&self, b: &Block) -> ([f32; 2], f32) {
        let (offset, zoom) = (self.camera.offset, self.camera.zoom);
        let Some(affine) = self.block_affine(b) else {
            return (offset, zoom);
        };
        let [x, y, w, h] = self.block_rect(b);
        let center = [x + w / 2.0, y + h / 2.0];
        let upright = affine.upright(center);
        let k = upright.stretch()[0];
        let at = upright.apply(center);
        (
            [0, 1].map(|i| (at[i] + offset[i]) / k - center[i]),
            zoom * k,
        )
    }

    /// `p` in the layout space of `b` as it is drawn.
    pub(crate) fn to_layout(&self, b: &Block, p: [f32; 2]) -> [f32; 2] {
        self.block_affine(b)
            .and_then(Affine::inverse)
            .map_or(p, |inverse| inverse.apply(p))
    }

    /// Where handle `h` of the selection's `outline` is drawn and grabbed, in world units.
    pub fn handle_at(&self, outline: &Outline, h: Handle) -> [f32; 2] {
        let pad = super::SELECT_PAD_PX / self.camera.zoom;
        match self.visible {
            Some([min, max]) => {
                let view = [min, max].map(|p| self.camera.screen_to_world(p));
                outline.handle_in(h, pad, view.into())
            }
            None => outline.handle(h, pad),
        }
    }

    /// Whether a finger at `pos` (screen px) lands on the selection or one of its handles.
    pub(super) fn on_selection(&self, doc: &Document, pos: [f32; 2]) -> bool {
        const FINGER_PX: f32 = 44.0;
        const REACH_PX: f32 = 22.0;
        if self.tool != super::Tool::Select {
            return false;
        }
        let Some(outline) = self.outline(doc) else {
            return false;
        };
        let world = self.camera.screen_to_world(pos);
        let px = 1.0 / self.camera.zoom;
        let near = |p: [f32; 2]| (world[0] - p[0]).hypot(world[1] - p[1]) <= REACH_PX * px;
        outline.covers(world, FINGER_PX * px)
            || self
                .handles(doc)
                .iter()
                .any(|&h| near(self.handle_at(&outline, h)))
            || self.rotate_knob(doc).is_some_and(|(_, knob)| near(knob))
    }

    /// The world map the gesture in flight puts on a stroke or anchored ink.
    pub(super) fn ink_gesture(&self, doc: &Document, e: &ElementHandle) -> Option<Affine> {
        let map = match &self.sel.gesture {
            Gesture::Group { .. } => self
                .sel
                .group_by(e)
                .filter(|_| self.sel.fresh(doc, e))?
                .affine(),
            gesture => {
                let (base, rect, map) = gesture.dragged(e)?;
                map.or_else(|| (base != rect).then(|| Affine::between(base, rect)))
            }
        };
        // Asked last: nearly every call finds no gesture, and a lock lookup is not free.
        map.filter(|_| !doc.is_locked(e))
    }

    /// Whether a gesture in flight could move anchored ink.
    pub fn moves_ink(&self) -> bool {
        matches!(self.sel.gesture, Gesture::Group { .. } | Gesture::Drag(_))
    }

    /// The preview of a gesture on anchored ink, in the ink's layout space.
    pub fn ink_preview(
        &self,
        doc: &Document,
        page: BlockId,
        id: Id,
    ) -> Option<impl Fn(P3) -> P3> {
        let mut map = self.ink_gesture(doc, &ElementHandle::Ink { page, id })?;
        let [a, b, c, d] = map.linear();
        let k = (a * d - b * c).abs().sqrt();
        if let Some(frame) = doc.ink_affine(page, id) {
            map = frame.then(map).then(frame.inverse()?);
        }
        Some(move |[x, y, r]: P3| {
            let [x, y] = map.apply([x, y]);
            [x, y, r * k]
        })
    }

    /// The box of turned ink along its own axes, and the rotation that shows it.
    pub(super) fn turned_box(
        &self,
        doc: &Document,
        e: &ElementHandle,
    ) -> Option<(Affine, [f32; 4])> {
        let turning = match &self.sel.gesture {
            Gesture::Group { .. } => self.sel.group_by(e).map_or(0.0, Similarity::turn),
            _ => 0.0,
        };
        let angle = doc.ink_turn(e).unwrap_or(0.0) + turning;
        if matches!(e, ElementHandle::Block(_)) || angle.sin().abs() <= 1e-4 {
            return None;
        }
        let (geometry, offset, frame) = match e {
            ElementHandle::Stroke { layer, index } => {
                (doc.display_stroke(*layer, *index)?, [0.0; 2], None)
            }
            ElementHandle::Ink { page, id } => {
                let geometry = anchored_geometry(doc, *page, *id)?;
                let (at, b) = (doc.layout_bounds(e)?, geometry.bounds());
                let offset = [at[0] - b[0], at[1] - b[1]];
                (geometry, offset, doc.ink_affine(*page, *id))
            }
            ElementHandle::Block(_) => return None,
        };
        let turn = Transform::new([0.0; 2], [1.0; 2], angle)?.around([0.0; 2])?;
        let back = turn.inverse()?;
        let gesture = self.ink_gesture(doc, e);
        let grown = |a: Affine| {
            let [x, y] = a.stretch();
            (x * y).sqrt()
        };
        let k = frame.map_or(1.0, grown) * gesture.map_or(1.0, grown);
        let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for sample in geometry.samples() {
            let [x, y, r] = sample.point;
            let mut p = [x + offset[0], y + offset[1]];
            p = frame.map_or(p, |a| a.apply(p));
            p = gesture.map_or(p, |a| a.apply(p));
            let [x, y] = back.apply(p);
            let r = r * k;
            bounds = [
                bounds[0].min(x - r),
                bounds[1].min(y - r),
                bounds[2].max(x + r),
                bounds[3].max(y + r),
            ];
        }
        let [x0, y0, x1, y1] = bounds;
        Some((turn, [x0, y0, x1 - x0, y1 - y0]))
    }

    /// Whether the rotate knob applies to everything unlocked in the selection.
    pub(super) fn rotatable(&self, doc: &Document) -> bool {
        // As in Tauri: ink, images and shapes turn.
        let turns = |e: &ElementHandle| match e {
            ElementHandle::Stroke { .. } => true,
            ElementHandle::Ink { page, id } => doc.fallback_ink_layer(*page, *id).is_none(),
            ElementHandle::Block(id) => doc.find_block(*id).is_some_and(|(_, b)| {
                matches!(b.kind, BlockKind::Image(_) | BlockKind::Shape { .. })
            }),
        };
        let mut unlocked = self
            .members()
            .iter()
            .filter(|e| !doc.is_locked(e))
            .peekable();
        unlocked.peek().is_some()
            && unlocked.all(turns)
            && self.cropping().is_none()
            && self.point_editing(doc).is_none()
    }

    /// What a group gesture or the knob acts on: the group, else the single selection.
    pub(super) fn members(&self) -> &[ElementHandle] {
        if self.sel.group.is_empty() {
            self.selected.as_slice()
        } else {
            &self.sel.group
        }
    }

    /// The box selection handles sit on: along its own axes for one block, the world's otherwise.
    pub fn outline(&self, doc: &Document) -> Option<Outline> {
        if let Some((e, shown)) = self.selected_rect(doc) {
            if let Some((turn, rect)) = self.turned_box(doc, &e) {
                return Some(Outline {
                    rect,
                    affine: Some(turn),
                });
            }
            if let ElementHandle::Block(id) = e
                && let Some((_, b)) = doc.find_block(id)
                && !matches!(b.kind, BlockKind::Flag { .. })
                && let Some(affine) = self.block_affine(b)
            {
                return Some(Outline {
                    rect: self.layout_box(doc, b),
                    affine: Some(affine),
                });
            }
            return Some(Outline {
                rect: shown,
                affine: None,
            });
        }
        self.group_rect(doc)
            .map(|rect| Outline { rect, affine: None })
    }

    /// World positions of the rotate knob's stem and centre.
    pub fn rotate_knob(&self, doc: &Document) -> Option<([f32; 2], [f32; 2])> {
        // Hidden while moving or resizing, but kept under the pointer while turning.
        if !self.rotatable(doc) || matches!(self.sel.gesture, Gesture::Sweep(_)) {
            return None;
        }
        let outline = self.outline(doc)?;
        let px = 1.0 / self.camera.zoom;
        let pad = super::SELECT_PAD_PX * px;
        Some((
            outline.handle(Handle::Top, pad),
            outline.knob(pad, KNOB_PX * px),
        ))
    }

    /// The sole selected formula's font size, when the selection is one and it lays out.
    pub fn latex_size(&self, doc: &Document) -> Option<f32> {
        let ElementHandle::Block(id) = self.selected.as_ref()? else {
            return None;
        };
        latex_size(doc, *id).map(|(size, _)| size)
    }
}

/// A formula's font size, and its natural size at `LATEX_BASE`.
fn latex_size(doc: &Document, id: BlockId) -> Option<(f32, [f32; 2])> {
    let (_, b) = doc.find_block(id)?;
    let BlockKind::Latex { src, .. } = &b.kind else {
        return None;
    };
    let natural = latex::natural_size(src)?;
    let scale = b.transform.scale()[0].abs();
    let size = (b.rect[2] / natural[0] * scale * LATEX_BASE).round();
    Some((size, natural))
}

/// Resizes formula `id` to `size`, its top left staying put.
pub fn set_latex_size(doc: &mut Document, id: BlockId, size: f32) {
    let size = size.clamp(*LATEX_SIZE.start(), *LATEX_SIZE.end());
    let Some((_, natural)) = latex_size(doc, id).filter(|(now, _)| *now != size) else {
        return;
    };
    let Some((_, b)) = doc.find_block(id) else {
        return;
    };
    let k = size / LATEX_BASE;
    let rect = [b.rect[0], b.rect[1], natural[0] * k, natural[1] * k];
    let e = ElementHandle::Block(id);
    if doc.is_locked(&e) {
        return;
    }
    doc.canvas_undo_boundary();
    doc.set_rect(&e, rect);
    // The pin's size replaces the scale.
    doc.edit_block_transform(id, None, Some([1.0; 2]), None);
    doc.canvas_undo_boundary();
}
