use super::*;
use crate::ink::StrokeDrag;
use myelin_core::block::{OutputEdit, OutputPlacement};

/// A marquee or lasso being dragged out, in world space; a marquee keeps only its two corners.
pub(super) struct Sweep {
    path: Vec<[f32; 2]>,
    /// The unselected page or PDF it started on, which a sweep that catches nothing selects instead.
    backdrop: Option<BlockId>,
}

fn ink_color_of(doc: &Document, e: &ElementHandle) -> Option<u8> {
    use myelin_core::stroke::{palette_index, unpack};
    let first = |points: &[[u32; 2]]| points.first().map(|w| palette_index(unpack(*w).1));
    match e {
        ElementHandle::Stroke { layer, index } => first(&doc.stroke(*layer, *index)?),
        ElementHandle::Ink { page, id } => first(&doc.ink(*page, *id)?.points),
        ElementHandle::Block(id) => match doc.find_block(*id)? {
            (
                _,
                Block {
                    kind: BlockKind::Shape { color, .. },
                    ..
                },
            ) => u8::try_from(*color).ok().map(palette_index),
            _ => None,
        },
    }
}

fn is_backdrop(doc: &Document, id: BlockId) -> bool {
    doc.find_block(id)
        .is_some_and(|(_, b)| caps(&b.kind).backdrop)
}

