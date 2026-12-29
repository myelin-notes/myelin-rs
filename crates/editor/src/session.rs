use std::{borrow::Cow, collections::HashMap};

use myelin_core::{
    anchor::Hang,
    block::{Block, BlockId, BlockKind, Id, Layout, Page},
    camera::{Camera, MIN_ZOOM},
    doc::{Document, ElementHandle, LayerId, TextFace},
    recognize::recognize,
    shape::{self, Shape},
    stroke::{self, P3},
    synth,
};
use web_time::Instant;

mod clipboard;
mod crop;
mod eraser;
mod flag;
mod reorder;
mod selection;
mod transform;

use crate::{
    blocks::{
        caps, latex,
        page::flow::{Flow, reservations},
        shape::{self as shape_block, PointDrag},
        text::{LINE_HEIGHT, controls::TextDefaults},
    },
    palette::{self, SwatchTool, Swatches},
    pen::{Pen, StrokeBuilder},
    ruler::{Ruler, Side},
};

pub use clipboard::Clipboard;
pub(crate) use clipboard::remove_all;
pub use eraser::{ERASER_RADIUS, EraserMode, EraserSettings, scrub};
pub use reorder::can_reorder;
use selection::{AnchorSite, Gesture, Selection, anchor_site};
pub use selection::{AnchorUi, Handle, SELECT_PAD_PX, THICKNESS};
pub use transform::{LATEX_SIZE, LATEX_STEP, Outline, set_latex_size};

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
    Highlighter,
    Eraser,
    Flag,
}

impl Tool {
    pub fn ink_profile(self) -> Option<&'static InkProfile> {
        match self {
            Self::Pen => Some(&PEN),
            Self::Highlighter => Some(&HIGHLIGHTER),
            _ => None,
        }
    }

    /// The size and kind of what one press places, for the tools that place a single thing and hand over to select.
    fn placed(self) -> Option<([f32; 2], BlockKind)> {
        match self {
            Self::Latex => {
                let (src, color) = (String::new(), 0);
                Some(([140.0, 44.0], BlockKind::Latex { src, color }))
            }
            Self::Page => {
                let page = Page::custom();
                Some(([680.0, page.page_h], BlockKind::Page(page)))
            }
            _ => None,
        }
    }

    pub fn placed_size(self) -> Option<[f32; 2]> {
        self.placed().map(|(size, _)| size)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum SelectMode {
    #[default]
    Rect,
    Lasso,
}

/// A finished stroke in the layout space of the page or PDF it lands on.
fn in_frame<'a>(
    doc: &Document,
    frame: BlockId,
    ink: &'a stroke::Encoded,
) -> Option<Cow<'a, stroke::Encoded>> {
    Some(match doc.frame_affine(frame) {
        Some(affine) => Cow::Owned(stroke::Encoded(affine.inverse()?.record(&ink.0)?)),
        None => Cow::Borrowed(ink),
    })
}

fn own_id(e: &ElementHandle) -> Option<Id> {
    match e {
        ElementHandle::Block(id) | ElementHandle::Ink { id, .. } => Some(*id),
        ElementHandle::Stroke { .. } => None,
    }
}

pub(crate) fn world_ink_geometry(ink: &myelin_core::doc::FallbackInk) -> stroke::Geometry {
    if ink.wide.is_empty() {
        stroke::Geometry::Packed(ink.points.clone())
    } else {
        stroke::Geometry::Wide(ink.wide.clone())
    }
}

const FIT_MARGIN_PX: f32 = 48.0;
const TAP_SLOP_PX: f32 = 8.0;
/// A press that moved this far on an axis (screen px) is a drag to the text and flag tools.
const CLICK_PX: f32 = 5.0;
/// The pin's default text box; its height then follows the text.
const TEXT_BOX: [f32; 2] = [200.0, 80.0];
const MIN_TEXT_W: f32 = 40.0;
const HOLD_MS: u128 = 600;
const HOLD_SLOP_PX: f32 = 3.0;

fn is_click(from: [f32; 2], to: [f32; 2]) -> bool {
    (to[0] - from[0]).abs() < CLICK_PX && (to[1] - from[1]).abs() < CLICK_PX
}

