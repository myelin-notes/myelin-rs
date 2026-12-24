use super::transform::{Grip, MIN_SCALE, Similarity};
use super::*;
use crate::{
    blocks::{flag, page::layout::Laid},
    ink::StrokeDrag,
    palette::{self, SwatchTool},
};
use myelin_core::block::{OutputEdit, OutputPlacement};
use myelin_core::doc::PaintRun;
use myelin_core::transform::{Affine, Transform};

pub const THICKNESS: std::ops::RangeInclusive<f32> = 1.0..=60.0;

pub(super) enum AnchorSite {
    Text(BlockId, [f32; 2]),
    Pdf(BlockId, Id),
}

/// `Session::attach` for a loose stroke, against a layout taken before the batch.
fn hang_stroke(
    doc: &mut Document,
    e: &ElementHandle,
    page: BlockId,
    at: [f32; 2],
    laid: &Laid,
) -> Option<ElementHandle> {
    let rect = doc.find_block(page)?.1.rect;
    let at = doc.frame_point(page, at)?;
    let hang = laid.hang_at([at[0] - rect[0], at[1] - rect[1]]);
    doc.anchor(e, page, hang, [0.0, laid.node_top(hang.node)], false)
}

pub(super) fn anchor_site(
    doc: &Document,
    target: Option<&ElementHandle>,
    rect: [f32; 4],
) -> Option<AnchorSite> {
    for layer in doc
        .layers()
        .iter()
        .rev()
        .filter(|layer| layer.visible && (target.is_none() || !doc.layer_locked(layer.id)))
    {
        let blocks: HashMap<_, _> = doc
            .blocks(layer.id)
            .iter()
            .filter(|block| matches!(block.kind, BlockKind::Page(_) | BlockKind::Pdf { .. }))
            .map(|block| (block.id, block))
            .collect();
        for run in layer.paint_order().into_iter().rev() {
            let PaintRun::Block(id) = run else {
                continue;
            };
            let Some(block) = blocks.get(&id) else {
                continue;
            };
            if target.is_some_and(|target| {
                Some(id) == own_id(target) || doc.is_locked(&ElementHandle::Block(id))
            }) {
                continue;
            }
            let rect = match block.affine() {
                Some(affine) => match affine.inverse() {
                    Some(inverse) => inverse.bounds(rect),
                    None => continue,
                },
                None => rect,
            };
            if let BlockKind::Page(page) = &block.kind
                && let Some(at) = page.overlap(block.rect, rect)
            {
                return Some(AnchorSite::Text(
                    id,
                    block.affine().map_or(at, |a| a.apply(at)),
                ));
            }
            if !matches!(block.kind, BlockKind::Pdf { .. }) {
                continue;
            }
            let Some(frame) = doc.pdf_frame(id, block.rect) else {
                continue;
            };
            for ([x, y, w, h], page) in frame.rects.into_iter().zip(frame.pages) {
                let touches = if target.is_none() {
                    within([x, y, w, h], [rect[0], rect[1]], 0.)
                } else {
                    rect[0] < x + w
                        && rect[0] + rect[2] > x
                        && rect[1] < y + h
                        && rect[1] + rect[3] > y
                };
                if touches {
                    return Some(AnchorSite::Pdf(id, page.id));
                }
            }
        }
    }
    None
}

fn selection_bounds(doc: &Document, block: &Block, rect: [f32; 4]) -> [f32; 4] {
    if matches!(block.kind, BlockKind::Pdf { .. }) {
        doc.pdf_display_rect(block.id, rect).unwrap_or(rect)
    } else {
        rect
    }
}

/// The stored placement of a PDF whose shown bounds went from `base` to `to`.
fn pdf_placement(stored: [f32; 4], base: [f32; 4], to: [f32; 4]) -> [f32; 4] {
    let scaled = |i: usize| stored[i] * (to[i] / base[i]);
    [to[0], to[1], scaled(2), scaled(3)]
}

/// A marquee or lasso being dragged out, in world space; a marquee keeps only its two corners.
pub(super) struct Sweep {
    path: Vec<[f32; 2]>,
    /// The unselected page or PDF it started on, which a sweep that catches nothing selects instead.
    backdrop: Option<BlockId>,
}

pub(super) fn anchored_geometry(
    doc: &Document,
    page: BlockId,
    id: Id,
) -> Option<stroke::Geometry> {
    if let Some(ink) = doc.ink(page, id) {
        return Some(ink.geometry());
    }
    doc.pdf_ink_target(page, id)?;
    doc.world_ink_of(page, id)
        .map(|ink| world_ink_geometry(&ink))
}

/// The colour byte of a stroke or shape.
fn ink_byte_of(doc: &Document, e: &ElementHandle) -> Option<u8> {
    let first = |geometry: stroke::Geometry| geometry.samples().next().map(|p| p.color);
    match e {
        ElementHandle::Stroke { layer, index } => first(doc.display_stroke(*layer, *index)?),
        ElementHandle::Ink { page, id } => first(anchored_geometry(doc, *page, *id)?),
        ElementHandle::Block(id) => match doc.find_block(*id)? {
            (
                _,
                Block {
                    kind: BlockKind::Shape { color, .. },
                    ..
                },
            ) => u8::try_from(*color).ok(),
            _ => None,
        },
    }
}

/// The colour of a text box or formula, restyled only when no ink is selected with it.
fn text_color_of(doc: &Document, e: &ElementHandle) -> Option<u8> {
    let ElementHandle::Block(id) = e else {
        return None;
    };
    match doc.find_block(*id)?.1.kind {
        BlockKind::Text { color, .. } | BlockKind::Latex { color, .. } => {
            u8::try_from(color).ok()
        }
        _ => None,
    }
}

fn is_flag(doc: &Document, id: BlockId) -> bool {
    doc.find_block(id)
        .is_some_and(|(_, b)| matches!(b.kind, BlockKind::Flag { .. }))
}

fn is_image(doc: &Document, e: &ElementHandle) -> bool {
    matches!(e, ElementHandle::Block(id)
        if doc.find_block(*id).is_some_and(|(_, b)| matches!(b.kind, BlockKind::Image(_))))
}

fn is_backdrop(doc: &Document, id: BlockId) -> bool {
    doc.find_block(id)
        .is_some_and(|(_, b)| caps(&b.kind).backdrop)
}

/// The visible strokes and blocks a sweep catches: a marquee whatever its box touches (a page or PDF only when mostly covered), a lasso whatever has its centre inside.
fn swept(
    doc: &Document,
    rects: &HashMap<BlockId, [f32; 4]>,
    mode: SelectMode,
    path: &[[f32; 2]],
    zoom: f32,
) -> Vec<ElementHandle> {
    let min_points = if mode == SelectMode::Lasso { 3 } else { 2 };
    if path.len() < min_points {
        return Vec::new();
    }
    let bb = path.iter().fold(
        [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ],
        |b, p| {
            [
                b[0].min(p[0]),
                b[1].min(p[1]),
                b[2].max(p[0]),
                b[3].max(p[1]),
            ]
        },
    );
    let catches = |[x, y, w, h]: [f32; 4]| match mode {
        SelectMode::Rect => x <= bb[2] && x + w >= bb[0] && y <= bb[3] && y + h >= bb[1],
        SelectMode::Lasso => {
            let c = [x + w / 2.0, y + h / 2.0];
            c[0] >= bb[0]
                && c[0] <= bb[2]
                && c[1] >= bb[1]
                && c[1] <= bb[3]
                && shape::inside(path, c)
        }
    };
    let mut out = Vec::new();
    let fallback = doc.fallback_ink();
    let pdf = doc.pdf_ink();
    let pdf_ink: HashMap<_, _> = pdf.iter().map(|ink| (ink.id, &**ink)).collect();
    let collect = |ink: &myelin_core::doc::FallbackInk| {
        let [x, y, right, bottom] = ink.bounds;
        let handle = ElementHandle::Ink {
            page: ink.page,
            id: ink.id,
        };
        (catches([x, y, right - x, bottom - y]) && !doc.is_locked(&handle)).then_some(handle)
    };
    for l in doc
        .layers()
        .iter()
        .filter(|l| l.visible && !doc.layer_locked(l.id))
    {
        let blocks: HashMap<_, _> = doc.blocks(l.id).iter().map(|b| (b.id, b)).collect();
        for run in l.paint_order() {
            let b = match run {
                PaintRun::Strokes(range) => {
                    for index in range {
                        let s = l.stroke_bounds()[index as usize];
                        if s.iter().all(|v| v.is_finite())
                            && catches([s[0], s[1], s[2] - s[0], s[3] - s[1]])
                        {
                            let e = ElementHandle::Stroke { layer: l.id, index };
                            if !doc.is_locked(&e) {
                                out.push(e);
                            }
                        }
                    }
                    continue;
                }
                PaintRun::Block(id) => blocks[&id],
                PaintRun::Ink(frame, ids) => {
                    let page = matches!(blocks[&frame].kind, BlockKind::Page(_));
                    for &id in ids.iter() {
                        if page {
                            let e = ElementHandle::Ink { page: frame, id };
                            if doc.bounds(&e).is_some_and(|r| catches(r)) && !doc.is_locked(&e)
                            {
                                out.push(e);
                            }
                        } else {
                            out.extend(pdf_ink.get(&id).copied().and_then(collect));
                        }
                    }
                    continue;
                }
            };
            let e = ElementHandle::Block(b.id);
            let rect = rects.get(&b.id).copied().unwrap_or(b.rect);
            let affine = b.affine_at(rect, b.transform);
            let bounds = if matches!(b.kind, BlockKind::Flag { .. }) {
                let [x, y] = [rect[0], rect[1]];
                let [x, y] = affine.map_or([x, y], |a| a.apply([x, y]));
                flag::bounds([x, y, 0.0, 0.0], zoom)
            } else {
                let bounds = selection_bounds(doc, b, rect);
                affine.map_or(bounds, |a| a.bounds(bounds))
            };
            // An overflowing transform has no box to catch.
            if !bounds.iter().all(|v| v.is_finite()) {
                continue;
            }
            // A marquee over things on a page or PDF only takes the backdrop too once it covers most of it.
            let covered = mode == SelectMode::Lasso || !is_backdrop(doc, b.id) || {
                let [x, y, w, h] = bounds;
                let overlap =
                    |lo: f32, hi: f32, a: f32, b: f32| (hi.min(b) - lo.max(a)).max(0.0);
                overlap(x, x + w, bb[0], bb[2]) * overlap(y, y + h, bb[1], bb[3]) > w * h * 0.5
            };
            if covered && catches(bounds) && !doc.is_locked(&e) {
                out.push(e);
            }
        }
        out.extend(
            fallback
                .iter()
                .map(|ink| &**ink)
                .filter(|ink| ink.layer == l.id)
                .filter_map(collect),
        );
    }
    out
}

