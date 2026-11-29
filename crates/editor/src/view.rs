use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc};

use web_time::{Duration, Instant};

use futures::{
    StreamExt,
    channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded},
    future::poll_fn,
};
use ui::button;
use gpui::{
    BackgroundExecutor, Context, DevicePixels, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PinchEvent,
    Point, Pixels, Render, ScrollDelta, Stateful, Div, ScrollWheelEvent, TouchEvent, TouchPhase, Window, WindowInsets, canvas, px,
    colors::Colors, div, prelude::*, size,
};
use gpui_wgpu::{WgpuContextHandle, WgpuRenderTarget};
use mobl_adapter::{
    pen::{self, PenSample},
    touch,
};

use myelin_core::{
    anchor::Slot,
    block::{BlockId, BlockKind},
    doc::{Document, ElementHandle, LayerId},
    stroke,
};

use crate::{
    blocks::{RendererInit, VisibleBlock, PrepareCtx, latex::LatexRenderer, page::PageRenderer, pdf::PdfRenderer, text::TextRenderer},
    gpu::GpuInk,
    ink::{self, Ink},
    render::{Frame, LayerDraw, Quad, Renderer, target_color},
    session::{Phase, Session, Tool},
    textures::TextureCache,
};

const MARGIN_PX: f32 = 2.0;
const MOUSE_ID: u64 = u64::MAX;
const SYNTH_BATCH: u32 = 10_000;
const PANEL_WIDTH: f32 = 200.0;
const CULL_MARGIN_PX: f32 = 64.0;
const HANDLE_PX: f32 = 12.0;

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
    page: PageRenderer,
    layers: HashMap<LayerId, LayerGpu>,
}