struct Pinch {
    mid: [f32; 2],
    dist: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PenSettings {
    pub color: u8,
    /// A custom colour, taking precedence over `color`.
    pub custom: Option<[u8; 3]>,
    pub size: f32,
    pub dashed: bool,
    pub pressure: bool,
    pub stabilization: u8,
}

impl PenSettings {
    pub const STABILIZATION: std::ops::RangeInclusive<u8> = 0..=10;
}

impl Default for PenSettings {
    fn default() -> Self {
        PEN.defaults
    }
}

pub struct InkProfile {
    pub size: std::ops::RangeInclusive<f32>,
    pub size_step: f32,
    /// Added to the colour byte when a stroke starts.
    pub flag: u8,
    pub theme_ink: bool,
    pub style_options: bool,
    pub defaults: PenSettings,
}

static PEN: InkProfile = InkProfile {
    size: 1.0..=40.0,
    size_step: 1.0,
    flag: 0,
    theme_ink: true,
    style_options: true,
    defaults: PenSettings {
        color: 0,
        custom: None,
        size: stroke::STROKE_WIDTH,
        dashed: false,
        pressure: true,
        stabilization: 5,
    },
};

static HIGHLIGHTER: InkProfile = InkProfile {
    size: 12.0..=60.0,
    size_step: 2.0,
    flag: stroke::HIGHLIGHT,
    theme_ink: false,
    style_options: false,
    defaults: PenSettings {
        color: 3,
        custom: None,
        size: 36.0,
        dashed: false,
        pressure: false,
        stabilization: 5,
    },
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Highlighter(pub PenSettings);

impl Default for Highlighter {
    fn default() -> Self {
        Self(HIGHLIGHTER.defaults)
    }
}

#[derive(Default)]
pub struct Session {
    pub pen: PenSettings,
    pub highlighter: Highlighter,
    pub eraser: EraserSettings,
    /// Apply a hardware eraser switch the moment it happens, even mid-stroke, instead of when the pen lifts.
    pub pen_barrel_immediate: bool,
    pub swatches: Swatches,
    pub text_style: TextDefaults,
    pub camera: Camera,
    /// The uncovered part of the canvas, as its min and max corners in screen px.
    pub visible: Option<[[f32; 2]; 2]>,
    pub flow: Flow,
    /// Resolved output geometry before drag previews. Never synced to the document.
    pub(crate) output_rects: HashMap<BlockId, [f32; 4]>,
    pub tool: Tool,
    pub selected: Option<ElementHandle>,
    crop: Option<crop::Crop>,
    /// The repository's flag types as last published, never empty once a view has run.
    pub flag_types: Vec<crate::blocks::flag::FlagType>,
    /// The type the flag tool places; empty or unknown means the first one.
    pub flag_type: String,
    /// The localized "file, page" label of a flag placed on a PDF, with `{file}` and `{page}`.
    pub flag_pdf_label: String,
    last_flag: Option<BlockId>,
    pub select_mode: SelectMode,
    /// Touch-first layout: a tap passes through strokes and shapes, which only a marquee or lasso picks up, so a stray tap
    /// among handwriting doesn't grab it.
    pub tap_through_ink: bool,
    /// Held while a pointer gesture runs: frees a corner's aspect, and snaps a rotation to 15°.
    pub shift: bool,
    /// The finger dragging the selection or a handle instead of panning.
    finger_drag: Option<u64>,
    pub zoom_locked: bool,
    pub ruler: Ruler,
    /// Contacts `admits` took and hasn't seen end.
    contacts: std::collections::HashSet<(bool, u64)>,
    /// The pointer dragging the ruler, keyed like the view's HUD pointers: (is touch, id).
    ruler_owner: Option<(bool, u64)>,
    /// The ruler edge the live stroke follows, chosen at its first point.
    ruled: Option<Side>,
    editing: Option<BlockId>,
    edit_at: Option<[f32; 2]>,
    /// Where on screen a double click or tap landed on empty canvas.
    insert_at: Option<[f32; 2]>,
    edit_size: Option<[f32; 2]>,
    active: Option<LayerId>,
    sel: Selection,
    live: Option<(u64, StrokeBuilder)>,
    live_custom: Option<[u8; 3]>,
    // The stroke that held still and became a shape, steered by this pointer until it lifts.
    snapped: Option<u64>,
    hold: Option<([f32; 2], Option<Instant>)>,
    /// A text or flag tool press: where it started and where it is now.
    tap: Option<(u64, [f32; 2], [f32; 2])>,
    last_tap: Option<(Instant, [f32; 2])>,
    finger_tap: Option<(u64, [f32; 2])>,
    fingers: Vec<(u64, [f32; 2])>,
    last_pinch: Option<Pinch>,
    mouse_pan: Option<[f32; 2]>,
    synth_next: u32,
    erasing: eraser::Erasing,
    hardware: eraser::Hardware,
    previous: Option<Tool>,
    /// The last copy pasted and how many times, so repeats cascade.
    pasted: Option<(std::rc::Rc<Clipboard>, u32)>,
}

impl Session {
    /// Carries over what the user chose in the toolbar; everything else belongs to one note.
    pub fn take_choices(&mut self, from: &Session) {
        self.take_preferences(from);
        self.tool = from.tool;
        self.previous = from.previous;
        self.hardware = from.hardware;
        self.tap_through_ink = from.tap_through_ink;
        self.zoom_locked = from.zoom_locked;
        self.ruler = from.ruler;
        self.flag_type = from.flag_type.clone();
    }

    /// The part of `take_choices` that isn't the state of the tool in hand, which each pane has its own of.
    pub fn take_preferences(&mut self, from: &Session) {
        self.pen = from.pen;
        self.highlighter = from.highlighter;
        self.eraser = from.eraser;
        self.pen_barrel_immediate = from.pen_barrel_immediate;
        self.swatches = from.swatches.clone();
        self.text_style = from.text_style.clone();
        self.select_mode = from.select_mode;
        self.flag_types = from.flag_types.clone();
    }

    /// Whether a pen (`touch` false) or finger sample is this canvas's: every canvas hears every contact, and takes the
    /// ones that start in its `visible` area.
    pub fn admits(&mut self, key: (bool, u64), phase: Phase, pos: [f32; 2]) -> bool {
        match phase {
            Phase::Started => {
                let inside = self.visible.is_none_or(|[min, max]| {
                    (0..2).all(|i| pos[i] >= min[i] && pos[i] < max[i])
                });
                if inside {
                    self.contacts.insert(key);
                } else {
                    self.contacts.remove(&key);
                }
                inside
            }
            Phase::Moved => self.contacts.contains(&key),
            Phase::Ended | Phase::Cancelled => self.contacts.remove(&key),
        }
    }

    pub fn active_layer(&self, doc: &Document) -> Option<LayerId> {
        let layers = doc.layers();
        match &self.active {
            Some(a) if layers.iter().any(|l| l.id == *a) => Some(*a),
            _ => layers.last().map(|l| l.id),
        }
    }

    /// Deselects strokes, whose handles are array positions that a merged change can move.
    pub fn drop_stroke_selection(&mut self, doc: &Document) {
        let stroke = |e: &ElementHandle| matches!(e, ElementHandle::Stroke { .. });
        if self.selected.as_ref().is_some_and(stroke) || self.sel.group.iter().any(stroke) {
            self.select(doc, None);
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

    pub fn ink(&self, tool: Tool) -> &PenSettings {
        if tool == Tool::Highlighter {
            &self.highlighter.0
        } else {
            &self.pen
        }
    }

    fn ink_mut(&mut self) -> &mut PenSettings {
        if self.tool == Tool::Highlighter {
            &mut self.highlighter.0
        } else {
            &mut self.pen
        }
    }

    pub fn select_color(&mut self, index: u8) {
        let ink = self.ink_mut();
        (ink.color, ink.custom) = (index, None);
    }

    pub fn select_custom(&mut self, rgb: [u8; 3]) {
        self.ink_mut().custom = Some(rgb);
    }

    fn swatch_tool(&self) -> SwatchTool {
        if self.tool == Tool::Highlighter {
            SwatchTool::Highlighter
        } else {
            SwatchTool::Pen
        }
    }

    /// Saves a swatch for the ink tool in hand and selects it.
    pub fn add_color(&mut self, rgb: [u8; 3]) {
        self.swatches.add(self.swatch_tool(), rgb);
        self.select_custom(rgb);
    }

    /// Forgets a swatch; a tool using it returns to its default. Nothing already drawn changes.
    pub fn remove_color(&mut self, tool: SwatchTool, rgb: [u8; 3]) {
        self.swatches.remove(tool, rgb);
        let (settings, profile) = match tool {
            SwatchTool::Pen => (&mut self.pen, &PEN),
            SwatchTool::Highlighter => (&mut self.highlighter.0, &HIGHLIGHTER),
            SwatchTool::Text => return,
        };
        if settings.custom == Some(rgb) {
            (settings.color, settings.custom) = (profile.defaults.color, None);
        }
    }

    /// The live stroke's index and custom colour, which the document may not hold yet.
    pub fn live_color(&self) -> Option<(u8, [u8; 3])> {
        Some((self.live.as_ref()?.1.pen().color, self.live_custom?))
    }

    pub fn set_pen_size(&mut self, size: f32) {
        let range = &self.tool.ink_profile().unwrap_or(&PEN).size;
        self.ink_mut().size = size.clamp(*range.start(), *range.end());
    }

    pub fn set_stabilization(&mut self, v: f32) {
        self.ink_mut().stabilization = (v.round() as u8).clamp(
            *PenSettings::STABILIZATION.start(),
            *PenSettings::STABILIZATION.end(),
        );
    }

    pub fn toggle_zoom_lock(&mut self) {
        self.zoom_locked = !self.zoom_locked;
    }

    fn target_layer(&mut self, doc: &mut Document) -> LayerId {
        let id = self.active_layer(doc).unwrap_or_else(|| doc.add_layer());
        self.active = Some(id);
        id
    }

    pub(crate) fn gesturing(&self) -> bool {
        self.live.is_some()
            || self.snapped.is_some()
            || self.finger_drag.is_some()
            || !self.sel.is_idle()
    }

    pub fn animating(&self) -> bool {
        self.live.is_some()
            || self.snapped.is_some()
            || !self.fingers.is_empty()
            || self.mouse_pan.is_some()
            || self.camera.inertia_running()
    }

    pub fn tick(&mut self, doc: &mut Document, now: Instant) {
        self.sync_crop(doc);
        self.camera.tick(now);
        self.sync_selection_locks(doc);
        if self
            .editing
            .is_some_and(|id| doc.is_locked(&ElementHandle::Block(id)))
        {
            self.set_editing(doc, None);
        }
        if self
            .active_layer(doc)
            .is_some_and(|layer| doc.layer_locked(layer))
            && let Some((id, _)) = &self.live
        {
            self.stroke_end(doc, *id, false);
        }
        self.flush_erase(doc);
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
        let Some((shape, rect)) = recognize(&xy) else {
            return;
        };
        let pen = xy[xy.len() - 1];
        let (id, live) = (*id, b.pen());
        let layer = self.target_layer(doc);
        let color = self.live_custom.map_or(live.color, |rgb| {
            palette::declare(doc, rgb) | (live.color & stroke::HIGHLIGHT)
        });
        let kind = BlockKind::Shape {
            shape,
            color: color.into(),
            size: live.width,
            dashed: live.dashed,
            filled: false,
        };
        let Some(block) = doc.add_block(layer, rect, kind) else {
            return;
        };
        self.live = None;
        self.sel.gesture = Gesture::Vertex(PointDrag::snap(block, shape, rect, pen));
        self.snapped = Some(id);
    }

    pub fn live_pen(&self) -> Option<Pen> {
        self.live.as_ref().map(|(_, b)| b.pen())
    }

    pub fn live_points(&self) -> impl Iterator<Item = &P3> {
        self.live.iter().flat_map(|(_, b)| b.points())
    }

    fn stroke_begin(&mut self, doc: &Document, id: u64, pos: [f32; 2], pressure: f32) {
        if self.live.is_some() {
            return;
        }
        self.camera.cancel_inertia();
        self.ruled = self
            .ruler
            .edge_at(self.camera.screen_to_world(pos), self.camera.zoom);
        let s = self.ink(self.tool);
        let flag = self.tool.ink_profile().map_or(0, |p| p.flag);
        let pen = Pen {
            width: s.size,
            pressure: s.pressure,
            streamline_px: s.stabilization as f32 * 0.6,
            dashed: s.dashed,
            color: s.custom.map_or(s.color, |rgb| palette::peek(doc, rgb)) | flag,
        };
        self.live_custom = s.custom;
        self.live = Some((id, StrokeBuilder::new(pen, pressure)));
        self.stroke_point(id, pos, pressure, false);
    }

    fn stroke_point(&mut self, id: u64, pos: [f32; 2], pressure: f32, predicted: bool) {
        let mut world = self.camera.screen_to_world(pos);
        if let Some(side) = self.ruled {
            // Inset by half the stroke width so the ink lies against the edge, not under it.
            let width = self.live.as_ref().map_or(0.0, |(_, b)| b.pen().width);
            world = self.ruler.project(world, side, width / 2.0);
        }
        let Some((live, b)) = &mut self.live else {
            return;
        };
        if *live == id {
            b.point(world, pressure, self.camera.zoom, predicted);
            // A ruled stroke is already a line, so holding still doesn't turn it into a shape.
            if !predicted && self.ruled.is_none() {
                match &mut self.hold {
                    Some((at, since))
                        if (at[0] - pos[0]).hypot(at[1] - pos[1]) > HOLD_SLOP_PX =>
                    {
                        (*at, *since) = (pos, None)
                    }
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
        let Some((_, mut b)) = self.live.take() else {
            return;
        };
        if commit
            && !self
                .active_layer(doc)
                .is_some_and(|layer| doc.layer_locked(layer))
        {
            if let Some(rgb) = self.live_custom {
                let flag = b.pen().color & stroke::HIGHLIGHT;
                b.set_color(palette::declare(doc, rgb) | flag);
            }
            if let Some((geometry, ends)) = b.finish_record() {
                let anchored = ends.iter().find_map(|p| {
                    let at = [p[0], p[1]];
                    match anchor_site(doc, None, [at[0], at[1], 0., 0.])? {
                        AnchorSite::Text(page, _) => {
                            let (node, origin) = self.spot(doc, page, at, false, None)?;
                            let local = in_frame(doc, page, &geometry)?;
                            doc.add_anchored_stroke_geometry(page, &*local, node, origin)
                        }
                        AnchorSite::Pdf(frame, page) => {
                            let layer = self.target_layer(doc);
                            let local = in_frame(doc, frame, &geometry)?;
                            doc.add_pdf_ink(frame, page, layer, &*local)
                        }
                    }
                });
                if anchored.is_none() {
                    let layer = self.target_layer(doc);
                    doc.add_stroke_geometry(layer, &geometry);
                }
            }
        }
    }

    fn pen(
        &mut self,
        doc: &mut Document,
        id: u64,
        phase: Phase,
        pos: [f32; 2],
        pressure: f32,
        predicted: bool,
    ) {
        if self.snapped == Some(id) {
            if predicted {
                return;
            }
            let world = self.camera.screen_to_world(pos);
            match phase {
                Phase::Moved | Phase::Started => {
                    if let Gesture::Vertex(pd) = &mut self.sel.gesture {
                        pd.to(world);
                    }
                }
                Phase::Ended => {
                    self.snapped = None;
                    if let Some(mut pd) = self.sel.take_vertex() {
                        pd.to(world);
                        pd.commit(doc);
                    }
                }
                Phase::Cancelled => {
                    self.snapped = None;
                    if let Some(pd) = self.sel.take_vertex() {
                        doc.remove_block(pd.id);
                    }
                }
            }
            return;
        }
        match phase {
            Phase::Started if !predicted => {
                if !self
                    .active_layer(doc)
                    .is_some_and(|layer| doc.layer_locked(layer))
                {
                    self.stroke_begin(doc, id, pos, pressure);
                }
            }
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
        Some(Pinch {
            mid: [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0],
            dist: (a[0] - b[0]).hypot(a[1] - b[1]),
        })
    }

    fn reanchor(&mut self, now: Instant) {
        self.last_pinch = self.finger_state();
        self.camera.begin_pan(now);
    }

    /// A first finger on the selection or its handles drags it; a second one ends that and pinches.
    fn finger_selection(
        &mut self,
        doc: &mut Document,
        id: u64,
        phase: Phase,
        pos: [f32; 2],
        first: bool,
    ) -> bool {
        match self.finger_drag {
            Some(held) if held == id => {
                self.select_pointer(doc, phase, pos);
                if matches!(phase, Phase::Ended | Phase::Cancelled) {
                    self.finger_drag = None;
                }
                true
            }
            Some(_) => {
                self.select_pointer(doc, Phase::Cancelled, pos);
                self.finger_drag = None;
                false
            }
            None if first && phase == Phase::Started && self.on_selection(doc, pos) => {
                self.camera.cancel_inertia();
                self.finger_drag = Some(id);
                self.select_pointer(doc, phase, pos);
                true
            }
            None => false,
        }
    }

    pub fn touch(
        &mut self,
        doc: &mut Document,
        id: u64,
        phase: Phase,
        pos: [f32; 2],
        now: Instant,
    ) {
        let first = self.fingers.is_empty() && self.live.is_none();
        if self.ruler_pointer((true, id), phase, pos, first) {
            return;
        }
        let ended = matches!(phase, Phase::Ended | Phase::Cancelled);
        if self.finger_selection(doc, id, phase, pos, first) {
            return;
        }
        let known = self.fingers.iter().position(|f| f.0 == id);
        self.finger_tap = match (phase, self.finger_tap) {
            (Phase::Started, _) => {
                (self.fingers.is_empty() && self.live.is_none()).then_some((id, pos))
            }
            (Phase::Moved, Some((i, p)))
                if i == id && (pos[0] - p[0]).hypot(pos[1] - p[1]) > TAP_SLOP_PX =>
            {
                None
            }
            (Phase::Ended, Some((i, _))) if i == id => {
                if self.tool.placed_size().is_some() {
                    self.place_block(doc, pos);
                } else {
                    self.double_tap(doc, pos, now);
                }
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
                let (Some(cur), Some(prev)) = (self.finger_state(), self.last_pinch.as_ref())
                else {
                    // Anchors were dropped under palm rejection: re-pinch without a jump.
                    self.reanchor(now);
                    return;
                };
                self.camera
                    .pan_by([cur.mid[0] - prev.mid[0], cur.mid[1] - prev.mid[1]], now);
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
            self.camera
                .pan_by([pos[0] - last[0], pos[1] - last[1]], now);
            self.mouse_pan = Some(pos);
        }
    }

    pub fn pan_end(&mut self) {
        if self.mouse_pan.take().is_some() {
            self.camera.cancel_inertia();
        }
    }

    pub fn panning(&self) -> bool {
        self.mouse_pan.is_some()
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
        let mut b = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        let mut add = |r: [f32; 4]| {
            if r.iter().all(|v| v.is_finite()) {
                b = [
                    b[0].min(r[0]),
                    b[1].min(r[1]),
                    b[2].max(r[0] + r[2]),
                    b[3].max(r[1] + r[3]),
                ];
            }
        };
        for l in doc.layers().iter().filter(|l| l.visible) {
            l.stroke_bounds()
                .iter()
                .for_each(|s| add([s[0], s[1], s[2] - s[0], s[3] - s[1]]));
            doc.blocks(l.id).iter().for_each(|k| {
                let rect = self.block_rect(k);
                add(self.block_affine(k).map_or(rect, |a| a.bounds(rect)))
            });
        }
        self.camera.cancel_inertia();
        if b[0] > b[2] {
            (self.camera.zoom, self.camera.offset) = (1.0, [0.0; 2]);
            return;
        }
        let avail = [
            (size[0] - 2.0 * FIT_MARGIN_PX).max(1.0),
            (size[1] - 2.0 * FIT_MARGIN_PX).max(1.0),
        ];
        let zoom = (avail[0] / (b[2] - b[0]).max(1.0)).min(avail[1] / (b[3] - b[1]).max(1.0));
        self.camera.zoom = zoom.clamp(MIN_ZOOM, 1.0);
        self.camera
            .center_on([(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0], size);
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
        let peer = doc.peer_id().to_owned();
        *doc = Document::new();
        doc.set_peer_id(&peer);
        doc.enable_canvas_history();
    }

    pub fn reset(&mut self) {
        let camera = std::mem::take(&mut self.camera);
        let swatches = std::mem::take(&mut self.swatches);
        *self = Self {
            camera,
            swatches,
            text_style: Default::default(),
            flag_types: std::mem::take(&mut self.flag_types),
            flag_type: std::mem::take(&mut self.flag_type),
            flag_pdf_label: std::mem::take(&mut self.flag_pdf_label),
            tool: self.tool,
            pen: self.pen,
            highlighter: self.highlighter,
            eraser: self.eraser,
            pen_barrel_immediate: self.pen_barrel_immediate,
            select_mode: self.select_mode,
            tap_through_ink: self.tap_through_ink,
            zoom_locked: self.zoom_locked,
            ..Self::default()
        };
    }

    /// The tool the user picked: a hardware eraser override doesn't count.
    pub fn selected_tool(&self) -> Tool {
        self.hardware.saved.unwrap_or(self.tool)
    }

    pub fn set_tool(&mut self, tool: Tool) {
        let selected = self.selected_tool();
        // A placement is one action, not a tool to go back to.
        if tool != selected && selected.placed_size().is_none() {
            self.previous = Some(selected);
        }
        self.hardware = Default::default();
        self.erasing.reset();
        self.activate(tool);
        // The text tool restyles the box that is selected.
        if tool != Tool::Text {
            self.selected = None;
            self.sel.group.clear();
            self.sel.point_edit = None;
        }
    }

    /// Switches tools as the user does, which first ends the edit and keeps the stroke in progress.
    pub fn pick_tool(&mut self, doc: &mut Document, tool: Tool) {
        self.set_editing(doc, None);
        self.finish_ink(doc);
        self.set_tool(tool);
    }

    pub(crate) fn finish_ink(&mut self, doc: &mut Document) {
        if let Some((id, _)) = self.live {
            self.stroke_end(doc, id, true);
        }
        if self.snapped.take().is_some()
            && let Some(pd) = self.sel.take_vertex()
        {
            pd.commit(doc);
        }
    }

    /// Places what `tool` places at `at` (screen px), or with the next press when there is no point yet.
    pub fn insert(&mut self, doc: &mut Document, tool: Tool, at: Option<[f32; 2]>) {
        self.pick_tool(doc, tool);
        if let Some(at) = at {
            self.place_block(doc, at);
        }
    }

    /// Goes back to the tool before an unfinished placement.
    pub fn cancel_placement(&mut self) {
        if self.tool.placed_size().is_some() {
            self.set_tool(self.previous.unwrap_or(Tool::Select));
        }
    }

    fn activate(&mut self, tool: Tool) {
        self.tool = tool;
        if !matches!(self.sel.gesture, Gesture::Vertex(_)) {
            self.sel.gesture = Gesture::Idle;
        }
        self.tap = None;
    }

    pub fn editing(&self) -> Option<BlockId> {
        self.editing
    }

    /// Where in the world the tap that started the current edit landed, once.
    pub fn take_edit_at(&mut self) -> Option<[f32; 2]> {
        self.edit_at.take()
    }

    /// Where on screen the insert menu was asked for, once. It waits for the release, as moving on turns the press into a sweep.
    pub fn take_insert_at(&mut self) -> Option<[f32; 2]> {
        self.insert_at.take_if(|_| self.sel.is_idle())
    }

    /// Ending or switching an edit removes the previous block if it was left empty.
    pub fn set_editing(&mut self, doc: &mut Document, id: Option<BlockId>) {
        let id = id.filter(|id| !doc.is_locked(&ElementHandle::Block(*id)));
        let prev = std::mem::replace(&mut self.editing, id);
        if prev != id {
            self.edit_size = match id.and_then(|id| doc.find_block(id)).map(|(_, e)| &e.kind) {
                Some(BlockKind::Latex { src, .. }) => latex::natural_size(src),
                _ => None,
            };
        }
        if let Some(old) = prev.filter(|p| Some(*p) != id)
            && let Some((_, e)) = doc.find_block(old)
            && Self::edit_text(&e.kind).is_some_and(|t| t.trim().is_empty())
        {
            doc.remove_block(old);
        }
    }

    /// The text of a block kind that is edited as a string.
    pub fn edit_text(kind: &BlockKind) -> Option<&str> {
        match kind {
            BlockKind::Text { text, .. } => Some(text),
            BlockKind::Latex { src, .. } => Some(src),
            BlockKind::Pdf { .. }
            | BlockKind::Audio { .. }
            | BlockKind::Page(_)
            | BlockKind::Shape { .. }
            | BlockKind::CodeOutput { .. }
            | BlockKind::Widget { .. }
            | BlockKind::Image(_)
            | BlockKind::Flag { .. } => None,
        }
    }

    /// Writes the text typed into the block being edited, resizing a formula to its new natural size.
    pub fn commit_text(&mut self, doc: &mut Document, typed: &str) {
        let Some((_, el)) = self.editing.and_then(|id| doc.find_block(id)) else {
            return;
        };
        if doc.is_locked(&ElementHandle::Block(el.id))
            || Self::edit_text(&el.kind).is_none_or(|t| t == typed)
        {
            return;
        }
        let (id, rect, kind) = (el.id, el.rect, el.kind.clone());
        // shortcut: the box text is a plain last-writer-wins string; a yrs Text type would merge concurrent edits.
        let kind = match kind {
            BlockKind::Text { size, color, .. } => BlockKind::Text {
                text: typed.to_owned(),
                size,
                color,
            },
            BlockKind::Latex { color, .. } => {
                if let Some(r) = latex::edited_rect(rect, &mut self.edit_size, typed) {
                    doc.set_rect(&ElementHandle::Block(id), r);
                }
                BlockKind::Latex {
                    src: typed.to_owned(),
                    color,
                }
            }
            k => k,
        };
        doc.set_kind(id, kind);
    }

    /// Fits a text block's height to its measured layout; true when it changed.
    pub fn fit_height(&self, doc: &mut Document, id: BlockId, h: f32) -> bool {
        let Some((_, el)) = doc.find_block(id) else {
            return false;
        };
        // As the pin, a box grows to fit and keeps the height it has.
        h - el.rect[3] > 0.01 && doc.set_block_layout_height(id, h)
    }

    /// Re-flows pages and writes their origins and heights into `doc`; true when it changed.
    pub fn settle(&self, doc: &mut Document) -> bool {
        self.flow.sync(doc, |b| self.block_rect(b))
    }

    /// The place in the text and frame-local origin of an element dropped at world `at` on `page`. A space-making element hangs before the
    /// node under `at` (after the last one when `at` is below the text). `own` is the element's id: its current gap is not part of
    /// the layout it is being placed in, so a point inside the gap means the text after it, and positions below it move up by its height.
    fn spot(
        &self,
        doc: &Document,
        page: BlockId,
        at: [f32; 2],
        space: bool,
        own: Option<Id>,
    ) -> Option<(Hang, [f32; 2])> {
        let (
            _,
            Block {
                kind: BlockKind::Page(p),
                rect,
                ..
            },
        ) = doc.find_block(page)?
        else {
            return None;
        };
        let slots = doc.page_slots(page);
        let laid = self.flow.laid(page, p, rect[2], &slots)?;
        let n = laid.paras.len();
        // As the pin, a shared gap stays while one of its members is dragged.
        let own = own.and_then(|id| {
            let k = slots
                .iter()
                .position(|s| s.id == id && s.shared.is_none())?;
            let (s, gap) = (&slots[k], reservations(&slots).1[k]?);
            Some((s.node.min(n), s.gap?, *laid.gaps.get(gap)?))
        });
        let at = doc.frame_point(page, at)?;
        let mut local = [at[0] - rect[0], at[1] - rect[1]];
        if let Some((_, h, top)) = own.filter(|o| local[1] >= o.2 && local[1] < o.2 + o.1) {
            local[1] = top + h;
        }
        let shift = |idx: usize| own.filter(|o| o.0 < n && o.0 <= idx).map_or(0.0, |o| o.1);
        if !space {
            let hang = laid.hang_at(local);
            let top = laid.node_top(hang.node) - shift(hang.node);
            return Some((hang, [0.0, top]));
        }
        let idx = laid.hit(local).pos.node;
        if let Some((bottom, gap)) = laid.end().filter(|e| local[1] > e.0) {
            return Some((n.into(), [0.0, bottom + gap - shift(n)]));
        }
        Some((idx.into(), [0.0, laid.node_top(idx) - shift(idx)]))
    }

    pub(crate) fn attach(
        &self,
        doc: &mut Document,
        e: &ElementHandle,
        page: BlockId,
        at: [f32; 2],
        space: bool,
    ) -> Option<ElementHandle> {
        let (node, origin) = self.spot(doc, page, at, space, own_id(e))?;
        doc.anchor(e, page, node, origin, space)
    }

    // ponytail: text reflows when the drag is released, not live under the pointer.
    /// After a move or resize an anchored element stays anchored where it touches its page and is released where it no longer does.
    fn rehang(&self, doc: &mut Document, e: ElementHandle) -> ElementHandle {
        let Some((page, space)) = doc.anchored(&e) else {
            return e;
        };
        if matches!(&e, ElementHandle::Ink { page, id } if doc.pdf_ink_target(*page, *id).is_some())
            || matches!(
                doc.find_block(page),
                Some((
                    _,
                    Block {
                        kind: BlockKind::Pdf { .. },
                        ..
                    }
                ))
            )
        {
            return e;
        }
        let shown = doc.bounds(&e).and_then(|b| match doc.frame_affine(page) {
            Some(affine) => Some(affine.inverse()?.bounds(b)),
            None => Some(b),
        });
        let touch = shown.and_then(|b| match doc.find_block(page)? {
            (
                _,
                Block {
                    kind: BlockKind::Page(p),
                    rect,
                    ..
                },
            ) => p
                .overlap(*rect, b)
                .map(|at| doc.frame_affine(page).map_or(at, |a| a.apply(at))),
            _ => None,
        });
        let moved = match touch {
            Some(at) => self.attach(doc, &e, page, at, space),
            None => doc.unanchor(&e),
        };
        moved.unwrap_or(e)
    }

    pub fn pointer(
        &mut self,
        doc: &mut Document,
        id: u64,
        phase: Phase,
        pos: [f32; 2],
        pressure: f32,
        predicted: bool,
    ) {
        self.pointer_at(doc, id, phase, pos, pressure, predicted, Instant::now());
    }

    /// `pointer` for a sample received at `at`, which the eraser's scrub speed is measured against.
    #[allow(clippy::too_many_arguments)]
    pub fn pointer_at(
        &mut self,
        doc: &mut Document,
        id: u64,
        phase: Phase,
        pos: [f32; 2],
        pressure: f32,
        predicted: bool,
        at: Instant,
    ) {
        if predicted && self.ruler_owner == Some((false, id)) {
            return;
        }
        let idle =
            !predicted && self.live.is_none() && self.snapped.is_none() && self.sel.is_idle();
        if self.ruler_pointer((false, id), phase, pos, idle) {
            return;
        }
        if self.tool.ink_profile().is_some() {
            return self.pen(doc, id, phase, pos, pressure, predicted);
        }
        if self.tool == Tool::Eraser {
            if !predicted {
                self.eraser_pointer(id, phase, pos, at);
            }
            return;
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
    fn ruler_pointer(
        &mut self,
        key: (bool, u64),
        phase: Phase,
        pos: [f32; 2],
        can_start: bool,
    ) -> bool {
        let world = self.camera.screen_to_world(pos);
        if phase == Phase::Started
            && can_start
            && self.ruler_owner.is_none()
            && self.ruler.begin_drag(world, self.camera.zoom)
        {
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
            let [min, max] = self
                .visible
                .unwrap_or([[0.0; 2], size])
                .map(|p| self.camera.screen_to_world(p));
            self.ruler.show(min, max);
        }
    }

    fn tap_pointer(&mut self, doc: &mut Document, id: u64, phase: Phase, pos: [f32; 2]) {
        if self.tool.placed_size().is_some() {
            if phase == Phase::Started {
                self.place_block(doc, pos);
            }
            return;
        }
        match phase {
            // A press away from the box being edited only ends the edit.
            Phase::Started if self.editing.is_some() => self.set_editing(doc, None),
            Phase::Started => self.tap = Some((id, pos, pos)),
            Phase::Moved => {
                if let Some((_, _, to)) = self.tap.as_mut().filter(|t| t.0 == id) {
                    *to = pos;
                }
            }
            Phase::Cancelled => self.tap = None,
            Phase::Ended => {
                let Some((_, from, _)) = self.tap.take().filter(|t| t.0 == id) else {
                    return;
                };
                if self.tool == Tool::Flag {
                    self.place_flag(doc, from, pos);
                } else {
                    self.text_box(doc, from, pos);
                }
            }
        }
    }

    /// Adds the formula or page the tool places, its corner at `pos` (screen px), and hands over to the select tool.
    fn place_block(&mut self, doc: &mut Document, pos: [f32; 2]) {
        let Some(([w, h], kind)) = self.tool.placed() else {
            return;
        };
        let world = self.camera.screen_to_world(pos);
        let formula = matches!(kind, BlockKind::Latex { .. });
        let layer = self.target_layer(doc);
        let Some(id) = doc.add_block(layer, [world[0], world[1], w, h], kind) else {
            return;
        };
        self.set_tool(Tool::Select);
        self.select(doc, Some(ElementHandle::Block(id)));
        if formula {
            self.edit_at = Some(world);
            self.set_editing(doc, Some(id));
        }
    }

    /// A click edits the text box under it; elsewhere it adds one, as a drag does at the size drawn, and hands over to the select tool.
    fn text_box(&mut self, doc: &mut Document, from: [f32; 2], to: [f32; 2]) {
        let click = is_click(from, to);
        let [a, b] = [from, to].map(|p| self.camera.screen_to_world(p));
        let hit = doc.hit(b, 0.0, false, |k| caps(k).tool == Some(Tool::Text));
        let id = if let Some(ElementHandle::Block(id)) = hit.filter(|_| click) {
            self.sel.group.clear();
            id
        } else {
            let style = &self.text_style;
            let size = f32::from(style.size);
            let rect = if click {
                [a[0], a[1], TEXT_BOX[0], TEXT_BOX[1]]
            } else {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    (a[0] - b[0]).abs().max(MIN_TEXT_W),
                    (a[1] - b[1]).abs().max(size * LINE_HEIGHT),
                ]
            };
            let face = TextFace {
                family: Some(style.family.as_str().into()),
                ..Default::default()
            };
            let color = style.color.map_or(0, |rgb| palette::declare(doc, rgb));
            let kind = BlockKind::Text {
                text: String::new(),
                size,
                color: color.into(),
            };
            let layer = self.target_layer(doc);
            let Some(id) = doc.add_text_block(layer, rect, kind, &face) else {
                return;
            };
            self.set_tool(Tool::Select);
            id
        };
        self.select(doc, Some(ElementHandle::Block(id)));
        self.edit_at = Some(b);
        self.set_editing(doc, Some(id));
    }

    /// The text box being drawn, as opposite corners in screen px.
    pub fn drawn_box(&self) -> Option<[[f32; 2]; 2]> {
        let (_, from, to) = self.tap.filter(|_| self.tool == Tool::Text)?;
        (!is_click(from, to)).then_some([from, to])
    }
}