/// A preset page in vertical layout keeps its paper size.
fn fixed_size(doc: &Document, e: &ElementHandle) -> bool {
    let ElementHandle::Block(id) = e else {
        return false;
    };
    matches!(
        doc.find_block(*id),
        Some((
            _,
            Block {
                kind: BlockKind::Page(Page {
                    preset: Some(_),
                    layout: Layout::Vertical,
                    ..
                }),
                ..
            }
        ))
    )
}

/// What the selection toolbar shows for an element that can hang in a page's text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AnchorUi {
    /// False for point markers such as flags, which never reserve room.
    pub spaceable: bool,
    pub anchored: bool,
    pub makes_space: bool,
    pub can_anchor: bool,
}

/// Gap between an element and its selection outline, and so its handles, in screen px.
pub const SELECT_PAD_PX: f32 = 4.0;
const HANDLE_HIT_PX: f32 = 10.0;
const HANDLE_TOUCH_PX: f32 = 22.0;
/// Smallest side of the body that wins over a handle: a press on it moves.
const MOVE_CORE_PX: f32 = 12.0;
const MOVE_CORE_TOUCH_PX: f32 = 24.0;
/// Below this on screen a box only offers its corners.
const COMPACT_PX: f32 = 44.0;
const MIN_PAGE_W: f32 = 240.0;
const STROKE_HIT_PX: f32 = 6.0;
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
        [
            rect[0] + rect[2] * fx + (2.0 * fx - 1.0) * pad,
            rect[1] + rect[3] * fy + (2.0 * fy - 1.0) * pad,
        ]
    }
}

const CORNERS: [Handle; 4] = [
    Handle::TopLeft,
    Handle::TopRight,
    Handle::BottomLeft,
    Handle::BottomRight,
];
const SIDES: [Handle; 2] = [Handle::Left, Handle::Right];
const ATTACHED_CARD: [Handle; 3] = [Handle::Right, Handle::Bottom, Handle::BottomRight];
const ALL: [Handle; 8] = [
    Handle::TopLeft,
    Handle::Top,
    Handle::TopRight,
    Handle::Left,
    Handle::Right,
    Handle::BottomLeft,
    Handle::Bottom,
    Handle::BottomRight,
];

/// A handle drag of `base` by `d`, both in layout units. Sides stretch one axis; corners keep the
/// aspect unless shift frees them, which ink, formulas, audio and PDFs never do.
fn handle_drag(
    kind: Option<&BlockKind>,
    base: [f32; 4],
    handle: Handle,
    d: [f32; 2],
    range: [f32; 2],
    shift: bool,
) -> [f32; 4] {
    let locked = matches!(
        kind,
        None | Some(BlockKind::Latex { .. } | BlockKind::Audio { .. } | BlockKind::Pdf { .. })
    );
    let rect = match kind {
        Some(BlockKind::Page(_)) => return resized(base, handle, d, true, range),
        _ if handle.at().contains(&0.5) || (shift && !locked) => stretched(base, handle, d),
        _ => resized(base, handle, d, false, range),
    };
    match kind {
        Some(BlockKind::CodeOutput { .. }) => {
            kept_above(rect, handle, myelin_core::code::MIN_SIZE)
        }
        Some(BlockKind::Widget { .. }) => {
            kept_above(rect, handle, crate::blocks::widget::MIN_SIZE)
        }
        Some(BlockKind::Text { .. }) => kept_above(rect, handle, [MIN_W, 1.0]),
        _ => rect,
    }
}

