use web_time::Instant;

use crate::{
    camera::Camera,
    doc::{Document, LayerId},
    element::{Blobs, Element, ElementId, ElementKind},
    stroke::{self, P3},
    synth,
};

pub const STROKE_WIDTH: f32 = 3.0;
// Streamline length in screen px (0 = raw); an EMA over path length, since a per-event lerp vanishes on a 1000 Hz mouse.
const STREAMLINE_PX: f32 = 3.0;
const SETTLE_PX: f32 = 8.0;
const WINDOW_MAX: usize = 64;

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

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Selection {
    Element(ElementId),
    Stroke { layer: LayerId, index: u32 },
}

struct StrokeDrag {
    layer: LayerId,
    index: u32,
    start: [f32; 2],
    /// Uncommitted offset: pointer moves never write the document.
    delta: [f32; 2],
}

struct ElementDrag {
    id: ElementId,
    resize: bool,
    start: [f32; 2],
    base: [f32; 4],
    /// Uncommitted rect: pointer moves never write the document.
    rect: [f32; 4],
}

#[derive(Default)]
struct LiveStroke {
    id: Option<u64>,
    settled: Vec<P3>,
    window: Vec<P3>,
    simp: Vec<P3>,
    scratch: Vec<(usize, usize)>,
    tail: Vec<P3>,
    ema: f32,
    input: [f32; 2],
    tail_input: [f32; 2],
}

impl LiveStroke {
    fn clear(&mut self) {
        self.settled.clear();
        self.window.clear();
        self.simp.clear();
        self.tail.clear();
    }

    fn resimplify(&mut self) {
        stroke::rdp(&self.window, stroke::COMMIT_TOL, &mut self.simp, &mut self.scratch);
    }

    // The anchor (window[0]) must stay equal to settled.last().
    fn push(&mut self, p: P3) {
        let n = self.window.len();
        match self.window.last_mut() {
            None => {
                self.settled.push(p);
                self.window.push(p);
                self.simp.push(p);
                return;
            }
            Some(l) if n > 1 && (p[0] - l[0]).hypot(p[1] - l[1]) < 1.0 / 16.0 => *l = p,
            Some(_) => self.window.push(p),
        }
        self.resimplify();
    }

    fn settle_to(&mut self, k: usize) {
        self.settled.extend_from_slice(&self.simp[1..=k]);
        // rdp keeps copies of window points in order, so the first match is the kept one.
        let at = self.window.iter().skip(1).position(|w| *w == self.simp[k]).map_or(0, |i| i + 1);
        self.window.drain(..at);
        self.resimplify();
    }

    fn settle(&mut self, zoom: f32) {
        let p = *self.window.last().unwrap();
        let far = |q: &P3| (q[0] - p[0]).hypot(q[1] - p[1]) * zoom > SETTLE_PX;
        if let Some(k) = (1..self.simp.len() - 1).rev().find(|&k| far(&self.simp[k])) {
            self.settle_to(k);
        }
        if self.window.len() > WINDOW_MAX {
            // A straight run keeps no interior point; freeze one anyway so the window stays bounded.
            if self.simp.len() == 2 {
                self.simp.insert(1, self.window[self.window.len() - 2]);
            }
            self.settle_to(self.simp.len() - 2);
        }
    }
}

struct Pinch {
    mid: [f32; 2],
    dist: f32,
}

pub struct Canvas {
    pub doc: Document,
    pub camera: Camera,
    pub blobs: Blobs,
    pub tool: Tool,
    pub selected: Option<Selection>,
    pub editing: Option<ElementId>,
    drag: Option<ElementDrag>,
    stroke_drag: Option<StrokeDrag>,
    // A remote update can reorder stroke indices, so a stroke selection only holds within one epoch.
    stroke_epoch: u64,
    tap: Option<(u64, [f32; 2])>,
    active: Option<LayerId>,
    live: LiveStroke,
    fingers: Vec<(u64, [f32; 2])>,
    last_pinch: Option<Pinch>,
    mouse_pan: Option<[f32; 2]>,
    synth_next: u32,
}

impl Default for Canvas {
    fn default() -> Self {
        let doc = Document::new();
        Self {
            blobs: Blobs::new(doc.client_id()),
            doc,
            camera: Camera::default(),
            tool: Tool::Pen,
            selected: None,
            editing: None,
            drag: None,
            stroke_drag: None,
            stroke_epoch: 0,
            tap: None,
            active: None,
            live: LiveStroke::default(),
            fingers: Vec::new(),
            last_pinch: None,
            mouse_pan: None,
            synth_next: 0,
        }
    }
}

