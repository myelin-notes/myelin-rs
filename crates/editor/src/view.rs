use std::{cell::RefCell, collections::{HashMap, HashSet}, ops::Range, rc::Rc};

use web_time::{Duration, Instant};

use futures::{
    StreamExt,
    channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded},
    future::poll_fn,
};
use gpui::{
    App, BackgroundExecutor, Context, DevicePixels, DispatchPhase, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PinchEvent,
    Point, Pixels, Render, ScrollDelta, ScrollWheelEvent, TouchEvent, TouchPhase, Window, WindowInsets, canvas,
    div, prelude::*, size,
};
use ui::Theme;
use gpui_wgpu::{WgpuContextHandle, WgpuRenderTarget};
use mobl_adapter::{
    pen::{self, PenSample},
    touch,
};

use myelin_core::{
    block::BlockKind,
    doc::{Document, ElementHandle, LayerId},
    stroke,
};

use crate::{
    blocks::{audio::{self, AudioIo, AudioRenderer}, edit::Edit, RendererInit, VisibleBlock, PrepareCtx, latex::LatexRenderer, page::PageRenderer, pdf::PdfRenderer, shape, text::TextRenderer},
    gpu::{GpuInk, LevelMover},
    ink::{self, Ink},
    render::{FillVertex, Frame, LayerDraw, Quad, Renderer, target_color},
    palette,
    session::{Phase, Session},
    textures::TextureCache,
};

mod hud;

pub use hud::Editor;

const MARGIN_PX: f32 = 2.0;
const MOUSE_ID: u64 = u64::MAX;
const SYNTH_BATCH: u32 = 10_000;
const CULL_MARGIN_PX: f32 = 64.0;

/// A platform event stream readable both by a waking task and synchronously at the top of `render`.
struct Feed<T> {
    rx: RefCell<UnboundedReceiver<T>>,
    queue: RefCell<Vec<(T, Instant)>>,
}

