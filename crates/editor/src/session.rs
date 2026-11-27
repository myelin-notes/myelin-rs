use myelin_core::{
    camera::Camera,
    doc::{Document, LayerId, Target},
    element::{Element, ElementId, ElementKind},
    stroke::{self, P3},
    synth,
};
use web_time::Instant;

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
}

const HANDLE_PX: f32 = 12.0;
const STROKE_HIT_PX: f32 = 6.0;
const TAP_SLOP_PX: f32 = 8.0;
const MIN_W: f32 = 8.0;

enum Drag {
    Stroke {
        layer: LayerId,
        index: u32,
        start: [f32; 2],
        /// Uncommitted offset: pointer moves never write the document.
        delta: [f32; 2],
    },
    Element {
        id: ElementId,
        resize: bool,
        start: [f32; 2],
        base: [f32; 4],
        /// Uncommitted rect: pointer moves never write the document.
        rect: [f32; 4],
    },
}

struct Pinch {
    mid: [f32; 2],
    dist: f32,
}

#[derive(Default)]
pub struct Session {
    pub camera: Camera,
    pub tool: Tool,
    pub selected: Option<Target>,
    pub editing: Option<ElementId>,
    active: Option<LayerId>,
    // A remote update can reorder stroke indices, so a stroke selection only holds within one epoch.
    selected_epoch: u64,
    live: Option<(u64, stroke::Builder)>,
    drag: Option<Drag>,
    tap: Option<(u64, [f32; 2])>,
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

    fn target_layer(&mut self, doc: &mut Document) -> LayerId {
        let id = self.active_layer(doc).unwrap_or_else(|| doc.add_layer());
        self.active = Some(id);
        id
    }

    pub fn animating(&self) -> bool {
        self.live.is_some() || !self.fingers.is_empty() || self.mouse_pan.is_some() || self.camera.inertia_running()
    }

    pub fn tick(&mut self, now: Instant) {
        self.camera.tick(now);
    }

    pub fn live_points(&self) -> impl Iterator<Item = &P3> {
        self.live.iter().flat_map(|(_, b)| b.points())
    }

    fn stroke_begin(&mut self, id: u64, pos: [f32; 2], pressure: f32) {
        if self.live.is_some() {
            return;
        }
        self.camera.cancel_inertia();
        self.live = Some((id, stroke::Builder::new(pressure)));
        self.stroke_point(id, pos, pressure, false);
    }

    fn stroke_point(&mut self, id: u64, pos: [f32; 2], pressure: f32, predicted: bool) {
        let Some((live, b)) = &mut self.live else { return };
        if *live == id {
            b.point(self.camera.screen_to_world(pos), pressure, self.camera.zoom, predicted);
        }
    }

    fn stroke_end(&mut self, doc: &mut Document, id: u64, commit: bool) {
        if self.live.as_ref().is_none_or(|(i, _)| *i != id) {
            return;
        }
        let Some((_, b)) = self.live.take() else { return };
        if commit {
            let pts = b.finish();
            if !pts.is_empty() {
                let layer = self.target_layer(doc);
                doc.add_stroke(layer, &stroke::pack_stroke(&pts, 0));
            }
        }
    }

    fn pen(&mut self, doc: &mut Document, id: u64, phase: Phase, pos: [f32; 2], pressure: f32, predicted: bool) {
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

    pub fn touch(&mut self, id: u64, phase: Phase, pos: [f32; 2], now: Instant) {
        let ended = matches!(phase, Phase::Ended | Phase::Cancelled);
        let known = self.fingers.iter().position(|f| f.0 == id);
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
                    self.camera.zoom_around(cur.mid, self.camera.zoom * cur.dist / prev.dist);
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
            self.camera.zoom_around(pos, self.camera.zoom * (0.0025 * delta[1]).exp());
        } else {
            self.camera.offset[0] += delta[0] / self.camera.zoom;
            self.camera.offset[1] += delta[1] / self.camera.zoom;
        }
    }

    pub fn pinch(&mut self, pos: [f32; 2], delta: f32) {
        self.camera.zoom_around(pos, self.camera.zoom * (1.0 + delta));
    }

    pub fn synth(&mut self, doc: &mut Document, n: u32) {
        if doc.layers().iter().all(|l| l.strokes() == 0) {
            (self.camera.zoom, self.camera.offset) = (0.1, [60.0, 60.0]);
        }
        let layer = self.target_layer(doc);
        synth::fill(doc, layer, self.synth_next, n);
        self.synth_next += n;
    }

    pub fn reset(&mut self) {
        let camera = std::mem::take(&mut self.camera);
        *self = Self { camera, tool: self.tool, ..Self::default() };
    }