impl Canvas {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_layer(&self) -> Option<LayerId> {
        let layers = self.doc.layers();
        match &self.active {
            Some(a) if layers.iter().any(|l| l.id == *a) => Some(a.clone()),
            _ => layers.last().map(|l| l.id.clone()),
        }
    }

    pub fn set_active_layer(&mut self, id: &str) {
        self.active = self.doc.layers().iter().find(|l| &*l.id == id).map(|l| l.id.clone());
    }

    fn target_layer(&mut self) -> LayerId {
        let id = self.active_layer().unwrap_or_else(|| self.doc.add_layer());
        self.active = Some(id.clone());
        id
    }

    pub fn animating(&self) -> bool {
        self.live.id.is_some() || !self.fingers.is_empty() || self.mouse_pan.is_some() || self.camera.inertia_running()
    }

    pub fn drawing(&self) -> bool {
        self.live.id.is_some()
    }

    pub fn tick(&mut self, now: Instant) {
        self.camera.tick(now);
    }

    pub fn stroke_begin(&mut self, id: u64, pos: [f32; 2], pressure: f32) {
        if self.live.id.is_some() {
            return;
        }
        self.camera.cancel_inertia();
        self.live.id = Some(id);
        self.live.clear();
        self.live.ema = pressure;
        self.stroke_point(id, pos, pressure, false);
    }

    pub fn stroke_point(&mut self, id: u64, pos: [f32; 2], pressure: f32, predicted: bool) {
        if self.live.id != Some(id) {
            return;
        }
        let w = self.camera.screen_to_world(pos);
        let (prev, prev_in) = match self.live.tail.last() {
            Some(t) if predicted => (Some(t), self.live.tail_input),
            _ => (self.live.window.last(), self.live.input),
        };
        let step = (w[0] - prev_in[0]).hypot(w[1] - prev_in[1]) * self.camera.zoom;
        let t = 1.0 - (-step / STREAMLINE_PX.max(1e-6)).exp();
        let p = prev.map_or(w, |p| [p[0] + (w[0] - p[0]) * t, p[1] + (w[1] - p[1]) * t]);
        let mut ema = self.live.ema;
        let r = stroke::radius(STROKE_WIDTH, &mut ema, pressure);
        if predicted {
            self.live.tail_input = w;
            self.live.tail.push([p[0], p[1], r]);
        } else {
            self.live.ema = ema;
            self.live.input = w;
            self.live.tail.clear();
            self.live.push([p[0], p[1], r]);
            self.live.settle(self.camera.zoom);
        }
    }

    pub fn stroke_end(&mut self, id: u64, commit: bool) {
        if self.live.id != Some(id) {
            return;
        }
        self.live.id = None;
        self.live.tail.clear();
        if commit {
            // Streamline lags behind the pointer; land the stroke where the input actually ended.
            if let Some(&[.., r]) = self.live.window.last() {
                self.live.push([self.live.input[0], self.live.input[1], r]);
            }
            let mut pts = std::mem::take(&mut self.live.settled);
            pts.extend_from_slice(self.live.simp.get(1..).unwrap_or(&[]));
            if !pts.is_empty() {
                let layer = self.target_layer();
                self.doc.add_stroke(&layer, &stroke::pack_stroke(&pts, 0));
            }
        }
        self.live.clear();
    }

    pub fn pen(&mut self, id: u64, phase: Phase, pos: [f32; 2], pressure: f32, predicted: bool) {
        match phase {
            Phase::Started if !predicted => self.stroke_begin(id, pos, pressure),
            Phase::Started | Phase::Moved => self.stroke_point(id, pos, pressure, predicted),
            Phase::Ended => {
                if !predicted {
                    self.stroke_point(id, pos, pressure, false);
                }
                self.stroke_end(id, true);
            }
            Phase::Cancelled => self.stroke_end(id, false),
        }
    }