/// `rect` grown back to `min`, the edge opposite `handle` staying put.
fn kept_above([x, y, w, h]: [f32; 4], handle: Handle, min: [f32; 2]) -> [f32; 4] {
    let [sx, sy] = handle.at().map(|f| f * 2.0 - 1.0);
    let (nw, nh) = (w.max(min[0]), h.max(min[1]));
    [
        if sx < 0.0 { x + w - nw } else { x },
        if sy < 0.0 { y + h - nh } else { y },
        nw,
        nh,
    ]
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

/// The map of ink stretched from `handle` along each axis of `boxed`, never mirrored: an axis stops
/// at the pin's `MIN_SCALE` of its drawn size.
fn stretch(boxed: [f32; 4], handle: Handle, d: [f32; 2], scaled: [f32; 2]) -> Option<Affine> {
    let [x, y, w, h] = boxed;
    let at = handle.at();
    let by = [(w, 0), (h, 1)].map(|(len, i)| {
        let s = at[i] * 2.0 - 1.0;
        if s == 0.0 {
            return 1.0;
        }
        (1.0 + s * d[i] / len.max(1e-3)).max(MIN_SCALE / scaled[i].max(1e-6))
    });
    let anchor = [x + w * (1.0 - at[0]), y + h * (1.0 - at[1])];
    Transform::new([0.0; 2], by, 0.0)?.around(anchor)
}

/// `base` dragged by `d` from `handle`, the opposite edge or corner staying put. Width-only elements stretch sideways; the rest keep their aspect.
fn resized(
    base: [f32; 4],
    handle: Handle,
    d: [f32; 2],
    width_only: bool,
    scale: [f32; 2],
) -> [f32; 4] {
    let [x, y, w, h] = base;
    let [sx, sy] = handle.at().map(|f| f * 2.0 - 1.0);
    if width_only {
        let nw = (w + sx * d[0]).max(MIN_PAGE_W);
        return [if sx < 0.0 { x + w - nw } else { x }, y, nw, h];
    }
    let s = ((w + sx * d[0]) / w.max(1e-3))
        .max((h + sy * d[1]) / h.max(1e-3))
        .max(MIN_W / w.max(1e-3));
    let s = s.max(scale[0]).min(scale[1]);
    let (nw, nh) = (w * s, h * s);
    [
        if sx < 0.0 { x + w - nw } else { x },
        if sy < 0.0 { y + h - nh } else { y },
        nw,
        nh,
    ]
}

pub(super) struct Drag {
    target: ElementHandle,
    /// The block's transform at grab, which resizes are measured through.
    affine: Option<Affine>,
    resize: Option<Handle>,
    /// Turned ink at grab: its rotation and the box along its own axes.
    turned: Option<(Affine, [f32; 4])>,
    /// How far ink's own axes are already scaled, which bounds how far a stretch may shrink them.
    scaled: [f32; 2],
    /// The world map of ink being stretched, which `rect` alone cannot describe.
    pub(super) map: Option<Affine>,
    start: [f32; 2],
    base: [f32; 4],
    scale: [f32; 2],
    /// Uncommitted rect: pointer moves never write the document.
    rect: [f32; 4],
    /// A press on an already selected text, formula or page, which enters its edit mode if released without moving.
    click_edit: bool,
}

/// The one pointer gesture in flight; the rects it holds are uncommitted, so moves never write the document.
#[derive(Default)]
pub(super) enum Gesture {
    #[default]
    Idle,
    Drag(Drag),
    Sweep(Sweep),
    /// A move or scale of the group, or a rotation of the selection.
    Group {
        start: [f32; 2],
        grip: Grip,
        by: Similarity,
        locked: Vec<ElementHandle>,
    },
    Vertex(PointDrag),
}

impl Gesture {
    /// The base and current rect of a handle or body drag on `e`, and the map of an ink stretch.
    pub(super) fn dragged(
        &self,
        e: &ElementHandle,
    ) -> Option<([f32; 4], [f32; 4], Option<Affine>)> {
        match self {
            Self::Drag(d) if d.target == *e => Some((d.base, d.rect, d.map)),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Selection {
    pub gesture: Gesture,
    /// Two or more elements selected together; `Session::selected` is then empty.
    pub group: Vec<ElementHandle>,
    pub point_edit: Option<BlockId>,
    epoch: u64,
}

impl Selection {
    pub fn is_idle(&self) -> bool {
        matches!(self.gesture, Gesture::Idle)
    }

    pub fn take_vertex(&mut self) -> Option<PointDrag> {
        match std::mem::take(&mut self.gesture) {
            Gesture::Vertex(pd) => Some(pd),
            other => {
                self.gesture = other;
                None
            }
        }
    }

    // A remote update can reorder stroke indices, so a stroke handle only holds within one epoch.
    pub fn stamp(&mut self, doc: &Document) {
        self.epoch = doc.epoch();
    }

    pub(super) fn fresh(&self, doc: &Document, e: &ElementHandle) -> bool {
        !matches!(e, ElementHandle::Stroke { .. }) || self.epoch == doc.epoch()
    }

    /// The group gesture as it applies to `element`, unless locked or left alone.
    pub(super) fn group_by(&self, element: &ElementHandle) -> Option<Similarity> {
        match &self.gesture {
            Gesture::Group { locked, by, .. }
                if *by != Similarity::IDENTITY && !locked.contains(element) =>
            {
                (self.group.is_empty() || self.group.contains(element)).then_some(*by)
            }
            _ => None,
        }
    }
}

fn within(r: [f32; 4], p: [f32; 2], pad: f32) -> bool {
    p[0] >= r[0] - pad
        && p[0] <= r[0] + r[2] + pad
        && p[1] >= r[1] - pad
        && p[1] <= r[1] + r[3] + pad
}

impl Session {
    pub(crate) fn select(&mut self, doc: &Document, e: Option<ElementHandle>) {
        self.selected = e;
        self.sel.stamp(doc);
    }

    /// The resize handles the selection offers: corners for a group, none when the size is fixed.
    pub fn handles(&self, doc: &Document) -> &'static [Handle] {
        if self.point_editing(doc).is_some() {
            return &[];
        }
        if !self.sel.group.is_empty() {
            let any = !matches!(self.sel.gesture, Gesture::Sweep(_))
                && self.sel.group.iter().any(|e| !doc.is_locked(e));
            return if any { &CORNERS } else { &[] };
        }
        let Some((e, _)) = self.selected_rect(doc).filter(|(e, _)| {
            !doc.is_locked(e)
                && !fixed_size(doc, e)
                && !matches!(e, ElementHandle::Ink { page, id }
                        if doc.pdf_ink_target(*page, *id).is_none()
                            && doc.fallback_ink_layer(*page, *id).is_some())
        }) else {
            return &[];
        };
        let all: &[Handle] = match &e {
            ElementHandle::Block(id) => match doc.find_block(*id).map(|(_, b)| &b.kind) {
                Some(BlockKind::Flag { .. }) => &[],
                Some(BlockKind::Image(_) | BlockKind::Text { .. }) => &ALL,
                Some(BlockKind::CodeOutput { source, .. })
                    if source.placement() == OutputPlacement::Attached =>
                {
                    &ATTACHED_CARD
                }
                Some(BlockKind::Shape {
                    shape: Shape::Line(_),
                    ..
                }) => &CORNERS,
                Some(
                    BlockKind::CodeOutput { .. }
                    | BlockKind::Widget { .. }
                    | BlockKind::Shape { .. },
                ) => &ALL,
                Some(BlockKind::Page(_)) => &SIDES,
                _ => &CORNERS,
            },
            _ => &ALL,
        };
        let compact = self
            .outline(doc)
            .is_some_and(|o| o.size().iter().any(|s| s * self.camera.zoom < COMPACT_PX));
        if compact && all.len() == ALL.len() {
            &CORNERS
        } else {
            all
        }
    }

    pub(crate) fn selected_lock(&self, doc: &Document) -> Option<(ElementHandle, bool)> {
        let (e, _) = self.selected_rect(doc)?;
        let inherited = match &e {
            ElementHandle::Block(id) => doc
                .find_block(*id)
                .is_some_and(|(layer, _)| doc.layer_locked(layer)),
            ElementHandle::Stroke { layer, .. } => doc.layer_locked(*layer),
            ElementHandle::Ink { page, id } => doc.fallback_ink_layer(*page, *id).map_or_else(
                || doc.is_locked(&ElementHandle::Block(*page)),
                |layer| doc.layer_locked(layer),
            ),
        };
        if inherited {
            return None;
        }
        let locked = doc.is_locked(&e);
        Some((e, locked))
    }

    pub(crate) fn can_delete_selected(&self, doc: &Document) -> bool {
        self.target_handles(doc).any(|e| !doc.is_locked(e))
    }

    pub fn delete_selected(&mut self, doc: &mut Document) {
        if !self.can_delete_selected(doc) {
            return;
        }
        super::clipboard::remove_all(doc, self.targets(doc).into_iter().map(|(e, _)| e));
        self.sel.group.clear();
        self.selected = None;
        self.set_editing(doc, None);
        if matches!(self.sel.gesture, Gesture::Drag(_) | Gesture::Group { .. }) {
            self.sel.gesture = Gesture::Idle;
        }
    }

    pub(super) fn base_rect(&self, b: &Block) -> [f32; 4] {
        self.output_rects.get(&b.id).copied().unwrap_or(b.rect)
    }

    /// A block's selectable box before its transform, previews included; a PDF's pages can exceed its rect.
    pub(super) fn layout_box(&self, doc: &Document, b: &Block) -> [f32; 4] {
        selection_bounds(doc, b, self.block_rect(b))
    }

    fn base_bounds(&self, doc: &Document, e: &ElementHandle) -> Option<[f32; 4]> {
        match e {
            ElementHandle::Block(id) => {
                let (_, b) = doc.find_block(*id)?;
                Some(selection_bounds(
                    doc,
                    b,
                    self.output_rects.get(id).copied().unwrap_or(b.rect),
                ))
            }
            _ => doc.bounds(e),
        }
    }

    /// The world box of `e` as shown, including the current drag preview.
    pub fn rect(&self, doc: &Document, e: &ElementHandle) -> Option<[f32; 4]> {
        let ElementHandle::Block(id) = e else {
            let bounds = doc.bounds(e)?;
            return Some(
                self.ink_gesture(doc, e)
                    .map_or(bounds, |map| map.bounds(bounds)),
            );
        };
        let block = doc.find_block(*id)?.1;
        let rect = selection_bounds(doc, block, self.block_rect(block));
        let Some(affine) = self.block_affine(block) else {
            return Some(self.shown(doc, e, rect));
        };
        if matches!(block.kind, BlockKind::Flag { .. }) {
            let [x, y] = affine.apply([rect[0], rect[1]]);
            return Some(self.shown(doc, e, [x, y, rect[2], rect[3]]));
        }
        let rect = affine.bounds(rect);
        rect.iter().all(|v| v.is_finite()).then_some(rect)
    }

    /// A flag's rect is its point; what is selected and outlined is the icon around it.
    fn shown(&self, doc: &Document, e: &ElementHandle, rect: [f32; 4]) -> [f32; 4] {
        match e {
            ElementHandle::Block(id) if is_flag(doc, *id) => {
                flag::bounds(rect, self.camera.zoom)
            }
            _ => rect,
        }
    }

    /// The layout rect of a block already in hand, skipping the document lookup.
    pub fn block_rect(&self, b: &Block) -> [f32; 4] {
        let r = self.base_rect(b);
        match &self.sel.gesture {
            Gesture::Drag(Drag {
                target: ElementHandle::Block(id),
                rect,
                base,
                ..
            }) if *id == b.id => match b.kind {
                BlockKind::Pdf { .. } => pdf_placement(b.rect, *base, *rect),
                _ => *rect,
            },
            Gesture::Vertex(pd) if pd.id == b.id => pd.to.1,
            _ => match self.sel.group_by(&ElementHandle::Block(b.id)) {
                Some(by) => by.block(b, r, b.transform).0,
                None => r,
            },
        }
    }

    /// Whether a group gesture has changed anything; the toolbar keeps its last state meanwhile.
    pub fn group_moving(&self) -> bool {
        matches!(self.sel.gesture, Gesture::Group { by, .. } if by != Similarity::IDENTITY)
    }

    /// The elements selected together, or caught so far by a sweep in progress.
    pub fn group(&self) -> &[ElementHandle] {
        &self.sel.group
    }

    pub(super) fn sync_selection_locks(&mut self, doc: &Document) {
        match &mut self.sel.gesture {
            Gesture::Drag(d) if doc.is_locked(&d.target) => self.sel.gesture = Gesture::Idle,
            Gesture::Vertex(pd) if doc.is_locked(&ElementHandle::Block(pd.id)) => {
                self.sel.gesture = Gesture::Idle;
            }
            Gesture::Group { locked, .. } => {
                locked.clear();
                locked.extend(self.sel.group.iter().filter(|e| doc.is_locked(e)).cloned());
            }
            _ => {}
        }
    }

    fn group_drag(&self, doc: &Document, e: &ElementHandle) -> Option<([f32; 4], [f32; 4])> {
        let by = self
            .sel
            .group_by(e)
            .filter(|_| self.sel.fresh(doc, e) && !doc.is_locked(e))?;
        let b = self.base_bounds(doc, e)?;
        Some((b, by.boxed(b)))
    }

    /// The box around the group, moved along with a drag in progress.
    pub fn group_rect(&self, doc: &Document) -> Option<[f32; 4]> {
        let b = self
            .sel
            .group
            .iter()
            .filter(|e| self.sel.fresh(doc, e))
            .filter_map(|e| self.rect(doc, e))
            .fold(None, |acc: Option<[f32; 4]>, r| {
                Some(acc.map_or([r[0], r[1], r[0] + r[2], r[1] + r[3]], |a| {
                    [
                        a[0].min(r[0]),
                        a[1].min(r[1]),
                        a[2].max(r[0] + r[2]),
                        a[3].max(r[1] + r[3]),
                    ]
                }))
            })?;
        Some([b[0], b[1], b[2] - b[0], b[3] - b[1]])
    }

    /// The marquee or lasso being dragged out, as world points.
    pub fn sweep(&self) -> Option<(SelectMode, &[[f32; 2]])> {
        match &self.sel.gesture {
            Gesture::Sweep(s) => Some((self.select_mode, &s.path[..])),
            _ => None,
        }
    }

    fn commit_rect(
        &mut self,
        doc: &mut Document,
        e: &ElementHandle,
        rect: [f32; 4],
        edit: OutputEdit,
    ) -> Option<ElementHandle> {
        if doc.is_locked(e) {
            return None;
        }
        if let ElementHandle::Block(id) = e
            && matches!(
                doc.find_block(*id)?.1.kind,
                BlockKind::CodeOutput { .. } | BlockKind::Widget { .. }
            )
        {
            doc.set_output_rect(*id, rect, edit);
            self.output_rects.remove(id);
            return Some(e.clone());
        }
        let rect = match e {
            ElementHandle::Block(id) => match doc.find_block(*id) {
                Some((_, b)) if matches!(b.kind, BlockKind::Pdf { .. }) => {
                    pdf_placement(b.rect, selection_bounds(doc, b, b.rect), rect)
                }
                _ => rect,
            },
            _ => rect,
        };
        doc.set_rect(e, rect)
    }

    fn commit_group(&mut self, doc: &mut Document, by: Similarity) {
        if by == Similarity::IDENTITY {
            return;
        }
        let items: Vec<_> = std::mem::take(&mut self.sel.group)
            .into_iter()
            .filter(|e| self.sel.fresh(doc, e))
            .collect();
        let turned = by.turn() != 0.0;
        let batched = turned || by.moved().is_some();
        let mut strokes: Vec<(LayerId, Vec<u32>)> = Vec::new();
        let mut inks = Vec::new();
        for e in items.iter().filter(|e| !doc.is_locked(e)) {
            match *e {
                ElementHandle::Ink { page, id } if turned => inks.push((page, id)),
                ElementHandle::Stroke { layer, index } if batched => {
                    match strokes.iter_mut().find(|s| s.0 == layer) {
                        Some(s) => s.1.push(index),
                        None => strokes.push((layer, vec![index])),
                    }
                }
                _ => {}
            }
        }
        // First, while the collected indices hold: releasing ink below shifts them.
        for (layer, mut indices) in strokes {
            indices.sort_unstable();
            indices.dedup();
            match (by.moved(), by.affine()) {
                (Some(d), _) => doc.translate_strokes(layer, &indices, d),
                (None, Some(map)) => doc.transform_strokes(layer, &indices, map),
                (None, None) => 0,
            };
        }
        // Turned ink goes last, so that it rehangs against where everything else landed.
        let (others, turning): (Vec<_>, Vec<_>) = items
            .into_iter()
            .partition(|e| !(turned && matches!(e, ElementHandle::Ink { .. })));
        let items = others.into_iter().chain(turning).map(|e| (e, ())).collect();
        self.sel.group = doc.move_together(items, |doc, e, ()| {
            if doc.is_locked(&e) || (batched && matches!(e, ElementHandle::Stroke { .. })) {
                return Some(e);
            }
            if turned && matches!(e, ElementHandle::Ink { .. }) {
                if let Some(map) = by.affine().filter(|_| !inks.is_empty()) {
                    doc.transform_ink(&std::mem::take(&mut inks), map);
                }
                return Some(self.rehang(doc, e));
            }
            self.commit_one(doc, &e, by)
        });
        self.sel.stamp(doc);
    }

    fn commit_one(
        &mut self,
        doc: &mut Document,
        e: &ElementHandle,
        by: Similarity,
    ) -> Option<ElementHandle> {
        if doc.is_locked(e) {
            return None;
        }
        if by.turn() != 0.0 && !matches!(e, ElementHandle::Block(_)) {
            return self.commit_map(doc, e, by.affine()?);
        }
        let base = self.base_bounds(doc, e)?;
        let mut rect = base;
        let mut edit = OutputEdit::Pin;
        if let ElementHandle::Block(id) = e {
            let (_, b) = doc.find_block(*id)?;
            let (to, t) = by.block(b, rect, b.transform);
            rect = to;
            if t != b.transform {
                let (at, scale) = (Some(t.translation()), Some(t.scale()));
                doc.edit_block_transform(*id, at, scale, Some(t.radians()));
            } else if by.moved().is_none() {
                edit = OutputEdit::Resize;
            }
        } else {
            rect = by.boxed(rect);
        }
        // A turn in place leaves the rect alone, so a concurrent move of it survives.
        if rect.iter().zip(base).all(|(a, b)| (a - b).abs() < 1e-3) {
            return Some(e.clone());
        }
        let e = self.commit_rect(doc, e, rect, edit)?;
        Some(self.rehang(doc, e))
    }

    /// Writes a world map onto a stroke or anchored ink.
    fn commit_map(
        &mut self,
        doc: &mut Document,
        e: &ElementHandle,
        map: Affine,
    ) -> Option<ElementHandle> {
        if doc.is_locked(e) {
            return None;
        }
        match *e {
            ElementHandle::Stroke { layer, index } => {
                doc.transform_strokes(layer, &[index], map);
                Some(e.clone())
            }
            ElementHandle::Ink { page, id } => {
                doc.transform_ink(&[(page, id)], map);
                Some(self.rehang(doc, e.clone()))
            }
            ElementHandle::Block(_) => None,
        }
    }

    /// The selection and its rect; `None` once it no longer exists as selected.
    pub fn selected_rect(&self, doc: &Document) -> Option<(ElementHandle, [f32; 4])> {
        let e = self.selected.as_ref().filter(|e| self.sel.fresh(doc, e))?;
        Some((e.clone(), self.rect(doc, e)?))
    }

    /// A shape block's geometry to draw, with any drag in progress applied.
    pub fn block_shape(&self, b: &Block) -> Option<(Shape, [f32; 4])> {
        let BlockKind::Shape { shape, .. } = &b.kind else {
            return None;
        };
        match &self.sel.gesture {
            Gesture::Vertex(pd) if pd.id == b.id => Some(pd.to),
            _ => Some((*shape, self.block_rect(b))),
        }
    }

    /// The shape whose points are being edited; editing ends when the selection moves off it.
    pub fn point_editing(&self, doc: &Document) -> Option<BlockId> {
        let id = self.sel.point_edit?;
        let e = ElementHandle::Block(id);
        (self.selected.as_ref() == Some(&e)
            && !doc.is_locked(&e)
            && shape_block::of(doc, &e).is_some())
        .then_some(id)
    }

    /// Starts point editing on the selected shape, or ends it.
    pub fn toggle_point_edit(&mut self, doc: &Document) {
        if matches!(self.sel.gesture, Gesture::Vertex(_)) {
            self.sel.gesture = Gesture::Idle;
        }
        self.sel.point_edit = match (&self.selected, self.sel.point_edit) {
            (Some(e @ ElementHandle::Block(id)), None)
                if !doc.is_locked(e) && shape_block::of(doc, e).is_some() =>
            {
                Some(*id)
            }
            _ => None,
        };
    }

    /// What the toolbar acts on: the group, else the single selection; strokes come highest index first so removing one keeps the rest valid.
    pub(super) fn targets(&self, doc: &Document) -> Vec<(ElementHandle, [f32; 4])> {
        let mut t: Vec<_> = if self.sel.group.is_empty() {
            self.selected_rect(doc).into_iter().collect()
        } else {
            self.sel
                .group
                .iter()
                .filter(|e| self.sel.fresh(doc, e))
                .filter_map(|e| Some((e.clone(), self.base_bounds(doc, e)?)))
                .collect()
        };
        t.sort_by_key(|(e, _)| {
            std::cmp::Reverse(if let ElementHandle::Stroke { index, .. } = e {
                i64::from(*index)
            } else {
                -1
            })
        });
        t
    }

    /// Puts back the handles of the targets after an edit that may have moved them.
    fn retarget(&mut self, doc: &Document, next: Vec<ElementHandle>) {
        if self.sel.group.is_empty() {
            self.selected = next.into_iter().next().or(self.selected.take());
        } else {
            self.sel.group = next;
        }
        self.sel.stamp(doc);
    }

    /// The toolbar's targets without their rects, for the per-frame checks.
    pub(super) fn target_handles<'a>(
        &'a self,
        doc: &'a Document,
    ) -> impl Iterator<Item = &'a ElementHandle> + 'a {
        let single = self
            .selected
            .as_ref()
            .filter(|e| self.sel.group.is_empty() && doc.bounds(e).is_some());
        self.sel
            .group
            .iter()
            .chain(single)
            .filter(move |e| self.sel.fresh(doc, e))
    }

    /// Whether every target is filled, when all are shapes that can be (closed).
    pub fn fill_ui(&self, doc: &Document) -> Option<bool> {
        let mut on = None;
        for e in self.target_handles(doc).filter(|e| !doc.is_locked(e)) {
            let ElementHandle::Block(id) = e else {
                return None;
            };
            let Some((
                _,
                Block {
                    kind: BlockKind::Shape { shape, filled, .. },
                    ..
                },
            )) = doc.find_block(*id)
            else {
                return None;
            };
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
            if doc.is_locked(&e) {
                continue;
            }
            let ElementHandle::Block(id) = e else {
                continue;
            };
            shape_block::update(doc, id, |_, filled| *filled = !on);
        }
    }

    /// The palette index of the first stroke or shape among the targets, else of the first text.
    pub fn ink_color(&self, doc: &Document) -> Option<u8> {
        self.target_handles(doc)
            .find_map(|e| ink_byte_of(doc, e))
            .or_else(|| self.target_handles(doc).find_map(|e| text_color_of(doc, e)))
            .map(stroke::palette_index)
    }

    /// Which saved swatches suit the selection.
    pub fn selection_swatches(&self, doc: &Document) -> SwatchTool {
        let mut ink = self
            .target_handles(doc)
            .filter_map(|e| ink_byte_of(doc, e))
            .peekable();
        if ink.peek().is_none() {
            SwatchTool::Text
        } else if ink.all(stroke::is_highlight) {
            SwatchTool::Highlighter
        } else {
            SwatchTool::Pen
        }
    }

    pub fn set_ink_custom(&mut self, doc: &mut Document, rgb: [u8; 3]) {
        let index = palette::declare(doc, rgb);
        self.set_ink_color(doc, index);
    }

    /// The first unlocked shape's outline width, else the first pen ink's rendered nib width.
    pub fn thickness_ui(&self, doc: &Document) -> Option<f32> {
        self.target_handles(doc)
            .filter(|e| !doc.is_locked(e))
            .find_map(|e| {
                let ElementHandle::Block(id) = e else {
                    return None;
                };
                match doc.find_block(*id)?.1.kind {
                    BlockKind::Shape { size, .. } => Some(size),
                    _ => None,
                }
            })
            .or_else(|| {
                self.target_handles(doc)
                    .filter(|e| !doc.is_locked(e))
                    .find_map(|e| doc.ink_thickness(e))
            })
    }

    /// Gives every unlocked shape outline and pen stroke selected one width.
    pub fn set_thickness(&mut self, doc: &mut Document, width: f32) {
        let width = width.clamp(*THICKNESS.start(), *THICKNESS.end());
        let targets: Vec<_> = self.targets(doc).into_iter().map(|t| t.0).collect();
        for e in &targets {
            if doc.is_locked(e) {
                continue;
            }
            let &ElementHandle::Block(id) = e else {
                continue;
            };
            let Some((_, block)) = doc.find_block(id) else {
                continue;
            };
            let mut kind = block.kind.clone();
            if let BlockKind::Shape { size, .. } = &mut kind {
                *size = width;
                doc.set_kind(id, kind);
            }
        }
        // Lands in the same undo step: the capture window merges the two writes.
        doc.set_ink_thickness(&targets, width);
        self.retarget(doc, targets);
    }

    /// Recolours the strokes and shapes among the targets; text boxes and formulas only when there are none.
    pub fn set_ink_color(&mut self, doc: &mut Document, color: u8) {
        let text = !self
            .target_handles(doc)
            .any(|e| ink_byte_of(doc, e).is_some());
        let mut strokes: Vec<(LayerId, Vec<u32>)> = Vec::new();
        let mut next = Vec::new();
        for (e, _) in self.targets(doc) {
            if doc.is_locked(&e) {
                next.push(e);
                continue;
            }
            match &e {
                ElementHandle::Stroke { layer, index } => {
                    match strokes.iter_mut().find(|s| s.0 == *layer) {
                        Some(s) => s.1.push(*index),
                        None => strokes.push((*layer, vec![*index])),
                    }
                    continue;
                }
                ElementHandle::Ink { page, id } => doc.recolor_ink(*page, *id, color),
                ElementHandle::Block(id) => {
                    if let Some((
                        _,
                        Block {
                            kind:
                                BlockKind::Shape {
                                    shape,
                                    color: old,
                                    size,
                                    dashed,
                                    filled,
                                },
                            ..
                        },
                    )) = doc.find_block(*id)
                    {
                        let color = u32::from(myelin_core::stroke::recolor(*old as u8, color));
                        let kind = BlockKind::Shape {
                            shape: *shape,
                            color,
                            size: *size,
                            dashed: *dashed,
                            filled: *filled,
                        };
                        doc.set_kind(*id, kind);
                    } else if text && let Some((_, block)) = doc.find_block(*id) {
                        let mut kind = block.kind.clone();
                        if let BlockKind::Text { color: old, .. }
                        | BlockKind::Latex { color: old, .. } = &mut kind
                        {
                            *old = color.into();
                            doc.set_kind(*id, kind);
                        }
                    }
                }
            }
            next.push(e);
        }
        for (layer, mut indices) in strokes {
            indices.sort_unstable();
            indices.dedup();
            if doc.recolor_strokes(layer, &indices, color) as usize != indices.len() {
                indices.retain(|&index| doc.stroke_id(layer, index).is_some());
            }
            next.extend(
                indices
                    .into_iter()
                    .map(|index| ElementHandle::Stroke { layer, index }),
            );
        }
        self.retarget(doc, next);
    }

    /// A pen or finger tap; the second of two quick ones edits what is under it.
    pub fn double_tap(&mut self, doc: &mut Document, pos: [f32; 2], now: Instant) {
        let near = |(t, p): (Instant, [f32; 2])| {
            now.duration_since(t) <= DOUBLE_TAP
                && (pos[0] - p[0]).hypot(pos[1] - p[1]) <= DOUBLE_TAP_SLOP_PX
        };
        if self.last_tap.replace((now, pos)).is_some_and(near) {
            self.last_tap = None;
            self.edit_at(doc, pos);
        }
    }

    fn is_empty_at(&self, doc: &Document, world: [f32; 2]) -> bool {
        let zoom = self.camera.zoom;
        let tol = STROKE_HIT_PX / zoom;
        self.editing.is_none()
            && self.cropping().is_none()
            && self.ruler.hit(world, zoom).is_none()
            && doc
                .hit_where(world, tol, true, |b| self.block_under(doc, b, world, tol))
                .is_none()
    }

    /// Whether `b` as drawn, which can differ from its stored rect, is under `world`.
    fn block_under(&self, doc: &Document, b: &Block, world: [f32; 2], tol: f32) -> bool {
        match self.output_rects.get(&b.id) {
            Some(r) => within(*r, self.to_layout(b, world), 0.0),
            None if matches!(
                b.kind,
                BlockKind::CodeOutput { .. } | BlockKind::Audio { .. }
            ) =>
            {
                within(b.rect, self.to_layout(b, world), 0.0)
            }
            None if matches!(b.kind, BlockKind::Flag { .. }) => {
                let [x, y] = [b.rect[0], b.rect[1]];
                let [x, y] = b.affine().map_or([x, y], |a| a.apply([x, y]));
                within(flag::bounds([x, y, 0.0, 0.0], self.camera.zoom), world, tol)
            }
            None => doc.block_contains(b, world, tol),
        }
    }

    /// With the select tool, selects the topmost editable element under `pos` and enters its edit mode: a shape edits its points.
    /// On empty canvas, asks for the insert menu instead.
    pub fn edit_at(&mut self, doc: &mut Document, pos: [f32; 2]) {
        if self.tool != Tool::Select {
            return;
        }
        let world = self.camera.screen_to_world(pos);
        let editable = |k: &BlockKind| {
            caps(k).tool.is_some() || matches!(k, BlockKind::Shape { .. } | BlockKind::Image(_))
        };
        let Some(e @ ElementHandle::Block(id)) =
            doc.hit(world, STROKE_HIT_PX / self.camera.zoom, false, editable)
        else {
            self.insert_at = self.is_empty_at(doc, world).then_some(pos);
            return;
        };
        if doc.is_locked(&e) {
            self.set_editing(doc, None);
            self.select(doc, Some(e));
            return;
        }
        if is_image(doc, &e) {
            self.set_editing(doc, None);
            return self.double_click_image(doc, id);
        }
        if shape_block::of(doc, &e).is_some() {
            if self.point_editing(doc).is_some() {
                return;
            }
            self.set_editing(doc, None);
            self.sel.point_edit = Some(id);
        } else {
            self.sel.point_edit = None;
            self.edit_at = Some(world);
            self.set_editing(doc, Some(id));
        }
        if let Gesture::Sweep(_) = std::mem::take(&mut self.sel.gesture) {
            self.sel.group.clear();
        }
        self.select(doc, Some(e));
    }

    /// World positions of the editable points of the shape being edited.
    pub fn point_handles(&self, doc: &Document) -> Vec<[f32; 2]> {
        let Some(id) = self.point_editing(doc) else {
            return Vec::new();
        };
        doc.find_block(id)
            .and_then(|(_, b)| {
                let (shape, rect) = self.block_shape(b)?;
                let affine = self.block_affine(b);
                let shown = |p| affine.map_or(p, |a| a.apply(p));
                Some(shape.vertices(rect).into_iter().map(shown).collect())
            })
            .unwrap_or_default()
    }

    /// The strokes being dragged, once moved; drawn as previews over the hidden originals.
    pub fn stroke_drags(&self, doc: &Document) -> Vec<StrokeDrag> {
        if let Gesture::Drag(Drag {
            target: target @ ElementHandle::Stroke { layer, index },
            base,
            rect,
            map,
            ..
        }) = &self.sel.gesture
        {
            let live = rect != base
                && !doc.is_locked(target)
                && self.selected_rect(doc).is_some_and(|(e, _)| e == *target);
            return if live {
                vec![StrokeDrag {
                    layer: *layer,
                    index: *index,
                    base: *base,
                    rect: *rect,
                    turn: *map,
                }]
            } else {
                Vec::new()
            };
        }
        let strokes = self.members().iter().filter_map(|e| match e {
            ElementHandle::Stroke { layer, index } => {
                self.group_drag(doc, e).map(|(base, rect)| StrokeDrag {
                    layer: *layer,
                    index: *index,
                    base,
                    rect,
                    turn: self
                        .sel
                        .group_by(e)
                        .filter(|by| by.turn() != 0.0)
                        .and_then(Similarity::affine),
                })
            }
            _ => None,
        });
        strokes.collect()
    }

    /// The rect the selection toolbar sits by; a page being edited has its own chrome instead.
    pub fn toolbar_rect(&self, doc: &Document) -> Option<[f32; 4]> {
        if matches!(self.sel.gesture, Gesture::Sweep(_)) {
            return None;
        }
        if !self.sel.group.is_empty() {
            return self.group_rect(doc);
        }
        let (e, rect) = self.selected_rect(doc)?;
        let page_edit = matches!(e, ElementHandle::Block(id) if self.editing == Some(id) && matches!(doc.find_block(id), Some((_, Block { kind: BlockKind::Page(_), .. }))));
        (!page_edit).then_some(rect)
    }

    /// The anchor state shared by every target; none when any is a page.
    pub fn anchor_ui(&self, doc: &Document) -> Option<AnchorUi> {
        let mut hung = Vec::new();
        let mut spaceable = true;
        for e in self.target_handles(doc).filter(|e| !doc.is_locked(e)) {
            let (h, rect) = match e {
                ElementHandle::Block(id) => match doc.find_block(*id) {
                    Some((
                        _,
                        Block {
                            kind: BlockKind::Page(_) | BlockKind::Pdf { .. },
                            ..
                        },
                    )) => return None,
                    b => (
                        b.and_then(|(_, b)| b.anchor.as_ref())
                            .map(|a| a.text().is_some_and(|p| p.makes_space)),
                        b.map(|(_, b)| self.block_rect(b)),
                    ),
                },
                _ => (doc.anchored(e).map(|h| h.1), doc.bounds(e)),
            };
            spaceable &= !matches!(e, ElementHandle::Block(id) if is_flag(doc, *id));
            hung.push((e, h, rect));
        }
        if hung.is_empty() {
            return None;
        }
        let anchored = hung.iter().all(|h| h.1.is_some());
        Some(AnchorUi {
            spaceable,
            anchored,
            makes_space: if anchored {
                hung.iter().all(|h| h.1 == Some(true))
            } else {
                hung.iter().all(|h| matches!(h.0, ElementHandle::Block(_)))
            },
            can_anchor: anchored
                || hung.iter().all(|(e, h, rect)| {
                    h.is_some() || rect.is_some_and(|r| anchor_site(doc, Some(e), r).is_some())
                }),
        })
    }

    /// Unlinks the targets when all are anchored; otherwise hangs each loose one in the topmost page it touches (blocks make space, strokes do not).
    pub fn toggle_anchor(&mut self, doc: &mut Document) {
        let Some(ui) = self.anchor_ui(doc) else {
            return;
        };
        let targets = self.targets(doc);
        // Loose strokes reserve no room, so one layout of a page serves all of them.
        let mut laid = HashMap::new();
        let next = doc.attach_together(targets, |doc, e, rect| {
            let moved = 'moved: {
                if doc.is_locked(&e) {
                    break 'moved e;
                }
                let moved = match doc.anchored(&e) {
                    Some(_) if ui.anchored => doc.unanchor(&e),
                    Some(_) => None,
                    None => match anchor_site(doc, Some(&e), doc.bounds(&e).unwrap_or(rect)) {
                        Some(AnchorSite::Text(page, at))
                            if matches!(e, ElementHandle::Stroke { .. }) =>
                        {
                            laid.entry(page)
                                .or_insert_with(|| self.flow.laid_of(doc, page))
                                .as_deref()
                                .and_then(|laid| hang_stroke(doc, &e, page, at, laid))
                        }
                        Some(AnchorSite::Text(page, at)) => {
                            let space =
                                matches!(e, ElementHandle::Block(id) if !is_flag(doc, id));
                            self.attach(doc, &e, page, at, space)
                        }
                        Some(AnchorSite::Pdf(frame, page)) => match &e {
                            ElementHandle::Block(id) => doc
                                .anchor_block_to_pdf(*id, frame, page)
                                .then_some(e.clone()),
                            _ => doc.anchor_ink_to_pdf(&e, frame, page),
                        },
                        None => None,
                    },
                };
                moved.unwrap_or(e)
            };
            Some(moved)
        });
        self.retarget(doc, next);
    }

    /// Switches whether the anchored targets reserve room for themselves in the text.
    pub fn toggle_space(&mut self, doc: &mut Document) {
        let Some(ui) = self.anchor_ui(doc).filter(|ui| ui.anchored && ui.spaceable) else {
            return;
        };
        let targets = self.targets(doc);
        let next = doc.move_together(targets, |doc, e, rect| {
            let moved = 'moved: {
                if doc.is_locked(&e) {
                    break 'moved e;
                }
                let Some((page, space)) = doc.anchored(&e) else {
                    break 'moved e;
                };
                let at = [
                    rect[0] + rect[2] / 2.0,
                    if space {
                        rect[1] + rect[3] / 2.0
                    } else {
                        rect[1]
                    },
                ];
                self.attach(doc, &e, page, at, !ui.makes_space).unwrap_or(e)
            };
            Some(moved)
        });
        self.retarget(doc, next);
    }

    /// Selects everything visible and unlocked, as a marquee around it all would.
    pub fn select_all(&mut self, doc: &mut Document) {
        if !self.sel.is_idle() {
            return;
        }
        let path = vec![[f32::MIN; 2], [f32::MAX; 2]];
        let zoom = self.camera.zoom;
        self.select(doc, None);
        self.sel.group = swept(doc, &self.output_rects, SelectMode::Rect, &path, zoom);
        self.sel.gesture = Gesture::Sweep(Sweep {
            path,
            backdrop: None,
        });
        self.gesture_ended(doc);
    }

    pub(super) fn select_pointer(&mut self, doc: &mut Document, phase: Phase, pos: [f32; 2]) {
        let world = self.camera.screen_to_world(pos);
        if phase == Phase::Cancelled || self.insert_at.is_some_and(|at| !is_click(at, pos)) {
            self.insert_at = None;
        }
        match phase {
            Phase::Started if self.sel.is_idle() => self.grab(doc, world),
            Phase::Started => {}
            Phase::Moved => self.gesture_moved(doc, world),
            Phase::Ended => self.gesture_ended(doc),
            Phase::Cancelled => {
                if let Some(c) = &mut self.crop {
                    c.preview = None;
                }
                if matches!(std::mem::take(&mut self.sel.gesture), Gesture::Sweep(_)) {
                    self.sel.group.clear();
                }
            }
        }
    }

    fn grab(&mut self, doc: &mut Document, world: [f32; 2]) {
        let zoom = self.camera.zoom;
        let finger = self.finger_drag.is_some();
        let reach = if finger {
            HANDLE_TOUCH_PX
        } else {
            HANDLE_HIT_PX
        } / zoom;
        if let Some(id) = self.point_editing(doc)
            && let Some((_, block)) = doc.find_block(id)
            && let BlockKind::Shape { shape, .. } = block.kind
            && let Some(pd) =
                PointDrag::grab(id, shape, block.rect, block.affine(), world, reach)
        {
            self.sel.gesture = Gesture::Vertex(pd);
            return;
        }
        let pad = SELECT_PAD_PX / zoom;
        let core = if finger {
            MOVE_CORE_TOUCH_PX
        } else {
            MOVE_CORE_PX
        } / zoom;
        // The body wins over a handle its grab area reaches into.
        let outline = self.outline(doc).filter(|o| !o.covers(world, core));
        let near = |p: [f32; 2]| (world[0] - p[0]).hypot(world[1] - p[1]);
        if outline.is_some()
            && let Some((_, knob)) = self.rotate_knob(doc)
            && near(knob) <= reach
            && let Some([x, y, w, h]) = self
                .group_rect(doc)
                .or_else(|| Some(self.selected_rect(doc)?.1))
        {
            // A sole element snaps its own angle; a group has none, so it snaps the turn.
            let base = match self.members() {
                [ElementHandle::Block(id)] => doc
                    .find_block(*id)
                    .map_or(0.0, |(_, b)| b.transform.radians()),
                [ink] => doc.ink_turn(ink).unwrap_or(0.0),
                _ => 0.0,
            };
            // Turned ink pivots on its own box, so repeated turns don't wander.
            let pivot = self
                .selected
                .as_ref()
                .filter(|_| self.sel.group.is_empty())
                .and_then(|e| self.turned_box(doc, e))
                .map_or([x + w / 2.0, y + h / 2.0], |(turn, [x, y, w, h])| {
                    turn.apply([x + w / 2.0, y + h / 2.0])
                });
            self.sel.stamp(doc);
            self.begin_group(doc, world, Grip::rotate(pivot, world, base));
            return;
        }
        let on_handle = outline.and_then(|o| {
            let dist = |h: &Handle| near(self.handle_at(&o, *h));
            self.handles(doc)
                .iter()
                .filter(|h| dist(h) <= reach)
                .min_by(|a, b| dist(a).total_cmp(&dist(b)))
                .copied()
        });
        // A handle or a press away closes the open editor, and the press away does nothing more.
        if let Some(id) = self.editing
            && (on_handle.is_some()
                || doc
                    .find_block(id)
                    .is_none_or(|(_, b)| !doc.block_contains(b, world, 0.0)))
        {
            self.set_editing(doc, None);
            let gone = doc.find_block(id).is_none();
            if gone {
                self.select(doc, None);
            }
            if gone || on_handle.is_none() {
                return;
            }
        }
        if !self.sel.group.is_empty() {
            let bounds = self.group_rect(doc);
            if let Some(handle) = on_handle
                && let Some([x, y, w, h]) = bounds
            {
                let [fx, fy] = handle.at();
                let grip = Grip::Scale {
                    anchor: [x + w * (1.0 - fx), y + h * (1.0 - fy)],
                    dragged: [x + w * fx, y + h * fy],
                };
                self.begin_group(doc, world, grip);
                return;
            }
            if bounds.is_some_and(|r| within(r, world, pad)) {
                self.begin_group(doc, world, Grip::Move);
                return;
            }
            self.sel.group.clear();
        }
        let on_handle = on_handle.and_then(|h| Some((self.selected.clone()?, h)));
        if let Some(id) = self.cropping()
            && on_handle.is_none()
            && doc
                .find_block(id)
                .is_some_and(|(_, b)| !b.contains(world, 0.0))
        {
            self.leave_crop(doc);
        }
        let through = self.tap_through_ink;
        let tol = STROKE_HIT_PX / zoom;
        let hit = doc.hit_where(world, tol, !through, |b| {
            !(through && caps(&b.kind).ink_like) && self.block_under(doc, b, world, tol)
        });
        // What taps pass through can still be dragged once a sweep has selected it.
        let grabbable = matches!(&hit, Some(e @ ElementHandle::Block(id)) if !is_backdrop(doc, *id) || self.selected.as_ref() == Some(e));
        let hit = match self.selected_rect(doc) {
            Some((e, r)) if through && !grabbable && within(r, world, SELECT_PAD_PX / zoom) => {
                Some(e)
            }
            _ => hit,
        };
        let (sel, resize) = match on_handle {
            Some((e, h)) => (Some(e), Some(h)),
            None => (hit, None),
        };
        // Empty space, or the body of an unselected page or PDF, starts a marquee or lasso over what sits on it.
        let backdrop = match &sel {
            Some(e @ ElementHandle::Block(id))
                if resize.is_none()
                    && self.selected.as_ref() != Some(e)
                    && is_backdrop(doc, *id) =>
            {
                Some(*id)
            }
            _ => None,
        };
        if sel.is_none() || backdrop.is_some() {
            self.set_editing(doc, None);
            self.select(doc, None);
            self.sel.point_edit = None;
            self.sel.gesture = Gesture::Sweep(Sweep {
                path: vec![world],
                backdrop,
            });
            return;
        }
        let block = match &sel {
            Some(ElementHandle::Block(id)) => Some(*id),
            _ => None,
        };
        if self.editing != block {
            self.set_editing(doc, None);
        }
        self.sel.stamp(doc);
        let drag = sel.as_ref().filter(|e| !doc.is_locked(e)).and_then(|e| {
            let base = self.base_bounds(doc, e)?;
            let scale = match e {
                ElementHandle::Stroke { layer, index } => {
                    doc.display_stroke(*layer, *index)?.scale_range()
                }
                ElementHandle::Ink { page, id } => {
                    anchored_geometry(doc, *page, *id)?.scale_range()
                }
                ElementHandle::Block(_) => [0.0, f32::INFINITY],
            };
            let click_edit = resize.is_none()
                && self.selected.as_ref() == Some(e)
                && block != self.editing
                && block
                    .and_then(|id| doc.find_block(id))
                    .is_some_and(|(_, b)| caps(&b.kind).tool.is_some());
            Some(Drag {
                affine: block.and_then(|id| doc.find_block(id)?.1.affine()),
                turned: self.turned_box(doc, e),
                scaled: doc.ink_scale(e),
                map: None,
                target: e.clone(),
                resize,
                start: world,
                base,
                scale,
                rect: base,
                click_edit,
            })
        });
        if let Some(d) = drag {
            self.sel.gesture = Gesture::Drag(d);
        }
        self.selected = sel;
        if self.sel.point_edit != block {
            self.sel.point_edit = None;
        }
    }

    fn begin_group(&mut self, doc: &Document, start: [f32; 2], grip: Grip) {
        let locked: Vec<_> = self
            .members()
            .iter()
            .filter(|e| doc.is_locked(e))
            .cloned()
            .collect();
        if locked.len() < self.members().len() {
            self.sel.gesture = Gesture::Group {
                start,
                grip,
                by: Similarity::IDENTITY,
                locked,
            };
        }
    }

    fn gesture_moved(&mut self, doc: &Document, world: [f32; 2]) {
        let zoom = self.camera.zoom;
        let shift = self.shift;
        match &mut self.sel.gesture {
            Gesture::Idle => {}
            Gesture::Vertex(pd) => pd.to(world),
            Gesture::Group {
                start, grip, by, ..
            } => *by = grip.to(*start, world, shift),
            Gesture::Sweep(s) => {
                let last = s.path[s.path.len() - 1];
                let far =
                    |a: [f32; 2], px: f32| (world[0] - a[0]).hypot(world[1] - a[1]) * zoom > px;
                // A tap's jitter never sweeps; past that a lasso keeps a point every couple of pixels.
                if s.path.len() == 1 && !far(last, TAP_SLOP_PX) {
                    return;
                }
                match self.select_mode {
                    SelectMode::Rect => {
                        s.path.truncate(1);
                        s.path.push(world);
                    }
                    SelectMode::Lasso if far(last, 2.0) => s.path.push(world),
                    SelectMode::Lasso => return,
                }
                self.sel.group = swept(
                    doc,
                    &self.output_rects,
                    self.select_mode,
                    &s.path,
                    self.camera.zoom,
                );
                self.sel.stamp(doc);
            }
            Gesture::Drag(d) => {
                let (dx, dy) = (world[0] - d.start[0], world[1] - d.start[1]);
                // Pencil taps jitter; ignore small movements while selecting a stroke.
                if matches!(d.target, ElementHandle::Stroke { .. })
                    && d.rect == d.base
                    && dx.hypot(dy) * zoom <= TAP_SLOP_PX
                {
                    return;
                }
                let [x, y, w, h] = d.base;
                let Some(handle) = d.resize else {
                    d.rect = [x + dx, y + dy, w, h];
                    return;
                };
                d.map = None;
                // Ink stretches along its own axes by a side handle, or by a corner with Shift.
                if !matches!(d.target, ElementHandle::Block(_))
                    && (shift || handle.at().contains(&0.5))
                {
                    let (turn, boxed) = d
                        .turned
                        .unwrap_or((Affine::between(d.base, d.base), d.base));
                    let Some(back) = turn.inverse() else { return };
                    let delta = back.vector([dx, dy]);
                    let stretch = stretch(boxed, handle, delta, d.scaled);
                    d.map = stretch.map(|s| back.then(s).then(turn));
                    d.rect = d.map.map_or(d.base, |m| m.bounds(d.base));
                    return;
                }
                if let Some((turn, boxed)) = d.turned {
                    let Some(back) = turn.inverse() else { return };
                    let delta = back.vector([dx, dy]);
                    let to = handle_drag(None, boxed, handle, delta, d.scale, shift);
                    d.rect = back
                        .then(Affine::between(boxed, to))
                        .then(turn)
                        .bounds(d.base);
                    return;
                }
                // Resizes run along the block's own axes, in its layout units.
                let delta = match d.affine {
                    Some(affine) => match affine.inverse() {
                        Some(inverse) => inverse.vector([dx, dy]),
                        None => return,
                    },
                    None => [dx, dy],
                };
                let cropped = match &d.target {
                    ElementHandle::Block(id) => {
                        crop::drag(&mut self.crop, doc, *id, d.base, handle, delta)
                    }
                    _ => None,
                };
                let rect = cropped.unwrap_or_else(|| {
                    let kind = match &d.target {
                        ElementHandle::Block(id) => doc.find_block(*id).map(|(_, b)| &b.kind),
                        _ => None,
                    };
                    handle_drag(kind, d.base, handle, delta, d.scale, shift)
                });
                // The rect's corner is the transform's pivot, so moving it moves through the transform.
                d.rect = match d.affine {
                    Some(affine) => {
                        let [dx, dy] = affine.vector([rect[0] - x, rect[1] - y]);
                        [x + dx, y + dy, rect[2], rect[3]]
                    }
                    None => rect,
                };
            }
        }
    }

    fn gesture_ended(&mut self, doc: &mut Document) {
        match std::mem::take(&mut self.sel.gesture) {
            Gesture::Idle => {}
            Gesture::Vertex(pd) => pd.commit(doc),
            Gesture::Group { by, .. } if self.sel.group.is_empty() => {
                if by != Similarity::IDENTITY
                    && let Some(e) = self.selected.clone()
                    && self.sel.fresh(doc, &e)
                    && let Some(e) = self.commit_one(doc, &e, by)
                {
                    self.select(doc, Some(e));
                }
            }
            Gesture::Group { by, .. } => self.commit_group(doc, by),
            Gesture::Sweep(s) => {
                // Whatever hangs in a swept page moves with it.
                let pages: Vec<BlockId> = self
                    .sel
                    .group
                    .iter()
                    .filter_map(|e| {
                        if let ElementHandle::Block(id) = e {
                            Some(*id)
                        } else {
                            None
                        }
                    })
                    .collect();
                self.sel.group.retain(|e| {
                    !doc.is_locked(e)
                        && !doc.anchored(e).is_some_and(|(p, _)| pages.contains(&p))
                });
                match self.sel.group.len() {
                    0 => {
                        self.selected = s
                            .backdrop
                            .map(ElementHandle::Block)
                            .filter(|e| s.path.len() == 1 || !doc.is_locked(e));
                    }
                    1 => self.selected = self.sel.group.pop(),
                    _ => {}
                }
            }
            Gesture::Drag(d) if d.click_edit && d.rect == d.base => {
                if let ElementHandle::Block(id) = d.target {
                    self.edit_at = Some(d.start);
                    self.set_editing(doc, Some(id));
                }
            }
            Gesture::Drag(Drag {
                target,
                map: Some(map),
                ..
            }) => {
                if self.sel.fresh(doc, &target)
                    && let Some(e) = self.commit_map(doc, &target, map)
                {
                    self.select(doc, Some(e));
                }
            }
            Gesture::Drag(d) => {
                if let ElementHandle::Block(id) = d.target {
                    self.commit_crop(doc, id);
                }
                let edit = if d.resize.is_some() {
                    OutputEdit::Resize
                } else {
                    OutputEdit::Pin
                };
                if d.rect != d.base
                    && self.sel.fresh(doc, &d.target)
                    && let Some(e) = self.commit_rect(doc, &d.target, d.rect, edit)
                {
                    let e = self.rehang(doc, e);
                    if d.resize.is_some()
                        && let ElementHandle::Block(id) = &e
                        && let Some((
                            _,
                            Block {
                                kind: BlockKind::Page(page),
                                ..
                            },
                        )) = doc.find_block(*id)
                        && page.preset.is_some()
                    {
                        doc.set_kind(
                            *id,
                            BlockKind::Page(Page {
                                preset: None,
                                ..page.clone()
                            }),
                        );
                    }
                    self.select(doc, Some(e));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use myelin_core::node::{Kind, NodeData};

    #[test]
    fn sweep_includes_visible_unlocked_page_ink_fallback() {
        let mut doc = Document::new();
        let layer = doc.add_layer();
        let original = doc
            .add_block(
                layer,
                [1000., 1000., 100., 100.],
                BlockKind::Page(Page::custom()),
            )
            .unwrap();
        let destination = doc
            .add_block(
                layer,
                [2000., 2000., 100., 100.],
                BlockKind::Page(Page::custom()),
            )
            .unwrap();
        for page in [original, destination] {
            doc.insert_node(page, 0, NodeData::plain(Kind::Para, "line"))
                .unwrap();
        }
        let stroke = stroke::pack_stroke(&[[10., 10., 1.], [25., 10., 1.]], 1);
        let ink = doc
            .add_anchored_stroke(original, &stroke, 0, [0.; 2], false, 0.)
            .unwrap();
        let mut peer = Document::load(&doc.encode()).unwrap();
        peer.remove_block(destination);
        let fallback = doc.anchor(&ink, destination, 0, [0.; 2], false).unwrap();
        doc.apply_snapshot(&peer.encode()).unwrap();
        let rects = HashMap::new();
        let within = [[0., 0.], [40., 40.]];
        assert_eq!(
            swept(&doc, &rects, SelectMode::Rect, &within, 1.0),
            [fallback.clone()]
        );
        assert!(doc.set_locked(&fallback, true));
        assert!(swept(&doc, &rects, SelectMode::Rect, &within, 1.0).is_empty());
        doc.set_locked(&fallback, false);
        doc.set_visible(layer, false);
        assert!(swept(&doc, &rects, SelectMode::Rect, &within, 1.0).is_empty());
    }
}
