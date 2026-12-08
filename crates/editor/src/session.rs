use myelin_core::{
    recognize::recognize,
    camera::{Camera, MIN_ZOOM},
    doc::{Document, ElementHandle, LayerId},
    block::{Block, BlockId, BlockKind, Id, Layout, Page},
    shape::Shape,
    stroke::{self, P3},
    synth,
};
use web_time::Instant;

use crate::{
    blocks::{latex, page::flow::Flow},
    palette::Palette,
    pen::{Pen, StrokeBuilder},
    ruler::{Ruler, Side},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Started,
    Moved,
    Ended,
    Cancelled,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Tool {
    #[default]
    Pen,
    Select,
    Text,
    Latex,
    Page,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum SelectMode {
    #[default]
    Rect,
    Lasso,
}

/// A marquee or lasso being dragged out, in world space; a marquee keeps only its two corners.
struct Sweep {
    path: Vec<[f32; 2]>,
    /// The unselected page or PDF it started on, which a sweep that catches nothing selects instead.
    backdrop: Option<BlockId>,
}

fn is_backdrop(doc: &Document, id: BlockId) -> bool {
    matches!(doc.find_block(id), Some((_, Block { kind: BlockKind::Page(_) | BlockKind::Pdf { .. }, .. })))
}

/// Even-odd test against the closed polygon `poly`.
fn in_polygon(poly: &[[f32; 2]], p: [f32; 2]) -> bool {
    let mut inside = false;
    let mut j = poly.len() - 1;
    for (i, a) in poly.iter().enumerate() {
        let b = poly[j];
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// The visible strokes and blocks a sweep catches: a marquee whatever its box touches, a lasso whatever has its centre inside.
fn swept(doc: &Document, mode: SelectMode, path: &[[f32; 2]]) -> Vec<ElementHandle> {
    let min_points = if mode == SelectMode::Lasso { 3 } else { 2 };
    if path.len() < min_points {
        return Vec::new();
    }
    let bb = path.iter().fold([f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]);
    let catches = |[x, y, w, h]: [f32; 4]| match mode {
        SelectMode::Rect => x <= bb[2] && x + w >= bb[0] && y <= bb[3] && y + h >= bb[1],
        SelectMode::Lasso => {
            let c = [x + w / 2.0, y + h / 2.0];
            c[0] >= bb[0] && c[0] <= bb[2] && c[1] >= bb[1] && c[1] <= bb[3] && in_polygon(path, c)
        }
    };
    let mut out = Vec::new();
    for l in doc.layers().iter().filter(|l| l.visible) {
        for (index, s) in l.stroke_bounds().iter().enumerate() {
            if s.iter().all(|v| v.is_finite()) && catches([s[0], s[1], s[2] - s[0], s[3] - s[1]]) {
                out.push(ElementHandle::Stroke { layer: l.id, index: index as u32 });
            }
        }
        for b in doc.blocks(l.id) {
            if catches(b.rect) {
                out.push(ElementHandle::Block(b.id));
            }
            if let BlockKind::Page(p) = &b.kind {
                let ink = p.ink.iter().map(|i| ElementHandle::Ink { page: b.id, id: i.id });
                out.extend(ink.filter(|e| doc.bounds(e).is_some_and(|r| catches(r))));
            }
        }
    }
    out
}

/// A preset page in vertical layout keeps its paper size.
fn fixed_size(doc: &Document, e: &ElementHandle) -> bool {
    let ElementHandle::Block(id) = e else { return false };
    matches!(doc.find_block(*id), Some((_, Block { kind: BlockKind::Page(Page { preset: Some(_), layout: Layout::Vertical, .. }), .. })))
}

/// Text and pages flow their own content, so they only change width.
fn is_text_like(doc: &Document, id: BlockId) -> bool {
    matches!(doc.find_block(id), Some((_, Block { kind: BlockKind::Text { .. } | BlockKind::Page(_), .. })))
}

/// What the selection toolbar shows for an element that can hang in a page's text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AnchorUi {
    pub anchored: bool,
    pub makes_space: bool,
    pub can_anchor: bool,
}

fn own_id(e: &ElementHandle) -> Option<Id> {
    match e {
        ElementHandle::Block(id) | ElementHandle::Ink { id, .. } => Some(*id),
        ElementHandle::Stroke { .. } => None,
    }
}

/// The topmost page, other than `skip`, whose sheets `bounds` (x, y, w, h) touch, and the centre of the touch.
fn page_overlap(doc: &Document, bounds: [f32; 4], skip: Option<BlockId>) -> Option<(BlockId, [f32; 2])> {
    doc.layers().iter().rev().filter(|l| l.visible).find_map(|l| {
        doc.blocks(l.id).iter().rev().find_map(|b| match &b.kind {
            BlockKind::Page(p) if Some(b.id) != skip => p.overlap(b.rect, bounds).map(|at| (b.id, at)),
            _ => None,
        })
    })
}

/// Gap between an element and its selection outline, and so its handles, in screen px.
pub const SELECT_PAD_PX: f32 = 4.0;
const HANDLE_HIT_PX: f32 = 10.0;
const FIT_MARGIN_PX: f32 = 48.0;
const STROKE_HIT_PX: f32 = 6.0;
const TAP_SLOP_PX: f32 = 8.0;
const DOUBLE_TAP: std::time::Duration = std::time::Duration::from_millis(350);
const DOUBLE_TAP_SLOP_PX: f32 = 24.0;
const MIN_W: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Left,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Handle {
    /// Where the handle sits on the element, as fractions of its width and height.
    pub fn at(self) -> [f32; 2] {
        match self {
            Self::TopLeft => [0.0, 0.0],
            Self::Top => [0.5, 0.0],
            Self::TopRight => [1.0, 0.0],
            Self::Left => [0.0, 0.5],
            Self::Right => [1.0, 0.5],
            Self::BottomLeft => [0.0, 1.0],
            Self::Bottom => [0.5, 1.0],
            Self::BottomRight => [1.0, 1.0],
        }
    }

    /// Screen-space position on `rect` (x, y, w, h) with the selection outline `pad` outside it.
    pub fn position(self, rect: [f32; 4], pad: f32) -> [f32; 2] {
        let [fx, fy] = self.at();
        [rect[0] + rect[2] * fx + (2.0 * fx - 1.0) * pad, rect[1] + rect[3] * fy + (2.0 * fy - 1.0) * pad]
    }
}

const CORNERS: [Handle; 4] = [Handle::TopLeft, Handle::TopRight, Handle::BottomLeft, Handle::BottomRight];
const SIDES: [Handle; 2] = [Handle::Left, Handle::Right];
const ALL: [Handle; 8] = [Handle::TopLeft, Handle::Top, Handle::TopRight, Handle::Left, Handle::Right, Handle::BottomLeft, Handle::Bottom, Handle::BottomRight];

fn shape_of(doc: &Document, e: &ElementHandle) -> Option<Shape> {
    let ElementHandle::Block(id) = e else { return None };
    match doc.find_block(*id) {
        Some((_, Block { kind: BlockKind::Shape { shape, .. }, .. })) => Some(*shape),
        _ => None,
    }
}

/// `base` with the dragged edges moved by `d`, each axis on its own; a side never shrinks below 1 unit.
fn stretched(base: [f32; 4], handle: Handle, d: [f32; 2]) -> [f32; 4] {
    let [x, y, w, h] = base;
    let [sx, sy] = handle.at().map(|f| f * 2.0 - 1.0);
    let axis = |pos: f32, len: f32, s: f32, d: f32| {
        if s == 0.0 {
            return (pos, len);
        }
        let n = (len + s * d).max(1.0);
        (if s < 0.0 { pos + len - n } else { pos }, n)
    };
    let (nx, nw) = axis(x, w, sx, d[0]);
    let (ny, nh) = axis(y, h, sy, d[1]);
    [nx, ny, nw, nh]
}

/// `base` dragged by `d` from `handle`, the opposite edge or corner staying put. Width-only elements stretch sideways; the rest keep their aspect.
fn resized(base: [f32; 4], handle: Handle, d: [f32; 2], width_only: bool, scale: [f32; 2]) -> [f32; 4] {
    let [x, y, w, h] = base;
    let [sx, sy] = handle.at().map(|f| f * 2.0 - 1.0);
    if width_only {
        let nw = (w + sx * d[0]).max(MIN_W);
        return [if sx < 0.0 { x + w - nw } else { x }, y, nw, h];
    }
    let s = ((w + sx * d[0]) / w.max(1e-3)).max((h + sy * d[1]) / h.max(1e-3)).max(MIN_W / w.max(1e-3));
    let s = s.max(scale[0]).min(scale[1]);
    let (nw, nh) = (w * s, h * s);
    [if sx < 0.0 { x + w - nw } else { x }, if sy < 0.0 { y + h - nh } else { y }, nw, nh]
}

struct Drag {
    target: ElementHandle,
    resize: Option<Handle>,
    start: [f32; 2],
    base: [f32; 4],
    scale: [f32; 2],
    /// Uncommitted rect: pointer moves never write the document.
    rect: [f32; 4],
}

/// A shape point being dragged: the uncommitted result, like `Drag::rect`.
struct PointDrag {
    id: BlockId,
    index: usize,
    base: (Shape, [f32; 4]),
    to: (Shape, [f32; 4]),
    /// Set for a snapped rect or ellipse, whose box grows from this fixed corner instead.
    pinned: Option<[f32; 2]>,
}

impl PointDrag {
    fn to(&mut self, world: [f32; 2]) {
        if let Some(c) = self.pinned {
            let (x, y) = (c[0].min(world[0]), c[1].min(world[1]));
            self.to = (self.base.0, [x, y, (world[0] - c[0]).abs(), (world[1] - c[1]).abs()]);
        } else if let Some(to) = self.base.0.move_vertex(self.base.1, self.index, world) {
            self.to = to;
        }
    }
}

const HOLD_MS: u128 = 600;
const HOLD_SLOP_PX: f32 = 3.0;

struct Pinch {
    mid: [f32; 2],
    dist: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PenSettings {
    pub color: u8,
    pub size: f32,
    pub dashed: bool,
    pub pressure: bool,
    pub stabilization: u8,
}

impl PenSettings {
    pub const SIZE: std::ops::RangeInclusive<f32> = 1.0..=40.0;
    pub const STABILIZATION: std::ops::RangeInclusive<u8> = 0..=10;
}

impl Default for PenSettings {
    fn default() -> Self {
        Self { color: 0, size: stroke::STROKE_WIDTH, dashed: false, pressure: true, stabilization: 5 }
    }
}

#[derive(Default)]
pub struct Session {
    pub pen: PenSettings,
    pub palette: Palette,
    pub camera: Camera,
    pub flow: Flow,
    pub tool: Tool,
    pub selected: Option<ElementHandle>,
    pub select_mode: SelectMode,
    /// Touch-first layout: a tap passes through strokes and shapes, which only a marquee or lasso picks up, so a stray tap
    /// among handwriting doesn't grab it.
    pub tap_through_ink: bool,
    pub zoom_locked: bool,
    pub ruler: Ruler,
    /// The pointer dragging the ruler, keyed like the view's HUD pointers: (is touch, id).
    ruler_owner: Option<(bool, u64)>,
    /// The ruler edge the live stroke follows, chosen at its first point.
    ruled: Option<Side>,
    editing: Option<BlockId>,
    edit_at: Option<[f32; 2]>,
    edit_size: Option<[f32; 2]>,
    active: Option<LayerId>,
    selected_epoch: u64,
    live: Option<(u64, StrokeBuilder)>,
    drag: Option<Drag>,
    /// Two or more elements selected together; `selected` is then empty.
    group: Vec<ElementHandle>,
    sweep: Option<Sweep>,
    /// Where the group was grabbed and how far it has moved since, uncommitted like `Drag::rect`.
    group_drag: Option<([f32; 2], [f32; 2])>,
    point_edit: Option<BlockId>,
    point_drag: Option<PointDrag>,
    // The stroke that held still and became a shape, steered by this pointer until it lifts.
    snapped: Option<u64>,
    hold: Option<([f32; 2], Option<Instant>)>,
    tap: Option<(u64, [f32; 2])>,
    last_tap: Option<(Instant, [f32; 2])>,
    finger_tap: Option<(u64, [f32; 2])>,
    fingers: Vec<(u64, [f32; 2])>,
    last_pinch: Option<Pinch>,
    mouse_pan: Option<[f32; 2]>,
    synth_next: u32,
}

impl Session {
    pub fn active_layer(&self, doc: &Document) -> Option<LayerId> {
        let layers = doc.layers();
        match &self.active {
            Some(a) if layers.iter().any(|l| l.id == *a) => Some(*a),
            _ => layers.last().map(|l| l.id),
        }
    }

    pub fn set_active_layer(&mut self, doc: &Document, id: LayerId) {
        self.active = doc.layers().iter().find(|l| l.id == id).map(|l| l.id);
    }

    pub fn add_layer(&mut self, doc: &mut Document) -> LayerId {
        let id = doc.add_layer();
        self.active = Some(id);
        id
    }

    pub fn select_color(&mut self, index: u8) {
        self.pen.color = index;
    }

    /// Adds `rgb` to the palette and selects it; None when every slot is taken.
    pub fn add_color(&mut self, rgb: [u8; 3]) -> Option<u8> {
        let i = self.palette.add(rgb)?;
        self.pen.color = i;
        Some(i)
    }

    pub fn remove_color(&mut self, index: u8) {
        self.palette.remove(index);
        if self.pen.color == index {
            self.pen.color = 0;
        }
    }

    pub fn set_pen_size(&mut self, size: f32) {
        self.pen.size = size.clamp(*PenSettings::SIZE.start(), *PenSettings::SIZE.end());
    }

    pub fn set_stabilization(&mut self, v: f32) {
        self.pen.stabilization = (v.round() as u8).clamp(*PenSettings::STABILIZATION.start(), *PenSettings::STABILIZATION.end());
    }

    pub fn toggle_zoom_lock(&mut self) {
        self.zoom_locked = !self.zoom_locked;
    }

    fn target_layer(&mut self, doc: &mut Document) -> LayerId {
        let id = self.active_layer(doc).unwrap_or_else(|| doc.add_layer());
        self.active = Some(id);
        id
    }

    pub fn animating(&self) -> bool {
        self.live.is_some() || self.snapped.is_some() || !self.fingers.is_empty() || self.mouse_pan.is_some() || self.camera.inertia_running()
    }

    pub fn tick(&mut self, doc: &mut Document, now: Instant) {
        self.camera.tick(now);
        if let Some((_, since)) = &mut self.hold {
            let since = *since.get_or_insert(now);
            if now.saturating_duration_since(since).as_millis() >= HOLD_MS {
                self.hold = None;
                self.snap_stroke(doc);
            }
        }
    }

    fn snap_stroke(&mut self, doc: &mut Document) {
        let Some((id, b)) = &self.live else { return };
        let xy: Vec<[f32; 2]> = b.points().map(|p| [p[0], p[1]]).collect();
        let Some((shape, rect)) = recognize(&xy) else { return };
        let pen = xy[xy.len() - 1];
        let (id, pen_settings) = (*id, self.pen);
        let layer = self.target_layer(doc);
        let kind = BlockKind::Shape { shape, color: pen_settings.color.into(), size: pen_settings.size, dashed: pen_settings.dashed, filled: false };
        let Some(block) = doc.add_block(layer, rect, kind) else { return };
        self.live = None;
        let near = |a: &[f32; 2], b: &[f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        let handles = if matches!(shape, Shape::Rect | Shape::Ellipse) {
            [[rect[0], rect[1]], [rect[0] + rect[2], rect[1]], [rect[0] + rect[2], rect[1] + rect[3]], [rect[0], rect[1] + rect[3]]].to_vec()
        } else {
            shape.vertices(rect)
        };
        let index = (0..handles.len()).min_by(|&a, &b| near(&handles[a], &pen).total_cmp(&near(&handles[b], &pen))).unwrap_or(0);
        let pinned = matches!(shape, Shape::Rect | Shape::Ellipse).then(|| handles[(index + 2) % 4]);
        self.point_drag = Some(PointDrag { id: block, index, base: (shape, rect), to: (shape, rect), pinned });
        self.snapped = Some(id);
    }

    fn commit_point_drag(&mut self, doc: &mut Document) {
        let Some(pd) = self.point_drag.take() else { return };
        if pd.to != pd.base
            && let Some((_, Block { kind: BlockKind::Shape { color, size, dashed, filled, .. }, .. })) = doc.find_block(pd.id)
        {
            let kind = BlockKind::Shape { shape: pd.to.0, color: *color, size: *size, dashed: *dashed, filled: *filled };
            doc.set_kind(pd.id, kind);
            doc.set_rect(&ElementHandle::Block(pd.id), pd.to.1);
        }
    }

    pub fn live_points(&self) -> impl Iterator<Item = &P3> {
        self.live.iter().flat_map(|(_, b)| b.points())
    }

    fn stroke_begin(&mut self, id: u64, pos: [f32; 2], pressure: f32) {
        if self.live.is_some() {
            return;
        }
        self.camera.cancel_inertia();
        self.ruled = self.ruler.edge_at(self.camera.screen_to_world(pos), self.camera.zoom);
        let pen = Pen {
            width: self.pen.size,
            pressure: self.pen.pressure,
            streamline_px: self.pen.stabilization as f32 * 0.6,
            dashed: self.pen.dashed,
            color: self.pen.color,
        };
        self.live = Some((id, StrokeBuilder::new(pen, pressure)));
        self.stroke_point(id, pos, pressure, false);
    }

    fn stroke_point(&mut self, id: u64, pos: [f32; 2], pressure: f32, predicted: bool) {
        let mut world = self.camera.screen_to_world(pos);
        if let Some(side) = self.ruled {
            // Inset by half the stroke width so the ink lies against the edge, not under it.
            world = self.ruler.project(world, side, self.pen.size / 2.0);
        }
        let Some((live, b)) = &mut self.live else { return };
        if *live == id {
            b.point(world, pressure, self.camera.zoom, predicted);
            // A ruled stroke is already a line, so holding still doesn't turn it into a shape.
            if !predicted && self.ruled.is_none() {
                match &mut self.hold {
                    Some((at, since)) if (at[0] - pos[0]).hypot(at[1] - pos[1]) > HOLD_SLOP_PX => (*at, *since) = (pos, None),
                    None => self.hold = Some((pos, None)),
                    _ => {}
                }
            }
        }
    }

    fn stroke_end(&mut self, doc: &mut Document, id: u64, commit: bool) {
        if self.live.as_ref().is_none_or(|(i, _)| *i != id) {
            return;
        }
        self.hold = None;
        let Some((_, b)) = self.live.take() else { return };
        if commit {
            if let Some((packed, ends)) = b.finish() {
                // A stroke that starts or ends on a page hangs from its text.
                let anchored = ends.iter().find_map(|p| {
                    let at = [p[0], p[1]];
                    let (page, _) = page_overlap(doc, [at[0], at[1], 0.0, 0.0], None)?;
                    let (node, origin) = self.spot(doc, page, at, false, None)?;
                    doc.add_anchored_stroke(page, &packed, node, origin, false, 0.0)
                });
                if anchored.is_none() {
                    let layer = self.target_layer(doc);
                    doc.add_stroke(layer, &packed);
                }
            }
        }
    }

    fn pen(&mut self, doc: &mut Document, id: u64, phase: Phase, pos: [f32; 2], pressure: f32, predicted: bool) {
        if self.snapped == Some(id) {
            if predicted {
                return;
            }
            let world = self.camera.screen_to_world(pos);
            match phase {
                Phase::Moved | Phase::Started => {
                    if let Some(pd) = &mut self.point_drag {
                        pd.to(world);
                    }
                }
                Phase::Ended => {
                    self.snapped = None;
                    if let Some(pd) = &mut self.point_drag {
                        pd.to(world);
                    }
                    self.commit_point_drag(doc);
                }
                Phase::Cancelled => {
                    self.snapped = None;
                    if let Some(pd) = self.point_drag.take() {
                        doc.remove_block(pd.id);
                    }
                }
            }
            return;
        }
        match phase {
            Phase::Started if !predicted => self.stroke_begin(id, pos, pressure),
            Phase::Started | Phase::Moved => self.stroke_point(id, pos, pressure, predicted),
            Phase::Ended => {
                if !predicted {
                    self.stroke_point(id, pos, pressure, false);
                }
                self.stroke_end(doc, id, true);
            }
            Phase::Cancelled => self.stroke_end(doc, id, false),
        }
    }

    fn finger_state(&self) -> Option<Pinch> {
        let a = self.fingers.first()?.1;
        let Some(b) = self.fingers.get(1).map(|f| f.1) else {
            return Some(Pinch { mid: a, dist: 0.0 });
        };
        Some(Pinch { mid: [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0], dist: (a[0] - b[0]).hypot(a[1] - b[1]) })
    }

    fn reanchor(&mut self, now: Instant) {
        self.last_pinch = self.finger_state();
        self.camera.begin_pan(now);
    }

    pub fn touch(&mut self, doc: &Document, id: u64, phase: Phase, pos: [f32; 2], now: Instant) {
        let first = self.fingers.is_empty() && self.live.is_none();
        if self.ruler_pointer((true, id), phase, pos, first) {
            return;
        }
        let ended = matches!(phase, Phase::Ended | Phase::Cancelled);
        let known = self.fingers.iter().position(|f| f.0 == id);
        self.finger_tap = match (phase, self.finger_tap) {
            (Phase::Started, _) => (self.fingers.is_empty() && self.live.is_none()).then_some((id, pos)),
            (Phase::Moved, Some((i, p))) if i == id && (pos[0] - p[0]).hypot(pos[1] - p[1]) > TAP_SLOP_PX => None,
            (Phase::Ended, Some((i, _))) if i == id => {
                self.double_tap(doc, pos, now);
                None
            }
            (Phase::Cancelled, _) => None,
            (_, t) => t,
        };
        match (known, ended) {
            (Some(i), true) => {
                self.fingers.remove(i);
            }
            (Some(i), false) => self.fingers[i].1 = pos,
            (None, false) => self.fingers.push((id, pos)),
            (None, true) => return,
        }
        // Palm rejection: while the pen is down, fingers only keep their bookkeeping.
        if self.live.is_some() {
            self.last_pinch = None;
            return;
        }
        match phase {
            Phase::Started => {
                self.camera.cancel_inertia();
                self.reanchor(now);
            }
            _ if ended && self.fingers.is_empty() => {
                if self.last_pinch.take().is_some() {
                    self.camera.end_pan(now);
                }
            }
            _ if ended => self.reanchor(now),
            _ => {
                let (Some(cur), Some(prev)) = (self.finger_state(), self.last_pinch.as_ref()) else {
                    // Anchors were dropped under palm rejection: re-pinch without a jump.
                    self.reanchor(now);
                    return;
                };
                self.camera.pan_by([cur.mid[0] - prev.mid[0], cur.mid[1] - prev.mid[1]], now);
                if cur.dist > 0.0 && prev.dist > 0.0 {
                    self.zoom_by(cur.mid, cur.dist / prev.dist);
                }
                self.last_pinch = Some(cur);
            }
        }
    }

    pub fn pan_begin(&mut self, pos: [f32; 2], now: Instant) {
        self.camera.begin_pan(now);
        self.mouse_pan = Some(pos);
    }

    pub fn pan_to(&mut self, pos: [f32; 2], now: Instant) {
        if let Some(last) = self.mouse_pan {
            self.camera.pan_by([pos[0] - last[0], pos[1] - last[1]], now);
            self.mouse_pan = Some(pos);
        }
    }

    pub fn pan_end(&mut self) {
        self.mouse_pan = None;
        self.camera.cancel_inertia();
    }

    pub fn scroll(&mut self, delta: [f32; 2], pos: [f32; 2], zoom: bool) {
        self.camera.cancel_inertia();
        if zoom {
            // gpui's +y is wheel-up (content down); myelin zooms in on wheel-up.
            self.zoom_by(pos, (0.0025 * delta[1]).exp());
        } else {
            self.camera.offset[0] += delta[0] / self.camera.zoom;
            self.camera.offset[1] += delta[1] / self.camera.zoom;
        }
    }

    fn zoom_by(&mut self, around: [f32; 2], factor: f32) {
        if !self.zoom_locked {
            self.camera.zoom_around(around, self.camera.zoom * factor);
        }
    }

    /// Frames everything visible in a viewport of `size` (screen px), or resets the camera when the document is empty.
    pub fn fit_content(&mut self, doc: &Document, size: [f32; 2]) {
        let mut b = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
        let mut add = |r: [f32; 4]| {
            if r.iter().all(|v| v.is_finite()) {
                b = [b[0].min(r[0]), b[1].min(r[1]), b[2].max(r[0] + r[2]), b[3].max(r[1] + r[3])];
            }
        };
        for l in doc.layers().iter().filter(|l| l.visible) {
            l.stroke_bounds().iter().for_each(|s| add([s[0], s[1], s[2] - s[0], s[3] - s[1]]));
            doc.blocks(l.id).iter().for_each(|k| add(k.rect));
        }
        self.camera.cancel_inertia();
        if b[0] > b[2] {
            (self.camera.zoom, self.camera.offset) = (1.0, [0.0; 2]);
            return;
        }
        let avail = [(size[0] - 2.0 * FIT_MARGIN_PX).max(1.0), (size[1] - 2.0 * FIT_MARGIN_PX).max(1.0)];
        let zoom = (avail[0] / (b[2] - b[0]).max(1.0)).min(avail[1] / (b[3] - b[1]).max(1.0));
        self.camera.zoom = zoom.clamp(MIN_ZOOM, 1.0);
        self.camera.center_on([(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0], size);
    }

    pub fn pinch(&mut self, pos: [f32; 2], delta: f32) {
        self.zoom_by(pos, 1.0 + delta);
    }

    pub fn synth(&mut self, doc: &mut Document, n: u32) {
        if doc.layers().iter().all(|l| l.strokes() == 0) {
            (self.camera.zoom, self.camera.offset) = (0.1, [60.0, 60.0]);
        }
        let layer = self.target_layer(doc);
        synth::fill(doc, layer, self.synth_next, n);
        self.synth_next += n;
    }

    pub fn clear(&mut self, doc: &mut Document) {
        self.reset();
        *doc = Document::new();
    }

    pub fn reset(&mut self) {
        let camera = std::mem::take(&mut self.camera);
        let palette = std::mem::take(&mut self.palette);
        *self = Self { camera, palette, tool: self.tool, pen: self.pen, select_mode: self.select_mode, tap_through_ink: self.tap_through_ink, zoom_locked: self.zoom_locked, ..Self::default() };
    }

    pub fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        self.drag = None;
        self.sweep = None;
        self.group_drag = None;
        self.tap = None;
    }

    pub fn editing(&self) -> Option<BlockId> {
        self.editing
    }

    /// Where in the world the tap that started the current edit landed, once.
    pub fn take_edit_at(&mut self) -> Option<[f32; 2]> {
        self.edit_at.take()
    }

    /// Ending or switching an edit removes the previous block if it was left empty.
    pub fn set_editing(&mut self, doc: &mut Document, id: Option<BlockId>) {
        let prev = std::mem::replace(&mut self.editing, id);
        if prev != id {
            self.edit_size = match id.and_then(|id| doc.find_block(id)).map(|(_, e)| &e.kind) {
                Some(BlockKind::Latex { src, .. }) => latex::natural_size(src),
                _ => None,
            };
        }
        if let Some(old) = prev.filter(|p| Some(*p) != id)
            && let Some((_, e)) = doc.find_block(old)
            && match &e.kind {
                BlockKind::Text { text, .. } => text.trim().is_empty(),
                BlockKind::Latex { src, .. } => src.trim().is_empty(),
                BlockKind::Pdf { .. } | BlockKind::Audio { .. } | BlockKind::Page(_) | BlockKind::Shape { .. } => false,
            }
        {
            doc.remove_block(old);
        }
    }

    /// The text of a block kind that is edited as a string.
    pub fn edit_text(kind: &BlockKind) -> Option<&str> {
        match kind {
            BlockKind::Text { text, .. } => Some(text),
            BlockKind::Latex { src, .. } => Some(src),
            _ => None,
        }
    }

    /// Writes the text typed into the block being edited, resizing a formula to its new natural size.
    pub fn commit_text(&mut self, doc: &mut Document, typed: &str) {
        let Some((_, el)) = self.editing.and_then(|id| doc.find_block(id)) else { return };
        if Self::edit_text(&el.kind).is_none_or(|t| t == typed) {
            return;
        }
        let (id, rect, kind) = (el.id, el.rect, el.kind.clone());
        // shortcut: the box text is a plain last-writer-wins string; a yrs Text type would merge concurrent edits.
        let kind = match kind {
            BlockKind::Text { size, color, .. } => BlockKind::Text { text: typed.to_owned(), size, color },
            BlockKind::Latex { color, .. } => {
                if let Some(r) = latex::edited_rect(rect, &mut self.edit_size, typed) {
                    doc.set_rect(&ElementHandle::Block(id), r);
                }
                BlockKind::Latex { src: typed.to_owned(), color }
            }
            k => k,
        };
        doc.set_kind(id, kind);
    }

    /// Fits a text block's height to its measured layout; true when it changed.
    pub fn fit_height(&self, doc: &mut Document, id: BlockId, h: f32) -> bool {
        let Some((_, el)) = doc.find_block(id) else { return false };
        let mut rect = el.rect;
        if (rect[3] - h).abs() <= 0.01 {
            return false;
        }
        rect[3] = h;
        doc.set_rect(&ElementHandle::Block(id), rect);
        true
    }

    /// The resize handles the selection offers: sides for width-only elements, corners for the rest, none when the size is fixed.
    pub fn handles(&self, doc: &Document) -> &'static [Handle] {
        if self.point_editing(doc).is_some() {
            return &[];
        }
        let Some((e, _)) = self.selected_rect(doc).filter(|(e, _)| !fixed_size(doc, e)) else { return &[] };
        match &e {
            _ if matches!(shape_of(doc, &e), Some(Shape::Line(_))) => &CORNERS,
            _ if shape_of(doc, &e).is_some() => &ALL,
            ElementHandle::Block(id) if is_text_like(doc, *id) => &SIDES,
            _ => &CORNERS,
        }
    }

    pub fn delete_selected(&mut self, doc: &mut Document) {
        if let Some((e, _)) = self.selected_rect(doc) {
            doc.remove(&e);
        }
        let mut group: Vec<_> = std::mem::take(&mut self.group).into_iter().filter(|e| self.fresh(doc, e)).collect();
        // Removing a stroke shifts the later ones in its layer down, so the highest index goes first.
        group.sort_by_key(|e| std::cmp::Reverse(if let ElementHandle::Stroke { index, .. } = e { i64::from(*index) } else { -1 }));
        group.iter().for_each(|e| doc.remove(e));
        self.group_drag = None;
        self.selected = None;
        self.set_editing(doc, None);
        self.drag = None;
    }

    fn fresh(&self, doc: &Document, e: &ElementHandle) -> bool {
        // A remote update can reorder stroke indices, so a stroke handle only holds within one epoch.
        !matches!(e, ElementHandle::Stroke { .. }) || self.selected_epoch == doc.epoch()
    }

    /// The rect to draw: the in-progress drag overrides the document.
    pub fn rect(&self, doc: &Document, e: &ElementHandle) -> Option<[f32; 4]> {
        match &self.drag {
            Some(d) if d.target == *e => Some(d.rect),
            _ => doc.bounds(e),
        }
    }

    /// `rect` for a block already in hand, skipping the document lookup.
    /// Re-flows pages and writes their origins and heights into `doc`; true when it changed.
    pub fn settle(&self, doc: &mut Document) -> bool {
        self.flow.sync(doc, |b| self.block_rect(b))
    }

    pub fn block_rect(&self, b: &Block) -> [f32; 4] {
        match (&self.drag, self.group_drag) {
            (Some(Drag { target: ElementHandle::Block(id), rect, .. }), _) if *id == b.id => *rect,
            (_, Some((_, d))) if d != [0.0; 2] && self.group.contains(&ElementHandle::Block(b.id)) => [b.rect[0] + d[0], b.rect[1] + d[1], b.rect[2], b.rect[3]],
            _ => b.rect,
        }
    }

    /// Whether a group drag has moved the group; the toolbar keeps its last state meanwhile.
    pub fn group_moving(&self) -> bool {
        self.group_drag.is_some_and(|g| g.1 != [0.0; 2])
    }

    /// The elements selected together, or caught so far by a sweep in progress.
    pub fn group(&self) -> &[ElementHandle] {
        &self.group
    }

    /// The box around the group, moved along with a drag in progress.
    pub fn group_rect(&self, doc: &Document) -> Option<[f32; 4]> {
        let d = self.group_drag.map_or([0.0; 2], |g| g.1);
        let b = self.group.iter().filter(|e| self.fresh(doc, e)).filter_map(|e| doc.bounds(e)).fold(None, |acc: Option<[f32; 4]>, r| {
            Some(acc.map_or([r[0], r[1], r[0] + r[2], r[1] + r[3]], |a| [a[0].min(r[0]), a[1].min(r[1]), a[2].max(r[0] + r[2]), a[3].max(r[1] + r[3])]))
        })?;
        Some([b[0] + d[0], b[1] + d[1], b[2] - b[0], b[3] - b[1]])
    }

    /// The marquee or lasso being dragged out, as world points.
    pub fn sweep(&self) -> Option<(SelectMode, &[[f32; 2]])> {
        self.sweep.as_ref().map(|s| (self.select_mode, &s.path[..]))
    }

    fn commit_group_drag(&mut self, doc: &mut Document, d: [f32; 2]) {
        if d == [0.0; 2] {
            return;
        }
        let mut items: Vec<_> = std::mem::take(&mut self.group).into_iter().filter(|e| self.fresh(doc, e)).collect();
        // A moved stroke is re-added on top of its layer and the ones after it shift down, so the highest index goes first
        // and the moved strokes end up as the last ones of their layer.
        items.sort_by_key(|e| std::cmp::Reverse(if let ElementHandle::Stroke { index, .. } = e { i64::from(*index) } else { -1 }));
        let mut strokes: Vec<(LayerId, u32)> = Vec::new();
        for e in items {
            let Some(r) = doc.bounds(&e) else { continue };
            match doc.set_rect(&e, [r[0] + d[0], r[1] + d[1], r[2], r[3]]) {
                Some(ElementHandle::Stroke { layer, .. }) => match strokes.iter_mut().find(|s| s.0 == layer) {
                    Some(s) => s.1 += 1,
                    None => strokes.push((layer, 1)),
                },
                Some(e) => {
                    let e = self.rehang(doc, e);
                    self.group.push(e);
                }
                None => {}
            }
        }
        for (layer, k) in strokes {
            let n = doc.layers().iter().find(|l| l.id == layer).map_or(0, |l| l.strokes());
            self.group.extend((n.saturating_sub(k)..n).map(|index| ElementHandle::Stroke { layer, index }));
        }
        self.selected_epoch = doc.epoch();
    }

    /// The selection and its rect; `None` once it no longer exists as selected.
    pub fn selected_rect(&self, doc: &Document) -> Option<(ElementHandle, [f32; 4])> {
        let e = self.selected.as_ref().filter(|e| self.fresh(doc, e))?;
        let rect = match (&self.point_drag, e) {
            (Some(pd), ElementHandle::Block(id)) if pd.id == *id => pd.to.1,
            _ => self.rect(doc, e)?,
        };
        Some((e.clone(), rect))
    }

    /// A shape block's geometry to draw, with any drag in progress applied.
    pub fn block_shape(&self, b: &Block) -> Option<(Shape, [f32; 4])> {
        let BlockKind::Shape { shape, .. } = &b.kind else { return None };
        match &self.point_drag {
            Some(pd) if pd.id == b.id => Some(pd.to),
            _ => Some((*shape, self.block_rect(b))),
        }
    }

    /// The shape whose points are being edited; editing ends when the selection moves off it.
    pub fn point_editing(&self, doc: &Document) -> Option<BlockId> {
        let id = self.point_edit?;
        (self.selected == Some(ElementHandle::Block(id)) && shape_of(doc, &ElementHandle::Block(id)).is_some()).then_some(id)
    }

    /// Starts point editing on the selected shape, or ends it.
    pub fn toggle_point_edit(&mut self, doc: &Document) {
        self.point_drag = None;
        self.point_edit = match (&self.selected, self.point_edit) {
            (Some(e @ ElementHandle::Block(id)), None) if shape_of(doc, e).is_some() => Some(*id),
            _ => None,
        };
    }

    /// What the toolbar acts on: the group, else the single selection; strokes come highest index first so removing one keeps the rest valid.
    fn targets(&self, doc: &Document) -> Vec<(ElementHandle, [f32; 4])> {
        let mut t: Vec<_> = if self.group.is_empty() {
            self.selected_rect(doc).into_iter().collect()
        } else {
            self.group.iter().filter(|e| self.fresh(doc, e)).filter_map(|e| Some((e.clone(), doc.bounds(e)?))).collect()
        };
        t.sort_by_key(|(e, _)| std::cmp::Reverse(if let ElementHandle::Stroke { index, .. } = e { i64::from(*index) } else { -1 }));
        t
    }

    /// Puts back the handles of the targets after an edit that may have moved them.
    fn retarget(&mut self, doc: &Document, next: Vec<ElementHandle>) {
        if self.group.is_empty() {
            self.selected = next.into_iter().next().or(self.selected.take());
        } else {
            self.group = next;
        }
        self.selected_epoch = doc.epoch();
    }

    /// The toolbar's targets without their rects, for the per-frame checks.
    fn target_handles<'a>(&'a self, doc: &'a Document) -> impl Iterator<Item = &'a ElementHandle> + 'a {
        let single = self.selected.as_ref().filter(|e| self.group.is_empty() && doc.bounds(e).is_some());
        self.group.iter().chain(single).filter(move |e| self.fresh(doc, e))
    }

    /// Whether every target is filled, when all are shapes that can be (closed).
    pub fn fill_ui(&self, doc: &Document) -> Option<bool> {
        let mut on = None;
        for e in self.target_handles(doc) {
            let ElementHandle::Block(id) = e else { return None };
            let Some((_, Block { kind: BlockKind::Shape { shape, filled, .. }, .. })) = doc.find_block(*id) else { return None };
            if !shape.closed() {
                return None;
            }
            on = Some(on.unwrap_or(true) && *filled);
        }
        on
    }

    pub fn toggle_fill(&mut self, doc: &mut Document) {
        let Some(on) = self.fill_ui(doc) else { return };
        for (e, _) in self.targets(doc) {
            let ElementHandle::Block(id) = e else { continue };
            if let Some((_, Block { kind: BlockKind::Shape { shape, color, size, dashed, .. }, .. })) = doc.find_block(id) {
                let kind = BlockKind::Shape { shape: *shape, color: *color, size: *size, dashed: *dashed, filled: !on };
                doc.set_kind(id, kind);
            }
        }
    }

    /// A pen or finger tap; the second of two quick ones on a shape edits its points.
    pub fn double_tap(&mut self, doc: &Document, pos: [f32; 2], now: Instant) {
        let near = |(t, p): (Instant, [f32; 2])| now.duration_since(t) <= DOUBLE_TAP && (pos[0] - p[0]).hypot(pos[1] - p[1]) <= DOUBLE_TAP_SLOP_PX;
        if self.last_tap.replace((now, pos)).is_some_and(near) {
            self.last_tap = None;
            self.edit_points_at(doc, pos);
        }
    }

    /// Selects the shape under `pos` and starts editing its points, with the select tool.
    pub fn edit_points_at(&mut self, doc: &Document, pos: [f32; 2]) {
        if self.tool != Tool::Select || self.point_editing(doc).is_some() {
            return;
        }
        let world = self.camera.screen_to_world(pos);
        if let Some(e @ ElementHandle::Block(id)) = doc.hit(world, STROKE_HIT_PX / self.camera.zoom, true, |_| true)
            && shape_of(doc, &e).is_some()
        {
            self.selected = Some(e);
            self.selected_epoch = doc.epoch();
            self.drag = None;
            self.point_drag = None;
            self.point_edit = Some(id);
        }
    }

    /// World positions of the editable points of the shape being edited.
    pub fn point_handles(&self, doc: &Document) -> Vec<[f32; 2]> {
        let Some(id) = self.point_editing(doc) else { return Vec::new() };
        doc.find_block(id).and_then(|(_, b)| self.block_shape(b)).map_or_else(Vec::new, |(shape, rect)| shape.vertices(rect))
    }

    fn point_pointer(&mut self, doc: &mut Document, phase: Phase, world: [f32; 2]) -> bool {
        match phase {
            Phase::Started if self.drag.is_none() => {
                let Some(id) = self.point_editing(doc) else { return false };
                let Some((_, Block { kind: BlockKind::Shape { shape, .. }, rect, .. })) = doc.find_block(id) else { return false };
                let reach = HANDLE_HIT_PX / self.camera.zoom;
                let dist = |p: &[f32; 2]| (world[0] - p[0]).hypot(world[1] - p[1]);
                let points = shape.vertices(*rect);
                let Some((index, _)) = points.iter().enumerate().filter(|(_, p)| dist(p) <= reach).min_by(|a, b| dist(a.1).total_cmp(&dist(b.1))) else { return false };
                self.point_drag = Some(PointDrag { id, index, base: (*shape, *rect), to: (*shape, *rect), pinned: None });
                true
            }
            Phase::Moved => {
                let Some(pd) = &mut self.point_drag else { return false };
                pd.to(world);
                true
            }
            Phase::Ended => {
                if self.point_drag.is_none() {
                    return false;
                }
                self.commit_point_drag(doc);
                true
            }
            Phase::Cancelled => self.point_drag.take().is_some(),
            Phase::Started => false,
        }
    }

    /// The strokes being dragged as (layer, index, base, rect), once moved; drawn as previews over the hidden originals.
    pub fn stroke_drags(&self, doc: &Document) -> Vec<(LayerId, u32, [f32; 4], [f32; 4])> {
        if let Some(Drag { target: target @ ElementHandle::Stroke { layer, index }, base, rect, .. }) = &self.drag {
            let live = rect != base && self.selected_rect(doc).is_some_and(|(e, _)| e == *target);
            return if live { vec![(*layer, *index, *base, *rect)] } else { Vec::new() };
        }
        let Some((_, d)) = self.group_drag.filter(|g| g.1 != [0.0; 2]) else { return Vec::new() };
        let strokes = self.group.iter().filter(|e| self.fresh(doc, e)).filter_map(|e| match e {
            ElementHandle::Stroke { layer, index } => doc.bounds(e).map(|b| (*layer, *index, b, [b[0] + d[0], b[1] + d[1], b[2], b[3]])),
            _ => None,
        });
        strokes.collect()
    }

    /// The drag in progress on `e` as (base, rect), once it has moved.
    pub fn drag_of(&self, doc: &Document, e: &ElementHandle) -> Option<([f32; 4], [f32; 4])> {
        if let Some(d) = self.drag.as_ref().filter(|d| d.target == *e && d.rect != d.base) {
            return Some((d.base, d.rect));
        }
        let (_, d) = self.group_drag.filter(|g| g.1 != [0.0; 2] && self.group.contains(e))?;
        let b = doc.bounds(e)?;
        Some((b, [b[0] + d[0], b[1] + d[1], b[2], b[3]]))
    }

    /// The node index and frame-local origin of an element dropped at world `at` on `page`. A space-making element hangs before the
    /// node under `at` (after the last one when `at` is below the text). `own` is the element's id: its current gap is not part of
    /// the layout it is being placed in, so a point inside the gap means the text after it, and positions below it move up by its height.
    fn spot(&self, doc: &Document, page: BlockId, at: [f32; 2], space: bool, own: Option<Id>) -> Option<(usize, [f32; 2])> {
        let (_, Block { kind: BlockKind::Page(p), rect, .. }) = doc.find_block(page)? else { return None };
        let slots = doc.page_slots(page);
        let laid = self.flow.laid(page, p, rect[2], &slots)?;
        let n = laid.paras.len();
        let own = own.and_then(|id| {
            let k = slots.iter().filter(|s| s.gap.is_some()).position(|s| s.id == id)?;
            let s = slots.iter().find(|s| s.id == id)?;
            Some((s.node.min(n), s.gap?, *laid.gaps.get(k)?))
        });
        let mut local = [at[0] - rect[0], at[1] - rect[1]];
        if let Some((_, h, top)) = own.filter(|o| local[1] >= o.2 && local[1] < o.2 + o.1) {
            local[1] = top + h;
        }
        let shift = |idx: usize| own.filter(|o| o.0 < n && o.0 <= idx).map_or(0.0, |o| o.1);
        let idx = laid.hit(local).pos.node;
        if !space {
            return Some((idx, [0.0, laid.node_top(idx) - shift(idx)]));
        }
        if let Some((bottom, gap)) = laid.end().filter(|e| local[1] > e.0) {
            return Some((n, [0.0, bottom + gap - shift(n)]));
        }
        Some((idx, [0.0, laid.node_top(idx) - shift(idx)]))
    }

    fn attach(&self, doc: &mut Document, e: &ElementHandle, page: BlockId, at: [f32; 2], space: bool) -> Option<ElementHandle> {
        let (node, origin) = self.spot(doc, page, at, space, own_id(e))?;
        doc.anchor(e, page, node, origin, space)
    }

    // ponytail: text reflows when the drag is released, not live under the pointer.
    /// After a move or resize an anchored element stays anchored where it touches its page and is released where it no longer does.
    fn rehang(&self, doc: &mut Document, e: ElementHandle) -> ElementHandle {
        let Some((page, space)) = doc.anchored(&e) else { return e };
        let touch = doc.bounds(&e).and_then(|b| match doc.find_block(page)? {
            (_, Block { kind: BlockKind::Page(p), rect, .. }) => p.overlap(*rect, b),
            _ => None,
        });
        let moved = match touch {
            Some(at) => self.attach(doc, &e, page, at, space),
            None => doc.unanchor(&e),
        };
        moved.unwrap_or(e)
    }

    /// The rect the selection toolbar sits by; a page being edited has its own chrome instead.
    pub fn toolbar_rect(&self, doc: &Document) -> Option<[f32; 4]> {
        if self.sweep.is_some() {
            return None;
        }
        if !self.group.is_empty() {
            return self.group_rect(doc);
        }
        let (e, rect) = self.selected_rect(doc)?;
        let page_edit = matches!(e, ElementHandle::Block(id) if self.editing == Some(id) && matches!(doc.find_block(id), Some((_, Block { kind: BlockKind::Page(_), .. }))));
        (!page_edit).then_some(rect)
    }

    /// The anchor state shared by every target; none when any is a page.
    pub fn anchor_ui(&self, doc: &Document) -> Option<AnchorUi> {
        let mut hung = Vec::new();
        for e in self.target_handles(doc) {
            let (h, rect) = match e {
                ElementHandle::Block(id) => match doc.find_block(*id) {
                    Some((_, Block { kind: BlockKind::Page(_), .. })) => return None,
                    b => (b.and_then(|(_, b)| b.anchor.as_ref()).map(|a| a.place.makes_space), b.map(|(_, b)| b.rect)),
                },
                _ => (doc.anchored(e).map(|h| h.1), doc.bounds(e)),
            };
            hung.push((e, h, rect));
        }
        if hung.is_empty() {
            return None;
        }
        let anchored = hung.iter().all(|h| h.1.is_some());
        Some(AnchorUi {
            anchored,
            makes_space: if anchored { hung.iter().all(|h| h.1 == Some(true)) } else { hung.iter().all(|h| matches!(h.0, ElementHandle::Block(_))) },
            can_anchor: anchored || {
                let pages: Vec<_> = doc.layers().iter().filter(|l| l.visible).flat_map(|l| doc.blocks(l.id)).filter_map(|b| if let BlockKind::Page(p) = &b.kind { Some((p, b.rect)) } else { None }).collect();
                hung.iter().all(|(_, h, r)| h.is_some() || r.is_some_and(|r| pages.iter().any(|(p, rect)| p.overlap(*rect, r).is_some())))
            },
        })
    }

    /// Unlinks the targets when all are anchored; otherwise hangs each loose one in the topmost page it touches (blocks make space, strokes do not).
    pub fn toggle_anchor(&mut self, doc: &mut Document) {
        let Some(ui) = self.anchor_ui(doc) else { return };
        let next = self
            .targets(doc)
            .into_iter()
            .map(|(e, rect)| {
                let moved = match doc.anchored(&e) {
                    Some(_) if ui.anchored => doc.unanchor(&e),
                    Some(_) => None,
                    None => page_overlap(doc, rect, own_id(&e)).and_then(|(page, at)| self.attach(doc, &e, page, at, matches!(e, ElementHandle::Block(_)))),
                };
                moved.unwrap_or(e)
            })
            .collect();
        self.retarget(doc, next);
    }

    /// Switches whether the anchored targets reserve room for themselves in the text.
    pub fn toggle_space(&mut self, doc: &mut Document) {
        let Some(ui) = self.anchor_ui(doc).filter(|ui| ui.anchored) else { return };
        let next = self
            .targets(doc)
            .into_iter()
            .map(|(e, rect)| {
                let Some((page, space)) = doc.anchored(&e) else { return e };
                let at = [rect[0] + rect[2] / 2.0, if space { rect[1] + rect[3] / 2.0 } else { rect[1] }];
                self.attach(doc, &e, page, at, !ui.makes_space).unwrap_or(e)
            })
            .collect();
        self.retarget(doc, next);
    }

    pub fn pointer(&mut self, doc: &mut Document, id: u64, phase: Phase, pos: [f32; 2], pressure: f32, predicted: bool) {
        if predicted && self.ruler_owner == Some((false, id)) {
            return;
        }
        let idle = !predicted && self.live.is_none() && self.snapped.is_none() && self.drag.is_none() && self.sweep.is_none() && self.point_drag.is_none();
        if self.ruler_pointer((false, id), phase, pos, idle) {
            return;
        }
        if self.tool == Tool::Pen {
            return self.pen(doc, id, phase, pos, pressure, predicted);
        }
        if predicted {
            return;
        }
        match self.tool {
            Tool::Select => self.select_pointer(doc, phase, pos),
            _ => self.tap_pointer(doc, id, phase, pos),
        }
    }

    /// Routes a pointer that starts on the ruler, or already drags it, to the ruler; true when it took the sample.
    fn ruler_pointer(&mut self, key: (bool, u64), phase: Phase, pos: [f32; 2], can_start: bool) -> bool {
        let world = self.camera.screen_to_world(pos);
        if phase == Phase::Started && can_start && self.ruler_owner.is_none() && self.ruler.begin_drag(world, self.camera.zoom) {
            self.ruler_owner = Some(key);
            return true;
        }
        if self.ruler_owner != Some(key) {
            return false;
        }
        match phase {
            Phase::Started | Phase::Moved => self.ruler.drag_to(world),
            Phase::Ended | Phase::Cancelled => {
                self.ruler.end_drag();
                self.ruler_owner = None;
            }
        }
        true
    }

    /// Shows or hides the ruler, placing it across the middle of a viewport of `size` (screen px).
    pub fn toggle_ruler(&mut self, size: [f32; 2]) {
        if self.ruler.visible {
            self.ruler.hide();
            self.ruler_owner = None;
        } else {
            let (min, max) = self.camera.visible(size);
            self.ruler.show(min, max);
        }
    }

    fn select_pointer(&mut self, doc: &mut Document, phase: Phase, pos: [f32; 2]) {
        let world = self.camera.screen_to_world(pos);
        let zoom = self.camera.zoom;
        if self.point_pointer(doc, phase, world) {
            return;
        }
        if self.sweep_pointer(doc, phase, world) {
            return;
        }
        match phase {
            Phase::Started => {
                if self.drag.is_some() {
                    return;
                }
                let on_handle = self.selected_rect(doc).and_then(|(e, r)| {
                    let (pad, reach) = (SELECT_PAD_PX / zoom, HANDLE_HIT_PX / zoom);
                    let dist = |h: &Handle| {
                        let p = h.position(r, pad);
                        (world[0] - p[0]).hypot(world[1] - p[1])
                    };
                    let nearest = self.handles(doc).iter().filter(|h| dist(h) <= reach).min_by(|a, b| dist(a).total_cmp(&dist(b)))?;
                    Some((e, *nearest))
                });
                let through = self.tap_through_ink;
                let hit = doc.hit(world, STROKE_HIT_PX / zoom, !through, |k| !(through && matches!(k, BlockKind::Shape { .. })));
                // What taps pass through can still be dragged once a sweep has selected it.
                let grabbable = matches!(&hit, Some(e @ ElementHandle::Block(id)) if !is_backdrop(doc, *id) || self.selected.as_ref() == Some(e));
                let pad = SELECT_PAD_PX / zoom;
                let hit = match self.selected_rect(doc) {
                    Some((e, r)) if through && !grabbable && world[0] >= r[0] - pad && world[0] <= r[0] + r[2] + pad && world[1] >= r[1] - pad && world[1] <= r[1] + r[3] + pad => Some(e),
                    _ => hit,
                };
                let (sel, resize) = match on_handle {
                    Some((e, h)) => (Some(e), Some(h)),
                    None => (hit, None),
                };
                // Empty space, or the body of an unselected page or PDF, starts a marquee or lasso over what sits on it.
                let backdrop = match &sel {
                    Some(e @ ElementHandle::Block(id)) if resize.is_none() && self.selected.as_ref() != Some(e) && is_backdrop(doc, *id) => Some(*id),
                    _ => None,
                };
                if sel.is_none() || backdrop.is_some() {
                    self.set_editing(doc, None);
                    (self.selected, self.point_edit) = (None, None);
                    self.selected_epoch = doc.epoch();
                    self.sweep = Some(Sweep { path: vec![world], backdrop });
                    return;
                }
                let block = match &sel {
                    Some(ElementHandle::Block(id)) => Some(*id),
                    _ => None,
                };
                if self.editing != block {
                    self.set_editing(doc, None);
                }
                self.selected_epoch = doc.epoch();
                self.drag = sel.as_ref().and_then(|e| {
                    let base = doc.bounds(e)?;
                    let scale = match e {
                        ElementHandle::Stroke { layer, index } => stroke::scale_range(&doc.stroke(*layer, *index)?),
                        ElementHandle::Ink { page, id } => stroke::scale_range(&doc.ink(*page, *id)?.points),
                        ElementHandle::Block(_) => [0.0, f32::INFINITY],
                    };
                    Some(Drag { target: e.clone(), resize, start: world, base, scale, rect: base })
                });
                self.selected = sel;
                if self.point_edit != block {
                    self.point_edit = None;
                }
            }
            Phase::Moved => {
                let Some(d) = &mut self.drag else { return };
                let (dx, dy) = (world[0] - d.start[0], world[1] - d.start[1]);
                // Pencil taps jitter; without slop a select would re-add the stroke on top.
                if matches!(d.target, ElementHandle::Stroke { .. }) && d.rect == d.base && dx.hypot(dy) * zoom <= TAP_SLOP_PX {
                    return;
                }
                let [x, y, w, h] = d.base;
                let text = matches!(&d.target, ElementHandle::Block(id) if is_text_like(doc, *id));
                d.rect = match d.resize {
                    None => [x + dx, y + dy, w, h],
                    Some(handle) if shape_of(doc, &d.target).is_some() => stretched(d.base, handle, [dx, dy]),
                    Some(handle) => resized(d.base, handle, [dx, dy], text, d.scale),
                };
            }
            Phase::Ended => {
                if let Some(d) = self.drag.take()
                    && d.rect != d.base
                    && self.fresh(doc, &d.target)
                    && let Some(e) = doc.set_rect(&d.target, d.rect)
                {
                    let e = self.rehang(doc, e);
                    if d.resize.is_some()
                        && let ElementHandle::Block(id) = &e
                        && let Some((_, Block { kind: BlockKind::Page(page), .. })) = doc.find_block(*id)
                        && page.preset.is_some()
                    {
                        doc.set_kind(*id, BlockKind::Page(Page { preset: None, ..page.clone() }));
                    }
                    self.selected = Some(e);
                    self.selected_epoch = doc.epoch();
                }
            }
            Phase::Cancelled => self.drag = None,
        }
    }

    /// Sweeping out a selection, and moving the group it made; true when the pointer was theirs.
    fn sweep_pointer(&mut self, doc: &mut Document, phase: Phase, world: [f32; 2]) -> bool {
        let zoom = self.camera.zoom;
        match phase {
            Phase::Started if self.drag.is_none() && self.sweep.is_none() && self.group_drag.is_none() && !self.group.is_empty() => {
                let pad = SELECT_PAD_PX / zoom;
                let on = self.group_rect(doc).is_some_and(|r| world[0] >= r[0] - pad && world[0] <= r[0] + r[2] + pad && world[1] >= r[1] - pad && world[1] <= r[1] + r[3] + pad);
                if on {
                    self.group_drag = Some((world, [0.0; 2]));
                } else {
                    self.group.clear();
                }
                on
            }
            Phase::Moved => {
                if let Some((start, d)) = &mut self.group_drag {
                    *d = [world[0] - start[0], world[1] - start[1]];
                    return true;
                }
                let Some(s) = &mut self.sweep else { return false };
                let last = s.path[s.path.len() - 1];
                let far = |a: [f32; 2], px: f32| (world[0] - a[0]).hypot(world[1] - a[1]) * zoom > px;
                // A tap's jitter never sweeps; past that a lasso keeps a point every couple of pixels.
                if s.path.len() == 1 && !far(last, TAP_SLOP_PX) {
                    return true;
                }
                match self.select_mode {
                    SelectMode::Rect => {
                        s.path.truncate(1);
                        s.path.push(world);
                    }
                    SelectMode::Lasso if far(last, 2.0) => s.path.push(world),
                    SelectMode::Lasso => return true,
                }
                self.group = swept(doc, self.select_mode, &s.path);
                self.selected_epoch = doc.epoch();
                true
            }
            Phase::Ended => {
                if let Some((_, d)) = self.group_drag.take() {
                    self.commit_group_drag(doc, d);
                    return true;
                }
                let Some(s) = self.sweep.take() else { return false };
                // Whatever hangs in a swept page moves with it.
                let pages: Vec<BlockId> = self.group.iter().filter_map(|e| if let ElementHandle::Block(id) = e { Some(*id) } else { None }).collect();
                self.group.retain(|e| !doc.anchored(e).is_some_and(|(p, _)| pages.contains(&p)));
                match self.group.len() {
                    0 => self.selected = s.backdrop.map(ElementHandle::Block),
                    1 => self.selected = self.group.pop(),
                    _ => {}
                }
                true
            }
            Phase::Cancelled => {
                if self.sweep.take().is_some() {
                    self.group.clear();
                    return true;
                }
                self.group_drag.take().is_some()
            }
            Phase::Started => false,
        }
    }

    fn tap_pointer(&mut self, doc: &mut Document, id: u64, phase: Phase, pos: [f32; 2]) {
        match phase {
            Phase::Started => self.tap = Some((id, pos)),
            Phase::Moved => {
                if self.tap.is_some_and(|(i, p)| i == id && (pos[0] - p[0]).hypot(pos[1] - p[1]) > TAP_SLOP_PX) {
                    self.tap = None;
                }
            }
            Phase::Cancelled => self.tap = None,
            Phase::Ended => {
                if self.tap.take().is_none_or(|(i, _)| i != id) {
                    return;
                }
                let world = self.camera.screen_to_world(pos);
                let tool = self.tool;
                let hit = doc.hit(world, 0.0, false, |k| match k {
                    BlockKind::Text { .. } => tool == Tool::Text,
                    BlockKind::Latex { .. } => tool == Tool::Latex,
                    BlockKind::Page(_) => tool == Tool::Page,
                    BlockKind::Pdf { .. } | BlockKind::Audio { .. } | BlockKind::Shape { .. } => false,
                });
                let id = match hit {
                    Some(ElementHandle::Block(id)) => Some(id),
                    _ => {
                        let layer = self.target_layer(doc);
                        let (size, kind) = match tool {
                            Tool::Latex => ([140.0, 44.0], BlockKind::Latex { src: String::new(), color: 0 }),
                            Tool::Page => {
                                let page = Page::custom();
                                ([680.0, page.page_h], BlockKind::Page(page))
                            }
                            _ => ([240.0, 32.0], BlockKind::Text { text: String::new(), size: 24.0, color: 0 }),
                        };
                        doc.add_block(layer, [world[0], world[1], size[0], size[1]], kind)
                    }
                };
                self.selected = id.map(ElementHandle::Block);
                self.edit_at = Some(world);
                self.set_editing(doc, id);
            }
        }
    }
}