    pub fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        self.drag = None;
        self.tap = None;
    }

    pub fn delete_selected(&mut self, doc: &mut Document) {
        let stroke = self.selected_stroke(doc).map(|(layer, index)| Target::Stroke { layer, index });
        let target = match self.selected.take() {
            Some(Target::Stroke { .. }) => stroke,
            t => t,
        };
        if let Some(t) = target {
            doc.remove(&t);
        }
        self.editing = None;
        self.drag = None;
    }

    /// The selected stroke, if it still exists as selected: not since a remote update or past the layer's end.
    pub fn selected_stroke(&self, doc: &Document) -> Option<(LayerId, u32)> {
        let Some(Target::Stroke { layer, index }) = &self.selected else { return None };
        let l = doc.layers().iter().find(|l| l.id == *layer)?;
        (self.selected_epoch == doc.epoch() && *index < l.strokes()).then_some((l.id, *index))
    }

    pub fn stroke_drag(&self, doc: &Document) -> Option<(LayerId, u32, [f32; 2])> {
        let Some(Drag::Stroke { layer, index, delta, .. }) = &self.drag else { return None };
        self.selected_stroke(doc).filter(|(l, i)| l == layer && i == index)?;
        Some((*layer, *index, *delta))
    }

    /// Selected stroke bounds, offset by an in-progress drag.
    pub fn selected_stroke_bounds(&self, doc: &Document) -> Option<[f32; 4]> {
        let (layer, index) = self.selected_stroke(doc)?;
        let b = doc.layers().iter().find(|l| l.id == layer)?.stroke_bounds()[index as usize];
        let [dx, dy] = self.stroke_drag(doc).map_or([0.0; 2], |d| d.2);
        Some([b[0] + dx, b[1] + dy, b[2] + dx, b[3] + dy])
    }

    /// The rect to draw: the in-progress drag overrides the document.
    pub fn element_rect(&self, e: &Element) -> [f32; 4] {
        match &self.drag {
            Some(Drag::Element { id, rect, .. }) if *id == e.id => *rect,
            _ => e.rect,
        }
    }

    pub fn selected_element<'d>(&self, doc: &'d Document) -> Option<(&'d Element, [f32; 4])> {
        let Some(Target::Element(id)) = &self.selected else { return None };
        let (_, e) = doc.find_element(*id)?;
        Some((e, self.element_rect(e)))
    }

    pub fn pointer(&mut self, doc: &mut Document, id: u64, phase: Phase, pos: [f32; 2], pressure: f32, predicted: bool) {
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

    fn select_pointer(&mut self, doc: &mut Document, phase: Phase, pos: [f32; 2]) {
        let world = self.camera.screen_to_world(pos);
        let zoom = self.camera.zoom;
        match phase {
            Phase::Started => {
                if self.drag.is_some() {
                    return;
                }
                let on_handle = self.selected_element(doc).filter(|(_, r)| {
                    let reach = HANDLE_PX / zoom;
                    (world[0] - (r[0] + r[2])).abs() <= reach && (world[1] - (r[1] + r[3])).abs() <= reach
                });
                let (sel, resize) = match (on_handle, doc.hit(world, STROKE_HIT_PX / zoom, true, |_| true)) {
                    (Some((e, _)), _) => (Some(Target::Element(e.id)), true),
                    (None, hit) => (hit, false),
                };
                let id = match sel {
                    Some(Target::Element(id)) => Some(id),
                    _ => None,
                };
                if self.editing != id {
                    self.editing = None;
                }
                self.drag = match &sel {
                    Some(Target::Stroke { layer, index }) => {
                        self.selected_epoch = doc.epoch();
                        Some(Drag::Stroke { layer: *layer, index: *index, start: world, delta: [0.0; 2] })
                    }
                    _ => id
                        .and_then(|i| doc.find_element(i))
                        .map(|(_, e)| Drag::Element { id: e.id, resize, start: world, base: e.rect, rect: e.rect }),
                };
                self.selected = sel;
            }
            Phase::Moved => match &mut self.drag {
                Some(Drag::Stroke { start, delta, .. }) => {
                    let d = [world[0] - start[0], world[1] - start[1]];
                    // Pencil taps jitter; without slop a select would re-add the stroke on top.
                    if *delta != [0.0; 2] || d[0].hypot(d[1]) * zoom > TAP_SLOP_PX {
                        *delta = d;
                    }
                }
                Some(Drag::Element { id, resize, start, base, rect }) => {
                    let dx = world[0] - start[0];
                    let dy = world[1] - start[1];
                    let [x, y, w, h] = *base;
                    *rect = if !*resize {
                        [x + dx, y + dy, w, h]
                    } else if matches!(doc.find_element(*id), Some((_, Element { kind: ElementKind::Text { .. }, .. }))) {
                        [x, y, (w + dx).max(MIN_W), h]
                    } else {
                        let s = ((w + dx) / w.max(1e-3)).max((h + dy) / h.max(1e-3)).max(MIN_W / w.max(1e-3));
                        [x, y, w * s, h * s]
                    };
                }
                None => {}
            },
            Phase::Ended => {
                if let Some((layer, index, delta)) = self.stroke_drag(doc)
                    && delta != [0.0; 2]
                    && let Some(index) = doc.move_stroke(layer, index, delta)
                {
                    self.selected = Some(Target::Stroke { layer, index });
                }
                if let Some(Drag::Element { id, base, rect, .. }) = self.drag.take()
                    && rect != base
                {
                    doc.set_rect(id, rect);
                }
            }
            Phase::Cancelled => self.drag = None,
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
                let latex = self.tool == Tool::Latex;
                let hit = doc.hit(world, 0.0, false, |k| matches!(k, ElementKind::Latex { .. }) == latex && !matches!(k, ElementKind::Pdf { .. }));
                let id = match hit {
                    Some(Target::Element(id)) => Some(id),
                    _ => {
                        let layer = self.target_layer(doc);
                        let (size, kind) = if latex {
                            ([140.0, 44.0], ElementKind::Latex { src: String::new(), color: 0 })
                        } else {
                            ([240.0, 32.0], ElementKind::Text { text: String::new(), size: 24.0, color: 0 })
                        };
                        doc.add_element(layer, [world[0], world[1], size[0], size[1]], kind)
                    }
                };
                self.selected = id.map(Target::Element);
                self.editing = id;
            }
        }
    }
}