    pub fn live_points(&self) -> impl Iterator<Item = &P3> {
        let l = &self.live;
        l.settled.iter().chain(l.simp.get(1..).unwrap_or(&[])).chain(&l.tail)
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
        if self.live.id.is_some() {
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

    pub fn synth(&mut self, n: u32) {
        if self.doc.layers().iter().all(|l| l.strokes() == 0) {
            (self.camera.zoom, self.camera.offset) = (0.1, [60.0, 60.0]);
        }
        let layer = self.target_layer();
        let doc = &mut self.doc;
        synth::generate(self.synth_next, n, |pts, color| {
            let l0 = stroke::simplify(pts, color);
            if !l0.is_empty() {
                doc.add_stroke(&layer, &l0);
            }
        });
        self.synth_next += n;
    }

    pub fn clear(&mut self) {
        let camera = std::mem::take(&mut self.camera);
        *self = Self { camera, tool: self.tool, ..Self::default() };
    }
}

impl Canvas {
    pub fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        self.drag = None;
        self.stroke_drag = None;
        self.tap = None;
    }

    pub fn stop_editing(&mut self) {
        self.editing = None;
    }

    pub fn delete_selected(&mut self) {
        let stroke = self.selected_stroke().map(|(l, i)| (l.clone(), i));
        match self.selected.take() {
            Some(Selection::Element(id)) => self.doc.remove_element(&id),
            Some(Selection::Stroke { .. }) => {
                if let Some((layer, index)) = stroke {
                    self.doc.remove_stroke(&layer, index);
                }
            }
            None => {}
        }
        self.editing = None;
        self.drag = None;
        self.stroke_drag = None;
    }

    /// The selected stroke, if it still exists as selected: not since a remote update or past the layer's end.
    pub fn selected_stroke(&self) -> Option<(&LayerId, u32)> {
        let Some(Selection::Stroke { layer, index }) = &self.selected else { return None };
        let l = self.doc.layers().iter().find(|l| l.id == *layer)?;
        (self.stroke_epoch == self.doc.epoch() && *index < l.strokes()).then_some((&l.id, *index))
    }

    pub fn stroke_drag(&self) -> Option<(&LayerId, u32, [f32; 2])> {
        let d = self.stroke_drag.as_ref()?;
        self.selected_stroke().filter(|(l, i)| **l == d.layer && *i == d.index)?;
        Some((&d.layer, d.index, d.delta))
    }

    /// Selected stroke bounds, offset by an in-progress drag.
    pub fn selected_stroke_bounds(&self) -> Option<[f32; 4]> {
        let (layer, index) = self.selected_stroke()?;
        let b = self.doc.layers().iter().find(|l| l.id == *layer)?.stroke_bounds()[index as usize];
        let [dx, dy] = self.stroke_drag().map_or([0.0; 2], |d| d.2);
        Some([b[0] + dx, b[1] + dy, b[2] + dx, b[3] + dy])
    }

    fn commit_stroke_move(&mut self, layer: LayerId, index: u32, [dx, dy]: [f32; 2]) {
        let Some(l0) = self.doc.stroke(&layer, index) else { return };
        let moved: Vec<_> = l0
            .iter()
            .map(|w| {
                let ([x, y, r], color, cont) = stroke::unpack(*w);
                stroke::pack([x + dx, y + dy, r], color, cont)
            })
            .collect();
        self.doc.remove_stroke(&layer, index);
        self.doc.add_stroke(&layer, &moved);
        let index = self.doc.layers().iter().find(|l| l.id == layer).map_or(0, |l| l.strokes() - 1);
        self.selected = Some(Selection::Stroke { layer, index });
    }

    /// The rect to draw and hit-test: the in-progress drag overrides the document.
    pub fn element_rect(&self, e: &Element) -> [f32; 4] {
        match &self.drag {
            Some(d) if d.id == e.id => d.rect,
            _ => e.rect,
        }
    }

    pub fn selected_element(&self) -> Option<(&Element, [f32; 4])> {
        let Some(Selection::Element(id)) = &self.selected else { return None };
        let (_, e) = self.doc.find_element(id)?;
        Some((e, self.element_rect(e)))
    }

    // shortcut: linear scan, fine to ~10k elements; add a spatial index beyond that.
    pub fn hit_test(&self, world: [f32; 2], accept: impl Fn(&ElementKind) -> bool) -> Option<ElementId> {
        match self.hit(world, accept, false) {
            Some(Selection::Element(id)) => Some(id),
            _ => None,
        }
    }

    // Ink draws above elements, so within a layer strokes are tested first.
    fn hit(&self, world: [f32; 2], accept: impl Fn(&ElementKind) -> bool, strokes: bool) -> Option<Selection> {
        let inside = |r: [f32; 4]| world[0] >= r[0] && world[0] <= r[0] + r[2] && world[1] >= r[1] && world[1] <= r[1] + r[3];
        let tol = STROKE_HIT_PX / self.camera.zoom;
        let near = |b: &[f32; 4]| world[0] >= b[0] - tol && world[0] <= b[2] + tol && world[1] >= b[1] - tol && world[1] <= b[3] + tol;
        for l in self.doc.layers().iter().rev().filter(|l| l.visible) {
            let stroke = strokes.then(|| {
                let bounds = l.stroke_bounds().iter().enumerate().rev();
                bounds.filter(|(_, b)| near(b)).find(|(i, _)| self.doc.stroke(&l.id, *i as u32).is_some_and(|l0| stroke::hits(&l0, world, tol)))
            });
            if let Some(Some((index, _))) = stroke {
                return Some(Selection::Stroke { layer: l.id.clone(), index: index as u32 });
            }
            if let Some(e) = self.doc.elements(&l.id).iter().rev().find(|e| accept(&e.kind) && inside(self.element_rect(e))) {
                return Some(Selection::Element(e.id.clone()));
            }
        }
        None
    }

    pub fn pointer(&mut self, id: u64, phase: Phase, pos: [f32; 2], pressure: f32, predicted: bool) {
        if self.tool == Tool::Pen {
            return self.pen(id, phase, pos, pressure, predicted);
        }
        if predicted {
            return;
        }
        match self.tool {
            Tool::Select => self.select_pointer(phase, pos),
            _ => self.tap_pointer(id, phase, pos),
        }
    }

    fn select_pointer(&mut self, phase: Phase, pos: [f32; 2]) {
        let world = self.camera.screen_to_world(pos);
        match phase {
            Phase::Started => {
                if self.drag.is_some() || self.stroke_drag.is_some() {
                    return;
                }
                let on_handle = self.selected_element().filter(|(_, r)| {
                    let reach = HANDLE_PX / self.camera.zoom;
                    (world[0] - (r[0] + r[2])).abs() <= reach && (world[1] - (r[1] + r[3])).abs() <= reach
                });
                let (sel, resize) = match (on_handle, self.hit(world, |_| true, true)) {
                    (Some((e, _)), _) => (Some(Selection::Element(e.id.clone())), true),
                    (None, hit) => (hit, false),
                };
                let id = match &sel {
                    Some(Selection::Element(id)) => Some(id.clone()),
                    _ => None,
                };
                if self.editing != id {
                    self.editing = None;
                }
                if let Some(Selection::Stroke { layer, index }) = &sel {
                    self.stroke_epoch = self.doc.epoch();
                    self.stroke_drag = Some(StrokeDrag { layer: layer.clone(), index: *index, start: world, delta: [0.0; 2] });
                }
                self.selected = sel;
                let rect = id.as_deref().and_then(|i| self.doc.find_element(i)).map(|(_, e)| e.rect);
                self.drag = id.zip(rect).map(|(id, base)| ElementDrag { id, resize, start: world, base, rect: base });
            }
            Phase::Moved => {
                let zoom = self.camera.zoom;
                if let Some(d) = &mut self.stroke_drag {
                    let delta = [world[0] - d.start[0], world[1] - d.start[1]];
                    // Pencil taps jitter; without slop a select would re-add the stroke on top.
                    if d.delta != [0.0; 2] || delta[0].hypot(delta[1]) * zoom > TAP_SLOP_PX {
                        d.delta = delta;
                    }
                    return;
                }
                let Some(d) = &mut self.drag else { return };
                let dx = world[0] - d.start[0];
                let dy = world[1] - d.start[1];
                let [x, y, w, h] = d.base;
                d.rect = if !d.resize {
                    [x + dx, y + dy, w, h]
                } else if matches!(self.doc.find_element(&d.id), Some((_, Element { kind: ElementKind::Text { .. }, .. }))) {
                    [x, y, (w + dx).max(MIN_W), h]
                } else {
                    let s = ((w + dx) / w.max(1e-3)).max((h + dy) / h.max(1e-3)).max(MIN_W / w.max(1e-3));
                    [x, y, w * s, h * s]
                };
            }
            Phase::Ended => {
                if let Some((layer, index, delta)) = self.stroke_drag().map(|(l, i, d)| (l.clone(), i, d))
                    && delta != [0.0; 2]
                {
                    self.commit_stroke_move(layer, index, delta);
                }
                self.stroke_drag = None;
                if let Some(d) = self.drag.take()
                    && d.rect != d.base
                {
                    self.doc.set_rect(&d.id, d.rect);
                }
            }
            Phase::Cancelled => {
                self.drag = None;
                self.stroke_drag = None;
            }
        }
    }

    fn tap_pointer(&mut self, id: u64, phase: Phase, pos: [f32; 2]) {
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
                let hit = self.hit_test(world, |k| matches!(k, ElementKind::Latex { .. }) == latex && !matches!(k, ElementKind::Pdf { .. }));
                let id = hit.or_else(|| {
                    let layer = self.target_layer();
                    let (size, kind) = if latex {
                        ([140.0, 44.0], ElementKind::Latex { src: String::new(), color: 0 })
                    } else {
                        ([240.0, 32.0], ElementKind::Text { text: String::new(), size: 24.0, color: 0 })
                    };
                    self.doc.add_element(&layer, [world[0], world[1], size[0], size[1]], kind)
                });
                self.selected = id.clone().map(Selection::Element);
                self.editing = id;
            }
        }
    }
}