impl<T: 'static> Feed<T> {
    fn new(rx: UnboundedReceiver<T>) -> Rc<Self> {
        Rc::new(Self { rx: RefCell::new(rx), queue: RefCell::new(Vec::new()) })
    }

    fn drain(&self, out: &mut Vec<(T, Instant)>) {
        let (mut rx, mut queue) = (self.rx.borrow_mut(), self.queue.borrow_mut());
        while let Ok(item) = rx.try_recv() {
            queue.push((item, Instant::now()));
        }
        out.append(&mut queue);
    }

    fn pump(self: &Rc<Self>, cx: &mut Context<CanvasView>) {
        let feed = self.clone();
        cx.spawn(async move |this, cx| {
            while let Some(item) = poll_fn(|c| feed.rx.borrow_mut().poll_next_unpin(c)).await {
                feed.queue.borrow_mut().push((item, Instant::now()));
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}

struct Gpu {
    ctx: WgpuContextHandle,
    target: WgpuRenderTarget,
    renderer: Renderer,
    textures: TextureCache,
    text: TextRenderer,
    latex: LatexRenderer,
    pdf: PdfRenderer,
    audio: AudioRenderer,
    page: PageRenderer,
    edit: Edit,
    layers: HashMap<LayerId, LayerGpu>,
    mover: LevelMover,
}

struct LayerGpu {
    ink: Ink,
    gpu: GpuInk,
}

#[derive(Default)]
struct Stats {
    last_frame: Option<Instant>,
    frame_ms: f32,
    gpu_ms: f32,
    instances: u32,
    lod: usize,
    input_age_ms: Option<f32>,
}

pub struct CanvasView {
    pen: Rc<Feed<PenSample>>,
    touch: Rc<Feed<TouchEvent>>,
    pen_buf: Vec<(PenSample, Instant)>,
    touch_buf: Vec<(TouchEvent, Instant)>,
    gpu: Option<Gpu>,
    pub(crate) doc: Document,
    pub(crate) session: Session,
    live: Vec<[u32; 2]>,
    preview: Vec<[u32; 2]>,
    /// Per visible layer, the ranges of its strokes being moved, drawn from its buffer at an offset.
    moved: Vec<Vec<Range<u32>>>,
    holes: Vec<Range<u32>>,
    /// Records of every visible anchored stroke, moved to its current origin; `anchored_ranges` splits them per layer.
    anchored: Vec<[u32; 2]>,
    anchored_ranges: Vec<Range<u32>>,
    fills: Vec<FillVertex>,
    fill_ranges: Vec<Range<u32>>,
    fill_scratch: Vec<[f32; 2]>,
    quads: Vec<Quad>,
    quad_ranges: Vec<Range<usize>>,
    executor: BackgroundExecutor,
    wake: UnboundedSender<()>,
    focus: FocusHandle,
    ranges: Vec<Vec<Range<u32>>>,
    stats: Stats,
    insets: WindowInsets,
    hud: hud::Rects,
    audio_rects: hud::Rects,
    renders: u64,
    hud_pointers: HashSet<(bool, u64)>,
    hover: Option<[f32; 2]>,
    pub(crate) audio: AudioIo,
}

fn xy(p: Point<Pixels>) -> [f32; 2] {
    [p.x.as_f32(), p.y.as_f32()]
}

/// Device uptime on the clock input timestamps use; `None` on desktop.
fn uptime() -> Option<Duration> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        #[cfg(target_os = "ios")]
        let clock = libc::CLOCK_UPTIME_RAW;
        #[cfg(target_os = "android")]
        let clock = libc::CLOCK_MONOTONIC;
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: `ts` is a valid out-pointer.
        unsafe { libc::clock_gettime(clock, &mut ts) };
        Some(Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32))
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    None
}

fn phase(p: TouchPhase) -> Phase {
    match p {
        TouchPhase::Started => Phase::Started,
        TouchPhase::Moved => Phase::Moved,
        TouchPhase::Ended => Phase::Ended,
        TouchPhase::Cancelled => Phase::Cancelled,
    }
}

fn target_size(window: &Window) -> gpui::Size<DevicePixels> {
    let (vp, scale) = (window.viewport_size(), window.scale_factor());
    size(DevicePixels((vp.width.as_f32() * scale).round() as i32), DevicePixels((vp.height.as_f32() * scale).round() as i32))
}

impl CanvasView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (wake, mut woken) = unbounded();
        cx.spawn(async move |this, cx| {
            while woken.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let pen = Feed::new(pen::subscribe());
        let touch = Feed::new(touch::subscribe());
        pen.pump(cx);
        touch.pump(cx);
        let mut insets = mobl_adapter::insets::subscribe();
        cx.spawn(async move |this, cx| {
            while let Some(insets) = insets.next().await {
                let updated = this.update(cx, |this, cx| {
                    this.insets = insets;
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            pen,
            touch,
            pen_buf: Vec::new(),
            touch_buf: Vec::new(),
            gpu: None,
            doc: Document::new(),
            session: Session::default(),
            live: Vec::new(),
            preview: Vec::new(),
            moved: Vec::new(),
            holes: Vec::new(),
            anchored: Vec::new(),
            anchored_ranges: Vec::new(),
            fills: Vec::new(),
            fill_ranges: Vec::new(),
            fill_scratch: Vec::new(),
            quads: Vec::new(),
            quad_ranges: Vec::new(),
            executor: cx.background_executor().clone(),
            wake,
            focus,
            ranges: Vec::new(),
            stats: Stats::default(),
            insets: WindowInsets::default(),
            hud: hud::Rects::default(),
            audio_rects: hud::Rects::default(),
            renders: 0,
            hud_pointers: HashSet::new(),
            hover: None,
            audio: AudioIo::default(),
        }
    }

    fn ensure_gpu(&mut self, window: &Window) {
        let Some(ctx) = WgpuContextHandle::from_window(window).filter(|c| !c.device_lost()) else {
            self.gpu = None;
            return;
        };
        if self.gpu.as_ref().is_some_and(|g| !ctx.is_same_device(&g.ctx)) {
            self.gpu = None;
        }
        if self.gpu.is_none() {
            let renderer = Renderer::new(ctx.device(), ctx.queue(), ctx.texture_format());
            let target = WgpuRenderTarget::new(&ctx, target_size(window));
            let textures = TextureCache::new(
                ctx.device(),
                renderer.quad_layout().clone(),
                ctx.texture_format().is_srgb(),
                self.executor.clone(),
                self.wake.clone(),
            );
            let init = RendererInit {
                device: ctx.device(),
                queue: ctx.queue(),
                format: ctx.texture_format(),
                quad_layout: renderer.quad_layout(),
                text_system: window.text_system().clone(),
            };
            let (text, latex, pdf, page) = (TextRenderer::new(&init), LatexRenderer::new(&init), PdfRenderer::new(&init), PageRenderer::new(&init));
            let mover = LevelMover::new(ctx.device());
            self.gpu = Some(Gpu { ctx, target, renderer, textures, text, latex, pdf, audio: AudioRenderer::default(), page, edit: Edit::default(), layers: HashMap::new(), mover });
        }
    }

    /// A gesture that starts on the HUD belongs to it until it ends, so it never draws or pans the canvas.
    fn hud_owns(&mut self, touch: bool, id: u64, phase: Phase, pos: [f32; 2]) -> bool {
        let key = (touch, id);
        if phase == Phase::Started && (self.hud.hit(pos) || self.audio_rects.hit(pos)) {
            self.hud_pointers.insert(key);
        }
        if !self.hud_pointers.contains(&key) {
            return false;
        }
        if matches!(phase, Phase::Ended | Phase::Cancelled) {
            self.hud_pointers.remove(&key);
        }
        true
    }

    fn pen_sample(&mut self, s: &PenSample) {
        if s.eraser {
            return;
        }
        if self.hud_owns(false, s.id.0, phase(s.phase), xy(s.position)) {
            return;
        }
        self.session.pointer(&mut self.doc, s.id.0, phase(s.phase), xy(s.position), s.pressure, s.predicted);
        if !s.predicted && matches!(phase(s.phase), Phase::Started) {
            // Samples drain once per frame, so this is within a frame of the real touch-down.
            self.session.double_tap(&self.doc, xy(s.position), Instant::now());
        }
        if let (false, Some(now)) = (s.predicted, uptime()) {
            self.stats.input_age_ms = Some(now.saturating_sub(s.timestamp).as_secs_f32() * 1000.0);
        }
    }

    fn drain_input(&mut self) {
        let mut buf = std::mem::take(&mut self.pen_buf);
        self.pen.drain(&mut buf);
        for (s, _) in buf.drain(..) {
            self.pen_sample(&s);
        }
        self.pen_buf = buf;
        let mut buf = std::mem::take(&mut self.touch_buf);
        self.touch.drain(&mut buf);
        for (e, at) in buf.drain(..) {
            if self.hud_owns(true, e.id.0, phase(e.phase), xy(e.position)) {
                continue;
            }
            self.session.touch(&self.doc, e.id.0, phase(e.phase), xy(e.position), at);
        }
        self.touch_buf = buf;
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.button {
            MouseButton::Left => {
                self.session.pointer(&mut self.doc, MOUSE_ID, Phase::Started, xy(e.position), 0.5, false);
                if e.click_count == 2 {
                    self.session.edit_points_at(&self.doc, xy(e.position));
                }
                if self.session.editing().is_none() {
                    window.focus(&self.focus, cx);
                }
            }
            MouseButton::Middle => self.session.pan_begin(xy(e.position), Instant::now()),
            _ => {}
        }
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let pos = xy(e.position);
        self.hover = Some(pos);
        self.session.pointer(&mut self.doc, MOUSE_ID, Phase::Moved, pos, 0.5, false);
        self.session.pan_to(pos, Instant::now());
        cx.notify();
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        match e.button {
            MouseButton::Left => self.session.pointer(&mut self.doc, MOUSE_ID, Phase::Ended, xy(e.position), 0.5, false),
            MouseButton::Middle => self.session.pan_end(),
            _ => {}
        }
        cx.notify();
    }

    fn key_down(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let typing = self.gpu.as_ref().is_some_and(|g| g.page.chrome.typing());
        match e.keystroke.key.as_str() {
            "escape" => {
                self.session.set_editing(&mut self.doc, None);
                if self.session.point_editing(&self.doc).is_some() {
                    self.session.toggle_point_edit(&self.doc);
                }
            }
            "delete" | "backspace" if self.session.editing().is_none() && !typing => self.session.delete_selected(&mut self.doc),
            _ if self.gpu.as_ref().is_some_and(|g| g.page.chrome.key(e)) => {}
            _ => return,
        }
        cx.notify();
    }

    fn scroll(&mut self, e: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let d = match e.delta {
            ScrollDelta::Pixels(p) => xy(p),
            ScrollDelta::Lines(l) => [l.x * 20.0, l.y * 20.0],
        };
        self.session.scroll(d, xy(e.position), e.modifiers.control);
        cx.notify();
    }

    fn pinch(&mut self, e: &PinchEvent, cx: &mut Context<Self>) {
        self.session.pinch(xy(e.position), e.delta);
        cx.notify();
    }

    fn render_gpu(&mut self, window: &Window, th: &Theme, cx: &App) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        let started = Instant::now();
        let (vp, scale) = (window.viewport_size(), window.scale_factor());
        let (device, queue) = (gpu.ctx.device(), gpu.ctx.queue());
        gpu.target.resize(&gpu.ctx, target_size(window));
        gpu.textures.begin_frame(device, queue);
        let doc = &self.doc;
        gpu.layers.retain(|id, c| doc.layers().iter().any(|l| l.id == *id && l.epoch() == c.ink.epoch()));
        for l in doc.layers() {
            let cache = gpu.layers.entry(l.id).or_insert_with(|| LayerGpu { ink: Ink::default(), gpu: GpuInk::new(device, gpu.renderer.points_layout().clone()) });
            cache.ink.sync(doc, l);
            cache.gpu.sync(device, queue, &gpu.mover, &mut cache.ink);
        }
        let srgb = gpu.target.format().is_srgb();
        macro_rules! rgba {
            ($c:expr) => {
                [$c.red, $c.green, $c.blue, $c.alpha]
            };
        }
        gpu.renderer.set_palette(queue, &self.session.palette, palette::ink(th), srgb);

        let [card, soft] = [th.tokens.palette.card, th.tokens.palette.fg_soft].map(|h| {
            let c = gpui::hsla_to_rgba(h);
            target_color([c.red, c.green, c.blue, 1.0], srgb)
        });

        let pen = &self.session.pen;
        ink::live_records(self.session.live_points(), pen.color, pen.dashed.then_some(pen.size), &mut self.live);

        let camera = &self.session.camera;
        let (mut min, mut max) = camera.visible([vp.width.as_f32(), vp.height.as_f32()]);
        let margin = MARGIN_PX / camera.zoom;
        (min, max) = ([min[0] - margin, min[1] - margin], [max[0] + margin, max[1] + margin]);
        let lod = ink::lod_level(camera.zoom);
        let active = self.session.active_layer(doc);
        let visible: Vec<_> = doc.layers().iter().filter(|l| l.visible).collect();
        self.ranges.resize_with(visible.len(), Vec::new);
        let drags = self.session.stroke_drags(doc);
        // Like myelin's per-element offset: a pure move redraws the strokes' uploaded records shifted, so a drag costs nothing per point.
        let shift = |d: &(LayerId, u32, [f32; 4], [f32; 4])| [d.3[0] - d.2[0], d.3[1] - d.2[1]];
        let moved_by = drags.first().map_or([0.0; 2], shift);
        let translated = |d: &(LayerId, u32, [f32; 4], [f32; 4])| {
            let t = shift(d);
            d.3[2] == d.2[2] && d.3[3] == d.2[3] && (t[0] - moved_by[0]).abs() < 1e-3 && (t[1] - moved_by[1]).abs() < 1e-3
        };
        self.preview.clear();
        self.moved.resize_with(visible.len(), Vec::new);
        for ((l, ranges), moved) in visible.iter().zip(&mut self.ranges).zip(&mut self.moved) {
            let ink = &gpu.layers[&l.id].ink;
            ink::visible_ranges(&ink.chunks, lod, min, max, ranges);
            moved.clear();
            self.holes.clear();
            for d in drags.iter().filter(|d| d.0 == l.id) {
                let Some(hole) = ink.stroke_range(d.1 as usize, lod) else { continue };
                self.holes.push(hole.clone());
                if translated(d) {
                    moved.push(hole);
                } else if let Some(l0) = doc.stroke(l.id, d.1) {
                    ink::mapped_records(&l0, stroke::remap(d.2, d.3), &mut self.preview);
                }
            }
            ink::exclude(ranges, &mut self.holes);
            // A selection is mostly runs of neighbouring strokes; one draw per run, not per stroke.
            moved.sort_unstable_by_key(|r| r.start);
            moved.dedup_by(|next, prev| (prev.end == next.start).then(|| prev.end = next.end).is_some());
        }
        if !self.preview.is_empty() {
            self.preview.extend([[0; 2]; 2]);
        }
        let preview_layer = visible.iter().rev().find(|l| drags.iter().any(|d| d.0 == l.id)).map(|l| l.id);
        let (emin, emax) = {
            let m = (CULL_MARGIN_PX - MARGIN_PX) / camera.zoom;
            ([min[0] - m, min[1] - m], [max[0] + m, max[1] + m])
        };
        self.session.flow.set_shaper(gpu.page.shaper(&doc.blobs));
        let slots = self.session.flow.slots(doc);
        self.quads.clear();
        self.quad_ranges.clear();
        for l in &visible {
            let start = self.quads.len();
            let mut blocks = Vec::new();
            for e in doc.blocks(l.id) {
                let rect = self.session.block_rect(e);
                if rect[0] > emax[0] || rect[1] > emax[1] || rect[0] + rect[2] < emin[0] || rect[1] + rect[3] < emin[1] {
                    continue;
                }
                blocks.push(VisibleBlock { el: e, rect });
            }
            let mut ctx = PrepareCtx {
                layer: l.id,
                blocks: &[],
                offset: camera.offset,
                zoom: camera.zoom,
                scale,
                viewport_px: [vp.width.as_f32() * scale, vp.height.as_f32() * scale],
                device,
                queue,
                textures: &mut gpu.textures,
                blobs: &doc.blobs,
                blocks_rev: doc.blocks_rev(),
                slots: &slots,
                flow: &self.session.flow,
                quads: &mut self.quads,
                colors: gpu.renderer.colors(),
                dark: th.dark,
                card,
                soft,
                editing: self.session.editing(),
            };
            let mut i = 0;
            while i < blocks.len() {
                let kind = std::mem::discriminant(&blocks[i].el.kind);
                let n = blocks[i..].iter().take_while(|b| std::mem::discriminant(&b.el.kind) == kind).count();
                ctx.blocks = &blocks[i..i + n];
                match blocks[i].el.kind {
                    BlockKind::Pdf { .. } => gpu.pdf.prepare(&mut ctx),
                    BlockKind::Latex { .. } => gpu.latex.prepare(&mut ctx),
                    BlockKind::Audio { .. } => gpu.audio.prepare(&mut ctx, &mut gpu.text, &self.audio, doc.client_id(), th, srgb, cx),
                    BlockKind::Text { .. } => gpu.text.prepare(&mut ctx),
                    BlockKind::Page(_) => gpu.page.prepare(&mut ctx, &mut gpu.text.glyphs),
                    BlockKind::Shape { .. } => {} // drawn in stage 2
                }
                i += n;
            }
            self.quad_ranges.push(start..self.quads.len());
        }
        // ponytail: anchored ink is drawn at full detail, re-packed at its origin each frame, culled per stroke; give it LOD and chunks if pages carry thousands.
        self.anchored.clear();
        self.anchored_ranges.clear();
        self.fills.clear();
        self.fill_ranges.clear();
        let colors = *gpu.renderer.colors();
        for l in &visible {
            let start = self.anchored.len() as u32;
            let fill_start = self.fills.len() as u32;
            for b in doc.blocks(l.id) {
                if let (BlockKind::Shape { color, size, dashed, filled, .. }, Some((shape, rect))) = (&b.kind, self.session.block_shape(b)) {
                    let r = size / 2.0;
                    if rect[0] - r > emax[0] || rect[1] - r > emax[1] || rect[0] + rect[2] + r < emin[0] || rect[1] + rect[3] + r < emin[1] {
                        continue;
                    }
                    let idx = (*color).min(8) as u8;
                    if *filled {
                        self.fill_scratch.clear();
                        shape::fill(&shape, rect, &mut self.fill_scratch);
                        let c = colors[idx as usize];
                        self.fills.extend(self.fill_scratch.iter().map(|&pos| FillVertex { pos, color: c }));
                    }
                    shape::outline(&shape, rect, *size, *dashed, idx, &mut self.anchored);
                    continue;
                }
                let BlockKind::Page(p) = &b.kind else { continue };
                let rect = self.session.block_rect(b);
                for ink in &p.ink {
                    let o = self.session.flow.origin(b.id, ink.id).unwrap_or_default();
                    let at = [rect[0] + o[0], rect[1] + o[1]];
                    if ink.bounds[0] + at[0] > emax[0] || ink.bounds[1] + at[1] > emax[1] || ink.bounds[2] + at[0] < emin[0] || ink.bounds[3] + at[1] < emin[1] {
                        continue;
                    }
                    let drag = self.session.drag_of(doc, &ElementHandle::Ink { page: b.id, id: ink.id });
                    let world = drag.map(|(base, to)| stroke::remap(base, to));
                    self.anchored.extend(ink.points.iter().map(|w| {
                        let (p, color, cont) = stroke::unpack(*w);
                        let p = [p[0] + at[0], p[1] + at[1], p[2]];
                        stroke::pack(world.as_ref().map_or(p, |f| f(p)), color, cont)
                    }));
                }
            }
            self.anchored_ranges.push(start..self.anchored.len() as u32);
            self.fill_ranges.push(fill_start..self.fills.len() as u32);
        }
        if !self.anchored.is_empty() {
            self.anchored.extend([[0; 2]; 2]);
        }
        gpu.pdf.end_frame();
        gpu.audio.end_frame();
        gpu.text.end_frame();
        gpu.page.end_frame(&self.session.flow);
        gpu.textures.end_frame();
        let draws: Vec<_> = visible
            .iter()
            .zip(&self.ranges)
            .zip(&self.moved)
            .zip(&self.quad_ranges)
            .zip(&self.anchored_ranges)
            .zip(&self.fill_ranges)
            .map(|(((((l, ranges), moved), quads), anchored), fills)| LayerDraw {
                quads: quads.clone(),
                anchored: anchored.clone(),
                fills: fills.clone(),
                bind_group: gpu.layers[&l.id].gpu.bind_group(lod),
                ranges,
                moved,
                live: active == Some(l.id),
                preview: preview_layer == Some(l.id),
            })
            .collect();

        let [r, g, b, _] = target_color(rgba!(gpui::hsla_to_rgba(th.tokens.palette.page)), srgb);
        let frame = Frame {
            offset: camera.offset,
            zoom: camera.zoom,
            scale,
            viewport_px: [gpu.target.size().width.0 as f32, gpu.target.size().height.0 as f32],
            background: [r, g, b, 1.0],
            grid_color: target_color(rgba!(gpui::hsla_to_rgba(th.tokens.palette.canvas_grid)), srgb),
            layers: &draws,
            live: &self.live,
            preview: &self.preview,
            moved_by,
            anchored: &self.anchored,
            quads: &self.quads,
            fills: &self.fills,
            textures: &gpu.textures,
            glyph_atlas: gpu.text.atlas_bind_group(),
        };
        self.stats.instances = gpu.renderer.draw(device, queue, gpu.target.view(), &frame);
        self.stats.lod = lod;
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        self.stats.gpu_ms += 0.1 * (ms - self.stats.gpu_ms);
    }

    fn stats_text(&self) -> String {
        let s = &self.stats;
        let caches = self.gpu.iter().flat_map(|g| g.layers.values());
        let strokes: u32 = caches.clone().map(|l| l.ink.strokes).sum();
        let l0: u32 = caches.clone().map(|l| l.ink.total(0)).sum();
        let bytes: u64 = caches.clone().map(|l| (0..ink::LEVELS).map(|k| l.ink.total(k) as u64 * 8).sum::<u64>()).sum();
        let gpu_bytes: u64 = caches.map(|l| l.gpu.gpu_bytes()).sum();
        format!(
            "{:.0} fps | gpu fn {:.2} ms | strokes {strokes} | L0 pts {l0} | {:.2} MB gpu | tex {:.1} MB / {} | {:.0} B/stroke | inst {} | LOD {} | zoom {:.2} | age {}",
            if s.frame_ms > 0.0 { 1000.0 / s.frame_ms } else { 0.0 },
            s.gpu_ms,
            gpu_bytes as f32 / (1 << 20) as f32,
            self.gpu.as_ref().map_or(0, |g| g.textures.bytes()) as f32 / (1 << 20) as f32,
            self.gpu.as_ref().map_or(0, |g| g.textures.len()),
            bytes as f32 / strokes.max(1) as f32,
            s.instances,
            s.lod,
            self.session.camera.zoom,
            s.input_age_ms.map_or("–".to_string(), |a| format!("{a:.1} ms")),
        )
    }
}

impl Render for CanvasView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        if let Some(last) = self.stats.last_frame.replace(now) {
            let dt = now.duration_since(last).as_secs_f32() * 1000.0;
            if dt < 250.0 {
                self.stats.frame_ms += 0.1 * (dt - self.stats.frame_ms);
            }
        }
        self.renders += 1;
        let th = Theme::get(cx);
        self.ensure_gpu(window);
        self.session.tap_through_ink = ui::Layout::get(cx).comfortable();
        self.drain_input();
        self.session.tick(&mut self.doc, now);
        self.audio.sync(&mut self.doc);
        if self.session.animating() || self.audio.animating() {
            window.request_animation_frame();
        }
        self.render_gpu(window, &th, cx);

        let area = div().absolute().size_full().child(
            canvas(
                |bounds, _, _| {
                    pen::set_capture_region(Some(bounds));
                    touch::set_capture_region(Some(bounds));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        );

        self.audio_rects.begin_frame();
        let rects = self.audio_rects.clone();
        let audio = audio::overlay(&self.audio, &self.doc, &self.session, window, &|b| rects.track(b), cx);
        let selection = self.selection(&th);
        let ruler = self.ruler_overlay(&th);
        let cam = &self.session.camera;
        let ruler_cursor = self.hover.and_then(|p| self.session.ruler.hit(cam.screen_to_world(p), cam.zoom)).map(|part| hud::ruler_cursor(&self.session.ruler, part));
        let mut chrome = None;
        let overlay = match self.gpu.as_mut() {
            // The page overlay runs every frame: it settles page flow and ends its own stale session.
            Some(g) => {
                for (id, h) in g.text.take_heights() {
                    if self.session.fit_height(&mut self.doc, id, h) {
                        cx.notify();
                    }
                }
                if g.text.take_pending() {
                    window.request_animation_frame();
                }
                let page = g.page.overlay(&mut self.doc, &mut self.session, window, cx);
                chrome = g.page.chrome(&mut self.doc, &mut self.session, window, cx);
                let text = g.edit.frame(&mut self.doc, &mut self.session, window, cx).and_then(|(id, state)| {
                    g.text.editor(id, &state, &self.doc, &self.session).or_else(|| g.latex.editor(id, &state, &self.doc, &self.session, &th, cx))
                });
                text.or(page)
            }
            None => None,
        };

        div()
            .size_full()
            .relative()
            .bg(th.tokens.palette.page)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e, _, cx| this.key_down(e, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e, window, cx| this.mouse_down(e, window, cx)))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, e, window, cx| this.mouse_down(e, window, cx)))
            // A held button keeps feeding the canvas over occluding chrome, so a drag never stalls under a button.
            .on_mouse_move_all({
                let view = cx.entity().downgrade();
                move |e: &MouseMoveEvent, phase, hitbox, window, cx| {
                    let routed = if e.pressed_button.is_some() { phase == DispatchPhase::Capture } else { phase == DispatchPhase::Bubble && hitbox.is_hovered(window) };
                    if routed {
                        view.update(cx, |this, cx| this.mouse_move(e, cx)).ok();
                    }
                }
            })
            .on_mouse_up(MouseButton::Left, cx.listener(|this, e, _, cx| this.mouse_up(e, cx)))
            .on_mouse_up(MouseButton::Middle, cx.listener(|this, e, _, cx| this.mouse_up(e, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, e, _, cx| this.mouse_up(e, cx)))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(|this, e, _, cx| this.mouse_up(e, cx)))
            .on_scroll_wheel(cx.listener(|this, e, _, cx| this.scroll(e, cx)))
            .on_pinch(cx.listener(|this, e, _, cx| this.pinch(e, cx)))
            .children(
                self.gpu
                    .as_ref()
                    .map(|g| g.target.surface().object_fit(ObjectFit::Fill).absolute().size_full()),
            )
            .when_some(ruler_cursor, |d, c| d.cursor(c))
            .child(area)
            .children(ruler)
            .children(selection)
            .children(audio)
            .children(chrome)
            .children(overlay)
    }
}