/// `seen` counts the doc's stroke entries already added to `ink`; `removed` the layer's removal log entries applied.
struct LayerGpu {
    ink: Ink,
    gpu: GpuInk,
    seen: u32,
    removed: usize,
    epoch: u64,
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
    /// Records of every visible anchored stroke, moved to its current origin; `anchored_ranges` splits them per layer.
    anchored: Vec<[u32; 2]>,
    anchored_ranges: Vec<Range<u32>>,
    /// `Document::all_slots` as of the block revision it was read at.
    slots: (u64, HashMap<BlockId, Vec<Slot>>),
    quads: Vec<Quad>,
    quad_ranges: Vec<Range<usize>>,
    executor: BackgroundExecutor,
    wake: UnboundedSender<()>,
    focus: FocusHandle,
    ranges: Vec<Vec<Range<u32>>>,
    stats: Stats,
    pending_synth: Option<u32>,
    insets: WindowInsets,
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
            anchored: Vec::new(),
            anchored_ranges: Vec::new(),
            slots: (u64::MAX, HashMap::new()),
            quads: Vec::new(),
            quad_ranges: Vec::new(),
            executor: cx.background_executor().clone(),
            wake,
            focus,
            ranges: Vec::new(),
            stats: Stats::default(),
            pending_synth: std::env::var("INK_SYNTH").ok().and_then(|n| n.parse().ok()),
            insets: WindowInsets::default(),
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
            self.gpu = Some(Gpu { ctx, target, renderer, textures, text, latex, pdf, page, layers: HashMap::new() });
        }
    }

    fn pen_sample(&mut self, s: &PenSample) {
        if s.eraser {
            return;
        }
        self.session.pointer(&mut self.doc, s.id.0, phase(s.phase), xy(s.position), s.pressure, s.predicted);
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
            self.session.touch(e.id.0, phase(e.phase), xy(e.position), at);
        }
        self.touch_buf = buf;
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.button {
            MouseButton::Left => {
                self.session.pointer(&mut self.doc, MOUSE_ID, Phase::Started, xy(e.position), 0.5, false);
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
            "escape" => self.session.set_editing(&mut self.doc, None),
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

    fn render_gpu(&mut self, window: &Window, colors: &Colors) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        let started = Instant::now();
        let (vp, scale) = (window.viewport_size(), window.scale_factor());
        let (device, queue) = (gpu.ctx.device(), gpu.ctx.queue());
        gpu.target.resize(&gpu.ctx, target_size(window));
        gpu.textures.begin_frame(device, queue);
        let doc = &self.doc;
        gpu.layers.retain(|id, c| doc.layers().iter().any(|l| l.id == *id && l.epoch() == c.epoch));
        for l in doc.layers() {
            let cache = gpu.layers.entry(l.id).or_insert_with(|| LayerGpu {
                ink: Ink::default(),
                gpu: GpuInk::new(device, gpu.renderer.points_layout().clone()),
                seen: 0,
                removed: 0,
                epoch: l.epoch(),
            });
            for &i in &l.removed()[cache.removed..] {
                cache.ink.remove(i as usize);
                cache.seen -= (i < cache.seen) as u32;
            }
            cache.removed = l.removed().len();
            if l.strokes() > cache.seen {
                let strokes = doc.strokes(l.id, cache.seen as usize);
                let mut valid = strokes.iter().map(Vec::as_slice);
                let entries: Vec<_> = l.stroke_bounds()[cache.seen as usize..].iter().map(|b| if b[0].is_nan() { None } else { valid.next() }).collect();
                cache.ink.extend(&entries);
                cache.seen = l.strokes();
            }
            cache.gpu.sync(device, queue, &mut cache.ink);
        }
        let srgb = gpu.target.format().is_srgb();
        macro_rules! rgba {
            ($c:expr) => {
                [$c.red, $c.green, $c.blue, $c.alpha]
            };
        }
        gpu.renderer.set_ink_color(queue, rgba!(colors.text), srgb);

        ink::live_records(self.session.live_points(), &mut self.live);

        let camera = &self.session.camera;
        let (mut min, mut max) = camera.visible([vp.width.as_f32(), vp.height.as_f32()]);
        let margin = MARGIN_PX / camera.zoom;
        (min, max) = ([min[0] - margin, min[1] - margin], [max[0] + margin, max[1] + margin]);
        let lod = ink::lod_level(camera.zoom);
        let active = self.session.active_layer(doc);
        let visible: Vec<_> = doc.layers().iter().filter(|l| l.visible).collect();
        self.ranges.resize_with(visible.len(), Vec::new);
        let drag = self.session.stroke_drag(doc).filter(|d| d.2 != d.3);
        self.preview.clear();
        for (l, ranges) in visible.iter().zip(&mut self.ranges) {
            let ink = &gpu.layers[&l.id].ink;
            ink::visible_ranges(&ink.chunks, lod, min, max, ranges);
            if let Some((_, i, base, rect)) = drag.as_ref().filter(|d| d.0 == l.id) {
                if let Some(hole) = ink.stroke_range(*i as usize, lod) {
                    ink::exclude(ranges, hole);
                }
                if let Some(l0) = doc.stroke(l.id, *i) {
                    ink::mapped_records(&l0, stroke::remap(*base, *rect), &mut self.preview);
                }
            }
        }
        let (emin, emax) = {
            let m = (CULL_MARGIN_PX - MARGIN_PX) / camera.zoom;
            ([min[0] - m, min[1] - m], [max[0] + m, max[1] + m])
        };
        if self.slots.0 != doc.blocks_rev() {
            self.slots = (doc.blocks_rev(), doc.all_slots());
        }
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
                slots: &self.slots.1,
                quads: &mut self.quads,
                colors: gpu.renderer.colors(),
            };
            let mut i = 0;
            while i < blocks.len() {
                let kind = std::mem::discriminant(&blocks[i].el.kind);
                let n = blocks[i..].iter().take_while(|b| std::mem::discriminant(&b.el.kind) == kind).count();
                ctx.blocks = &blocks[i..i + n];
                match blocks[i].el.kind {
                    BlockKind::Pdf { .. } => gpu.pdf.prepare(&mut ctx),
                    BlockKind::Latex { .. } => gpu.latex.prepare(&mut ctx),
                    BlockKind::Text { .. } => gpu.text.prepare(&mut ctx),
                    BlockKind::Page(_) => gpu.page.prepare(&mut ctx, &mut gpu.text.glyphs),
                }
                i += n;
            }
            self.quad_ranges.push(start..self.quads.len());
        }
        // ponytail: anchored ink is drawn at full detail, re-packed at its origin each frame, culled per stroke; give it LOD and chunks if pages carry thousands.
        self.anchored.clear();
        self.anchored_ranges.clear();
        for l in &visible {
            let start = self.anchored.len() as u32;
            for b in doc.blocks(l.id) {
                let BlockKind::Page(p) = &b.kind else { continue };
                let rect = self.session.block_rect(b);
                for ink in &p.ink {
                    let o = gpu.page.origin(b.id, ink.id).unwrap_or_else(|| doc.origin(ink.id));
                    let at = [rect[0] + o[0], rect[1] + o[1]];
                    if ink.bounds[0] + at[0] > emax[0] || ink.bounds[1] + at[1] > emax[1] || ink.bounds[2] + at[0] < emin[0] || ink.bounds[3] + at[1] < emin[1] {
                        continue;
                    }
                    let drag = self.session.drag_of(&ElementHandle::Ink { page: b.id, id: ink.id });
                    let world = drag.map(|(base, to)| stroke::remap(base, to));
                    self.anchored.extend(ink.points.iter().map(|w| {
                        let (p, color, cont) = stroke::unpack(*w);
                        let p = [p[0] + at[0], p[1] + at[1], p[2]];
                        stroke::pack(world.as_ref().map_or(p, |f| f(p)), color, cont)
                    }));
                }
            }
            self.anchored_ranges.push(start..self.anchored.len() as u32);
        }
        if !self.anchored.is_empty() {
            self.anchored.extend([[0; 2]; 2]);
        }
        gpu.pdf.end_frame();
        gpu.text.end_frame();
        gpu.page.end_frame();
        gpu.textures.end_frame();
        let draws: Vec<_> = visible
            .iter()
            .zip(&self.ranges)
            .zip(&self.quad_ranges)
            .zip(&self.anchored_ranges)
            .map(|(((l, ranges), quads), anchored)| LayerDraw {
                quads: quads.clone(),
                anchored: anchored.clone(),
                bind_group: gpu.layers[&l.id].gpu.bind_group(lod),
                ranges,
                live: active == Some(l.id),
                preview: drag.as_ref().is_some_and(|d| d.0 == l.id),
            })
            .collect();

        let [r, g, b, _] = target_color(rgba!(colors.background), srgb);
        let frame = Frame {
            offset: camera.offset,
            zoom: camera.zoom,
            scale,
            viewport_px: [gpu.target.size().width.0 as f32, gpu.target.size().height.0 as f32],
            background: [r, g, b, 1.0],
            grid_color: target_color([164.0 / 255.0, 168.0 / 255.0, 172.0 / 255.0, 0.35], srgb),
            layers: &draws,
            live: &self.live,
            preview: &self.preview,
            anchored: &self.anchored,
            quads: &self.quads,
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

impl CanvasView {
    fn selection_outline(&self, colors: &Colors) -> Option<Div> {
        let (_, r) = self.session.selected_rect(&self.doc)?;
        let (o, z) = (self.session.camera.offset, self.session.camera.zoom);
        let (x, y, w, h) = ((r[0] + o[0]) * z, (r[1] + o[1]) * z, r[2] * z, r[3] * z);
        let handle = div()
            .absolute()
            .left(px(w - HANDLE_PX / 2.0))
            .top(px(h - HANDLE_PX / 2.0))
            .size(px(HANDLE_PX))
            .rounded_full()
            .bg(colors.selected);
        let outline = div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).border_1().border_color(colors.selected);
        Some(outline.child(handle))
    }

    fn anchor_bar(&self, colors: &Colors, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let ui = self.session.anchor_ui(&self.doc)?;
        let (_, r) = self.session.selected_rect(&self.doc)?;
        let (o, z) = (self.session.camera.offset, self.session.camera.zoom);
        let anchor = button("anchor", if ui.anchored { "Unlink" } else { "Anchor" }, colors)
            .when(!ui.anchored && !ui.can_anchor, |b| b.opacity(0.4))
            .on_click(cx.listener(|this, _, _, cx| {
                this.session.toggle_anchor(&mut this.doc);
                cx.notify();
            }));
        let space = button("anchor-space", if ui.makes_space { "Space: on" } else { "Space: off" }, colors).on_click(cx.listener(|this, _, _, cx| {
            this.session.toggle_space(&mut this.doc);
            cx.notify();
        }));
        let bar = div().id("anchor-bar").occlude().absolute().left(px((r[0] + o[0]) * z)).top(px((r[1] + r[3] + o[1]) * z + 6.0)).flex().gap_1().child(anchor);
        Some(bar.when(ui.anchored, |b| b.child(space)))
    }

    fn layers_panel(&self, colors: &Colors, cx: &mut Context<Self>) -> Stateful<Div> {
        let active = self.session.active_layer(&self.doc);
        let layers = self.doc.layers();
        let rows = layers.iter().enumerate().rev().map(|(i, l)| {
            let (id, visible) = (l.id, l.visible);
            let act = |f: fn(&mut Document, &mut Session, LayerId, usize)| {
                cx.listener(move |this, _, _, cx| {
                    f(&mut this.doc, &mut this.session, id, i);
                    cx.notify();
                })
            };
            div()
                .id(("layer", i))
                .flex()
                .flex_col()
                .gap_1()
                .p_1()
                .rounded_md()
                .border_1()
                .border_color(colors.border)
                .when(active == Some(l.id), |d| d.bg(colors.selected).text_color(colors.selected_text))
                .on_click(act(|d, s, id, _| s.set_active_layer(d, id)))
                .child(format!("Layer {}", i + 1))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(button(("hide", i), if visible { "Hide" } else { "Show" }, colors).on_click(act(|d, _, id, _| {
                            let v = d.layers().iter().find(|l| l.id == id).is_some_and(|l| l.visible);
                            d.set_visible(id, !v)
                        })))
                        .child(button(("up", i), "Up", colors).on_click(act(|d, _, id, i| d.move_layer(id, i + 1))))
                        .child(button(("down", i), "Down", colors).on_click(act(|d, _, id, i| d.move_layer(id, i.saturating_sub(1)))))
                        .child(button(("del", i), "Delete", colors).on_click(act(|d, _, id, _| d.remove_layer(id)))),
                )
        });
        div()
            .id("layers")
            .occlude()
            .w(px(PANEL_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .bg(colors.container)
            .text_color(colors.text)
            .text_xs()
            .child(button("add-layer", "+ Layer", colors).on_click(cx.listener(|this, _, _, cx| {
                let id = this.doc.add_layer();
                this.session.set_active_layer(&this.doc, id);
                cx.notify();
            })))
            .children(rows)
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
        let colors = Colors::for_appearance(window);
        self.ensure_gpu(window);
        if self.gpu.is_some()
            && let Some(n) = self.pending_synth.take()
        {
            self.session.synth(&mut self.doc, n);
        }
        self.drain_input();
        self.session.tick(now);
        if self.session.animating() {
            window.request_animation_frame();
        }
        self.render_gpu(window, &colors);

        let bar = div()
            .id("bar")
            .occlude()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_2()
            .pb_1()
            .pt(self.insets.effective().top)
            .bg(colors.container)
            .text_color(colors.text)
            .text_xs()
            .child(self.stats_text())
            .children([(Tool::Pen, "Pen"), (Tool::Select, "Select"), (Tool::Text, "Text"), (Tool::Latex, "LaTeX"), (Tool::Page, "Page")].map(|(tool, label)| {
                button(("tool", tool as usize), label, &colors)
                    .when(self.session.tool == tool, |d| d.bg(colors.selected).text_color(colors.selected_text))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.session.set_tool(tool);
                        cx.notify();
                    }))
            }))
            .child(button("import-pdf", "Import PDF", &colors).on_click(cx.listener(|this, _, window, cx| {
                if let Some(g) = this.gpu.as_mut() {
                    g.pdf.import(window, cx);
                }
            })))
            .child(button("synth", "+10k strokes", &colors).on_click(cx.listener(|this, _, _, cx| {
                this.session.synth(&mut this.doc, SYNTH_BATCH);
                cx.notify();
            })))
            .child(button("clear", "Clear", &colors).on_click(cx.listener(|this, _, _, cx| {
                this.session.reset();
                this.doc = Document::new();
                cx.notify();
            })));
        let area = div().flex_1().relative().child(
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

        let panel = self.layers_panel(&colors, cx);
        let selection = self.selection_outline(&colors);
        let anchor_bar = self.anchor_bar(&colors, cx);
        let mut chrome = None;
        let overlay = match self.gpu.as_mut() {
            // All run every frame: each applies its pending resizes and ends its own stale session.
            Some(g) => {
                let text = g.text.overlay(&mut self.doc, &mut self.session, window, cx);
                let latex = g.latex.overlay(&mut self.doc, &mut self.session, window, cx);
                let page = g.page.overlay(&mut self.doc, &mut self.session, window, cx);
                chrome = g.page.chrome(&mut self.doc, &mut self.session, window, cx);
                text.or(latex).or(page)
            }
            None => None,
        };

        div()
            .size_full()
            .relative()
            .bg(colors.background)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e, _, cx| this.key_down(e, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e, window, cx| this.mouse_down(e, window, cx)))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, e, window, cx| this.mouse_down(e, window, cx)))
            .on_mouse_move(cx.listener(|this, e, _, cx| this.mouse_move(e, cx)))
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
            .children(selection)
            .children(anchor_bar)
            .children(chrome)
            .children(overlay)
            .child(div().absolute().size_full().flex().flex_col().child(bar).child(div().flex_1().flex().child(area).child(panel)))
    }
}