/// The visible strokes and blocks a sweep catches: a marquee whatever its box touches, a lasso whatever has its centre inside.
fn swept(
    doc: &Document,
    rects: &HashMap<BlockId, [f32; 4]>,
    mode: SelectMode,
    path: &[[f32; 2]],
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
    for l in doc.layers().iter().filter(|l| l.visible) {
        for (index, s) in l.stroke_bounds().iter().enumerate() {
            if s.iter().all(|v| v.is_finite())
                && catches([s[0], s[1], s[2] - s[0], s[3] - s[1]])
            {
                out.push(ElementHandle::Stroke {
                    layer: l.id,
                    index: index as u32,
                });
            }
        }
        for b in doc.blocks(l.id) {
            if catches(rects.get(&b.id).copied().unwrap_or(b.rect)) {
                out.push(ElementHandle::Block(b.id));
            }
            if let BlockKind::Page(p) = &b.kind {
                let ink = p.ink.iter().map(|i| ElementHandle::Ink {
                    page: b.id,
                    id: i.id,
                });
                out.extend(ink.filter(|e| doc.bounds(e).is_some_and(|r| catches(r))));
            }
        }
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

/// The placement of a code output card, if selected.
fn code_card(doc: &Document, e: &ElementHandle) -> Option<OutputPlacement> {
    let ElementHandle::Block(id) = e else {
        return None;
    };
    match doc.find_block(*id) {
        Some((
            _,
            Block {
                kind: BlockKind::CodeOutput { source, .. },
                ..
            },
        )) => Some(source.placement()),
        _ => None,
    }
}

/// `stretched`, but the card never shrinks below its minimum size; the opposite edge stays put.
fn card_stretched(base: [f32; 4], handle: Handle, d: [f32; 2]) -> [f32; 4] {
    let [x, y, w, h] = stretched(base, handle, d);
    let [sx, sy] = handle.at().map(|f| f * 2.0 - 1.0);
    let (nw, nh) = (
        w.max(myelin_core::code::MIN_SIZE[0]),
        h.max(myelin_core::code::MIN_SIZE[1]),
    );
    [
        if sx < 0.0 { x + w - nw } else { x },
        if sy < 0.0 { y + h - nh } else { y },
        nw,
        nh,
    ]
}

/// Text and pages flow their own content, so they only change width.
fn is_text_like(doc: &Document, id: BlockId) -> bool {
    doc.find_block(id)
        .is_some_and(|(_, b)| caps(&b.kind).text_like)
}

/// What the selection toolbar shows for an element that can hang in a page's text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AnchorUi {
    pub anchored: bool,
    pub makes_space: bool,
    pub can_anchor: bool,
}

/// Gap between an element and its selection outline, and so its handles, in screen px.
pub const SELECT_PAD_PX: f32 = 4.0;
const HANDLE_HIT_PX: f32 = 10.0;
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
        let nw = (w + sx * d[0]).max(MIN_W);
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
    resize: Option<Handle>,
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
    /// Where the group was grabbed and how far it has moved since.
    GroupMove {
        start: [f32; 2],
        d: [f32; 2],
    },
    Vertex(PointDrag),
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

    fn fresh(&self, doc: &Document, e: &ElementHandle) -> bool {
        !matches!(e, ElementHandle::Stroke { .. }) || self.epoch == doc.epoch()
    }

    fn group_offset(&self) -> Option<[f32; 2]> {
        match self.gesture {
            Gesture::GroupMove { d, .. } if d != [0.0; 2] => Some(d),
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
    pub(super) fn select(&mut self, doc: &Document, e: Option<ElementHandle>) {
        self.selected = e;
        self.sel.stamp(doc);
    }

    /// The resize handles the selection offers: sides for width-only elements, corners for the rest, none when the size is fixed.
    pub fn handles(&self, doc: &Document) -> &'static [Handle] {
        if self.point_editing(doc).is_some() {
            return &[];
        }
        let Some((e, _)) = self.selected_rect(doc).filter(|(e, _)| !fixed_size(doc, e)) else {
            return &[];
        };
        let ElementHandle::Block(id) = e else {
            return &CORNERS;
        };
        match doc.find_block(id).map(|(_, b)| &b.kind) {
            Some(BlockKind::CodeOutput { source, .. })
                if source.placement() == OutputPlacement::Attached =>
            {
                &ATTACHED_CARD
            }
            Some(BlockKind::Shape {
                shape: Shape::Line(_),
                ..
            }) => &CORNERS,
            Some(BlockKind::CodeOutput { .. } | BlockKind::Shape { .. }) => &ALL,
            Some(kind) if caps(kind).text_like => &SIDES,
            _ => &CORNERS,
        }
    }

    pub fn delete_selected(&mut self, doc: &mut Document) {
        for (e, _) in self.targets(doc) {
            doc.remove(&e);
        }
        self.sel.group.clear();
        self.selected = None;
        self.set_editing(doc, None);
        if matches!(
            self.sel.gesture,
            Gesture::Drag(_) | Gesture::GroupMove { .. }
        ) {
            self.sel.gesture = Gesture::Idle;
        }
    }

    fn base_bounds(&self, doc: &Document, e: &ElementHandle) -> Option<[f32; 4]> {
        match e {
            ElementHandle::Block(id) => {
                let (_, b) = doc.find_block(*id)?;
                Some(self.output_rects.get(id).copied().unwrap_or(b.rect))
            }
            _ => doc.bounds(e),
        }
    }

    /// The rect to draw, including the current drag preview.
    pub fn rect(&self, doc: &Document, e: &ElementHandle) -> Option<[f32; 4]> {
        match (&self.sel.gesture, e) {
            (_, ElementHandle::Block(id)) => Some(self.block_rect(doc.find_block(*id)?.1)),
            (Gesture::Drag(d), _) if d.target == *e => Some(d.rect),
            _ => doc.bounds(e),
        }
    }

    /// `rect` for a block already in hand, skipping the document lookup.
    pub fn block_rect(&self, b: &Block) -> [f32; 4] {
        let r = self.output_rects.get(&b.id).copied().unwrap_or(b.rect);
        match (&self.sel.gesture, self.sel.group_offset()) {
            (
                Gesture::Drag(Drag {
                    target: ElementHandle::Block(id),
                    rect,
                    ..
                }),
                _,
            ) if *id == b.id => *rect,
            (_, Some(d)) if self.sel.group.contains(&ElementHandle::Block(b.id)) => {
                [r[0] + d[0], r[1] + d[1], r[2], r[3]]
            }
            _ => r,
        }
    }

    /// Whether a group drag has moved the group; the toolbar keeps its last state meanwhile.
    pub fn group_moving(&self) -> bool {
        self.sel.group_offset().is_some()
    }

    /// The elements selected together, or caught so far by a sweep in progress.
    pub fn group(&self) -> &[ElementHandle] {
        &self.sel.group
    }

    fn group_drag(&self, doc: &Document, e: &ElementHandle) -> Option<([f32; 4], [f32; 4])> {
        let d = self.sel.group_offset().filter(|_| self.sel.fresh(doc, e))?;
        let b = self.base_bounds(doc, e)?;
        Some((b, [b[0] + d[0], b[1] + d[1], b[2], b[3]]))
    }

    /// The box around the group, moved along with a drag in progress.
    pub fn group_rect(&self, doc: &Document) -> Option<[f32; 4]> {
        let d = self.sel.group_offset().unwrap_or([0.0; 2]);
        let b = self
            .sel
            .group
            .iter()
            .filter(|e| self.sel.fresh(doc, e))
            .filter_map(|e| self.base_bounds(doc, e))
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
        Some([b[0] + d[0], b[1] + d[1], b[2] - b[0], b[3] - b[1]])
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
        if let ElementHandle::Block(id) = e
            && code_card(doc, e).is_some()
        {
            doc.set_output_rect(*id, rect, edit);
            self.output_rects.remove(id);
            return Some(e.clone());
        }
        doc.set_rect(e, rect)
    }

    fn commit_group_drag(&mut self, doc: &mut Document, d: [f32; 2]) {
        if d == [0.0; 2] {
            return;
        }
        let items: Vec<_> = std::mem::take(&mut self.sel.group)
            .into_iter()
            .filter(|e| self.sel.fresh(doc, e))
            .collect();
        // Moved strokes are re-added on top of their layer, in their old order, so they end up as its last strokes.
        let mut strokes: Vec<(LayerId, Vec<u32>)> = Vec::new();
        for e in items {
            if let ElementHandle::Stroke { layer, index } = e {
                match strokes.iter_mut().find(|s| s.0 == layer) {
                    Some(s) => s.1.push(index),
                    None => strokes.push((layer, vec![index])),
                }
                continue;
            }
            let Some(r) = self.base_bounds(doc, &e) else {
                continue;
            };
            if let Some(e) = self.commit_rect(
                doc,
                &e,
                [r[0] + d[0], r[1] + d[1], r[2], r[3]],
                OutputEdit::Pin,
            ) {
                let e = self.rehang(doc, e);
                self.sel.group.push(e);
            }
        }
        for (layer, mut indices) in strokes {
            indices.sort_unstable();
            indices.dedup();
            let k = doc.translate_strokes(layer, &indices, d);
            let n = doc
                .layers()
                .iter()
                .find(|l| l.id == layer)
                .map_or(0, |l| l.strokes());
            self.sel.group.extend(
                (n.saturating_sub(k)..n).map(|index| ElementHandle::Stroke { layer, index }),
            );
        }
        self.sel.stamp(doc);
    }

    /// The selection and its rect; `None` once it no longer exists as selected.
    pub fn selected_rect(&self, doc: &Document) -> Option<(ElementHandle, [f32; 4])> {
        let e = self.selected.as_ref().filter(|e| self.sel.fresh(doc, e))?;
        let rect = match (&self.sel.gesture, e) {
            (Gesture::Vertex(pd), ElementHandle::Block(id)) if pd.id == *id => pd.to.1,
            _ => self.rect(doc, e)?,
        };
        Some((e.clone(), rect))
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
        (self.selected == Some(ElementHandle::Block(id))
            && shape_block::of(doc, &ElementHandle::Block(id)).is_some())
        .then_some(id)
    }

    /// Starts point editing on the selected shape, or ends it.
    pub fn toggle_point_edit(&mut self, doc: &Document) {
        if matches!(self.sel.gesture, Gesture::Vertex(_)) {
            self.sel.gesture = Gesture::Idle;
        }
        self.sel.point_edit = match (&self.selected, self.sel.point_edit) {
            (Some(e @ ElementHandle::Block(id)), None) if shape_block::of(doc, e).is_some() => {
                Some(*id)
            }
            _ => None,
        };
    }

    /// What the toolbar acts on: the group, else the single selection; strokes come highest index first so removing one keeps the rest valid.
    fn targets(&self, doc: &Document) -> Vec<(ElementHandle, [f32; 4])> {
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
    fn target_handles<'a>(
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
        for e in self.target_handles(doc) {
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
            let ElementHandle::Block(id) = e else {
                continue;
            };
            shape_block::update(doc, id, |_, filled| *filled = !on);
        }
    }

    /// The palette index of the first stroke or shape among the targets.
    pub fn ink_color(&self, doc: &Document) -> Option<u8> {
        self.target_handles(doc).find_map(|e| ink_color_of(doc, e))
    }

    /// Recolours the strokes and shapes among the targets, leaving the rest.
    pub fn set_ink_color(&mut self, doc: &mut Document, color: u8) {
        let mut strokes: Vec<(LayerId, Vec<u32>)> = Vec::new();
        let mut next = Vec::new();
        for (e, _) in self.targets(doc) {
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
                    }
                }
            }
            next.push(e);
        }
        for (layer, mut indices) in strokes {
            indices.sort_unstable();
            let k = doc.recolor_strokes(layer, &indices, color);
            let n = doc
                .layers()
                .iter()
                .find(|l| l.id == layer)
                .map_or(0, |l| l.strokes());
            next.extend(
                (n.saturating_sub(k)..n).map(|index| ElementHandle::Stroke { layer, index }),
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

    /// With the select tool, selects the topmost editable element under `pos` and enters its edit mode: a shape edits its points.
    pub fn edit_at(&mut self, doc: &mut Document, pos: [f32; 2]) {
        if self.tool != Tool::Select {
            return;
        }
        let world = self.camera.screen_to_world(pos);
        let editable =
            |k: &BlockKind| caps(k).tool.is_some() || matches!(k, BlockKind::Shape { .. });
        let Some(e @ ElementHandle::Block(id)) =
            doc.hit(world, STROKE_HIT_PX / self.camera.zoom, false, editable)
        else {
            return;
        };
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
            .and_then(|(_, b)| self.block_shape(b))
            .map_or_else(Vec::new, |(shape, rect)| shape.vertices(rect))
    }

    /// The strokes being dragged, once moved; drawn as previews over the hidden originals.
    pub fn stroke_drags(&self, doc: &Document) -> Vec<StrokeDrag> {
        if let Gesture::Drag(Drag {
            target: target @ ElementHandle::Stroke { layer, index },
            base,
            rect,
            ..
        }) = &self.sel.gesture
        {
            let live =
                rect != base && self.selected_rect(doc).is_some_and(|(e, _)| e == *target);
            return if live {
                vec![StrokeDrag {
                    layer: *layer,
                    index: *index,
                    base: *base,
                    rect: *rect,
                }]
            } else {
                Vec::new()
            };
        }
        let strokes = self.sel.group.iter().filter_map(|e| match e {
            ElementHandle::Stroke { layer, index } => {
                self.group_drag(doc, e).map(|(base, rect)| StrokeDrag {
                    layer: *layer,
                    index: *index,
                    base,
                    rect,
                })
            }
            _ => None,
        });
        strokes.collect()
    }

    /// The drag in progress on `e` as (base, rect), once it has moved.
    pub fn drag_of(&self, doc: &Document, e: &ElementHandle) -> Option<([f32; 4], [f32; 4])> {
        if let Gesture::Drag(d) = &self.sel.gesture
            && d.target == *e
            && d.rect != d.base
        {
            return Some((d.base, d.rect));
        }
        self.sel
            .group
            .contains(e)
            .then(|| self.group_drag(doc, e))
            .flatten()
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
        for e in self.target_handles(doc) {
            let (h, rect) = match e {
                ElementHandle::Block(id) => match doc.find_block(*id) {
                    Some((
                        _,
                        Block {
                            kind: BlockKind::Page(_),
                            ..
                        },
                    )) => return None,
                    b => (
                        b.and_then(|(_, b)| b.anchor.as_ref())
                            .map(|a| a.place.makes_space),
                        b.map(|(_, b)| self.block_rect(b)),
                    ),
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
            makes_space: if anchored {
                hung.iter().all(|h| h.1 == Some(true))
            } else {
                hung.iter().all(|h| matches!(h.0, ElementHandle::Block(_)))
            },
            can_anchor: anchored || {
                let pages: Vec<_> = doc
                    .layers()
                    .iter()
                    .filter(|l| l.visible)
                    .flat_map(|l| doc.blocks(l.id))
                    .filter_map(|b| {
                        if let BlockKind::Page(p) = &b.kind {
                            Some((p, b.rect))
                        } else {
                            None
                        }
                    })
                    .collect();
                hung.iter().all(|(_, h, r)| {
                    h.is_some()
                        || r.is_some_and(|r| {
                            pages.iter().any(|(p, rect)| p.overlap(*rect, r).is_some())
                        })
                })
            },
        })
    }

    /// Unlinks the targets when all are anchored; otherwise hangs each loose one in the topmost page it touches (blocks make space, strokes do not).
    pub fn toggle_anchor(&mut self, doc: &mut Document) {
        let Some(ui) = self.anchor_ui(doc) else {
            return;
        };
        let next = self
            .targets(doc)
            .into_iter()
            .map(|(e, rect)| {
                let moved = match doc.anchored(&e) {
                    Some(_) if ui.anchored => doc.unanchor(&e),
                    Some(_) => None,
                    None => page_overlap(doc, rect, own_id(&e)).and_then(|(page, at)| {
                        self.attach(doc, &e, page, at, matches!(e, ElementHandle::Block(_)))
                    }),
                };
                moved.unwrap_or(e)
            })
            .collect();
        self.retarget(doc, next);
    }

    /// Switches whether the anchored targets reserve room for themselves in the text.
    pub fn toggle_space(&mut self, doc: &mut Document) {
        let Some(ui) = self.anchor_ui(doc).filter(|ui| ui.anchored) else {
            return;
        };
        let next = self
            .targets(doc)
            .into_iter()
            .map(|(e, rect)| {
                let Some((page, space)) = doc.anchored(&e) else {
                    return e;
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
            })
            .collect();
        self.retarget(doc, next);
    }

    pub(super) fn select_pointer(&mut self, doc: &mut Document, phase: Phase, pos: [f32; 2]) {
        let world = self.camera.screen_to_world(pos);
        match phase {
            Phase::Started if self.sel.is_idle() => self.grab(doc, world),
            Phase::Started => {}
            Phase::Moved => self.gesture_moved(doc, world),
            Phase::Ended => self.gesture_ended(doc),
            Phase::Cancelled => {
                if matches!(std::mem::take(&mut self.sel.gesture), Gesture::Sweep(_)) {
                    self.sel.group.clear();
                }
            }
        }
    }

    fn grab(&mut self, doc: &mut Document, world: [f32; 2]) {
        let zoom = self.camera.zoom;
        if let Some(id) = self.point_editing(doc)
            && let Some((
                _,
                Block {
                    kind: BlockKind::Shape { shape, .. },
                    rect,
                    ..
                },
            )) = doc.find_block(id)
        {
            if let Some(pd) = PointDrag::grab(id, *shape, *rect, world, HANDLE_HIT_PX / zoom) {
                self.sel.gesture = Gesture::Vertex(pd);
                return;
            }
        }
        if !self.sel.group.is_empty() {
            if self
                .group_rect(doc)
                .is_some_and(|r| within(r, world, SELECT_PAD_PX / zoom))
            {
                self.sel.gesture = Gesture::GroupMove {
                    start: world,
                    d: [0.0; 2],
                };
                return;
            }
            self.sel.group.clear();
        }
        let on_handle = self.selected_rect(doc).and_then(|(e, r)| {
            let (pad, reach) = (SELECT_PAD_PX / zoom, HANDLE_HIT_PX / zoom);
            let dist = |h: &Handle| {
                let p = h.position(r, pad);
                (world[0] - p[0]).hypot(world[1] - p[1])
            };
            let nearest = self
                .handles(doc)
                .iter()
                .filter(|h| dist(h) <= reach)
                .min_by(|a, b| dist(a).total_cmp(&dist(b)))?;
            Some((e, *nearest))
        });
        let through = self.tap_through_ink;
        let tol = STROKE_HIT_PX / zoom;
        let hit = doc.hit_where(world, tol, !through, |b| {
            !(through && caps(&b.kind).ink_like)
                && self
                    .output_rects
                    .get(&b.id)
                    .map_or_else(|| b.contains(world, tol), |r| within(*r, world, 0.0))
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
        let drag = sel.as_ref().and_then(|e| {
            let base = self.base_bounds(doc, e)?;
            let scale = match e {
                ElementHandle::Stroke { layer, index } => {
                    stroke::scale_range(&doc.stroke(*layer, *index)?)
                }
                ElementHandle::Ink { page, id } => {
                    stroke::scale_range(&doc.ink(*page, *id)?.points)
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

    fn gesture_moved(&mut self, doc: &Document, world: [f32; 2]) {
        let zoom = self.camera.zoom;
        match &mut self.sel.gesture {
            Gesture::Idle => {}
            Gesture::Vertex(pd) => pd.to(world),
            Gesture::GroupMove { start, d } => *d = [world[0] - start[0], world[1] - start[1]],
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
                self.sel.group = swept(doc, &self.output_rects, self.select_mode, &s.path);
                self.sel.stamp(doc);
            }
            Gesture::Drag(d) => {
                let (dx, dy) = (world[0] - d.start[0], world[1] - d.start[1]);
                // Pencil taps jitter; without slop a select would re-add the stroke on top.
                if matches!(d.target, ElementHandle::Stroke { .. })
                    && d.rect == d.base
                    && dx.hypot(dy) * zoom <= TAP_SLOP_PX
                {
                    return;
                }
                let [x, y, w, h] = d.base;
                let text =
                    matches!(&d.target, ElementHandle::Block(id) if is_text_like(doc, *id));
                d.rect = match d.resize {
                    None => [x + dx, y + dy, w, h],
                    Some(handle) if code_card(doc, &d.target).is_some() => {
                        card_stretched(d.base, handle, [dx, dy])
                    }
                    Some(handle) if shape_block::of(doc, &d.target).is_some() => {
                        stretched(d.base, handle, [dx, dy])
                    }
                    Some(handle) => resized(d.base, handle, [dx, dy], text, d.scale),
                };
            }
        }
    }

    fn gesture_ended(&mut self, doc: &mut Document) {
        match std::mem::take(&mut self.sel.gesture) {
            Gesture::Idle => {}
            Gesture::Vertex(pd) => pd.commit(doc),
            Gesture::GroupMove { d, .. } => self.commit_group_drag(doc, d),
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
                self.sel
                    .group
                    .retain(|e| !doc.anchored(e).is_some_and(|(p, _)| pages.contains(&p)));
                match self.sel.group.len() {
                    0 => self.selected = s.backdrop.map(ElementHandle::Block),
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
            Gesture::Drag(d) => {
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
