//! The canvas view: input → camera/strokes, and the per-frame GPU pass.

use std::{
    cell::RefCell,
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use futures::{StreamExt, channel::mpsc::UnboundedReceiver, future::poll_fn};
use gpui::{
    Context, DevicePixels, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PinchEvent,
    Point, Pixels, Render, ScrollDelta, ScrollWheelEvent, TouchEvent, TouchPhase, Window, WindowInsets, canvas,
    colors::Colors, div, prelude::*, size,
};
use gpui_wgpu::{WgpuContextHandle, WgpuRenderTarget};
use mobl_adapter::{
    pen::{self, PenSample},
    touch,
};

use crate::{
    camera::Camera,
    ink::{self, Ink, P3},
    render::{Frame, Renderer, target_color},
    synth,
};

const MARGIN_PX: f32 = 2.0;
const STROKE_WIDTH: f32 = 3.0;
const MOUSE_ID: u64 = u64::MAX;
const SYNTH_BATCH: u32 = 10_000;

/// A platform event stream readable both by a waking task and synchronously at the top of `render`.
struct Feed<T> {
    rx: RefCell<UnboundedReceiver<T>>,
    queue: RefCell<Vec<(T, Instant)>>,
}

impl<T: 'static> Feed<T> {
    fn new(rx: UnboundedReceiver<T>) -> Rc<Self> {
        Rc::new(Self { rx: RefCell::new(rx), queue: RefCell::new(Vec::new()) })
    }

    /// Moves every pending event, oldest first, into `out`.
    fn drain(&self, out: &mut Vec<(T, Instant)>) {
        let (mut rx, mut queue) = (self.rx.borrow_mut(), self.queue.borrow_mut());
        while let Ok(item) = rx.try_recv() {
            queue.push((item, Instant::now()));
        }
        out.append(&mut queue);
    }

    /// Wakes the view when input arrives while it is idle.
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
    ink: Ink,
}

#[derive(Default)]
struct Live {
    id: Option<u64>,
    raw: Vec<P3>,
    tail: Vec<P3>,
    ema: f32,
    records: Vec<[u32; 2]>,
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

struct Anchor {
    mid: [f32; 2],
    dist: f32,
}

pub struct CanvasView {
    pen: Rc<Feed<PenSample>>,
    touch: Rc<Feed<TouchEvent>>,
    pen_buf: Vec<(PenSample, Instant)>,
    touch_buf: Vec<(TouchEvent, Instant)>,
    gpu: Option<Gpu>,
    camera: Camera,
    live: Live,
    fingers: Vec<(u64, [f32; 2])>,
    anchor: Option<Anchor>,
    mouse_pan: Option<[f32; 2]>,
    ranges: Vec<Range<u32>>,
    stats: Stats,
    synth_next: u32,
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

fn target_size(window: &Window) -> gpui::Size<DevicePixels> {
    let (vp, scale) = (window.viewport_size(), window.scale_factor());
    size(DevicePixels((vp.width.as_f32() * scale).round() as i32), DevicePixels((vp.height.as_f32() * scale).round() as i32))
}

impl CanvasView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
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
            camera: Camera::default(),
            live: Live::default(),
            fingers: Vec::new(),
            anchor: None,
            mouse_pan: None,
            ranges: Vec::new(),
            stats: Stats::default(),
            synth_next: 0,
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
            self.gpu = None; // strokes live only on the GPU, so a lost device loses them
        }
        if self.gpu.is_none() {
            let renderer = Renderer::new(ctx.device(), ctx.texture_format());
            let ink = Ink::new(ctx.device(), renderer.points_layout().clone());
            let target = WgpuRenderTarget::new(&ctx, target_size(window));
            self.gpu = Some(Gpu { ctx, target, renderer, ink });
        }
    }

    // --- strokes ---

    fn stroke_begin(&mut self, id: u64, pos: [f32; 2], pressure: f32) {
        if self.live.id.is_some() {
            return;
        }
        self.camera.cancel_inertia();
        self.live.id = Some(id);
        self.live.raw.clear();
        self.live.tail.clear();
        self.live.ema = pressure;
        self.stroke_point(id, pos, pressure, false);
    }

    fn stroke_point(&mut self, id: u64, pos: [f32; 2], pressure: f32, predicted: bool) {
        if self.live.id != Some(id) {
            return;
        }
        let w = self.camera.screen_to_world(pos);
        let mut ema = self.live.ema;
        let r = ink::radius(STROKE_WIDTH, &mut ema, pressure);
        if predicted {
            self.live.tail.push([w[0], w[1], r]);
        } else {
            self.live.ema = ema;
            self.live.tail.clear();
            self.live.raw.push([w[0], w[1], r]);
        }
    }

    fn stroke_end(&mut self, id: u64, commit: bool) {
        if self.live.id != Some(id) {
            return;
        }
        self.live.id = None;
        self.live.tail.clear();
        if let Some(gpu) = self.gpu.as_mut().filter(|_| commit) {
            gpu.ink.add_stroke(&mut self.live.raw, 0);
        }
        self.live.raw.clear();
    }

    fn pen_sample(&mut self, s: &PenSample) {
        if s.eraser {
            return;
        }
        let (id, pos) = (s.id.0, xy(s.position));
        match s.phase {
            TouchPhase::Started if !s.predicted => self.stroke_begin(id, pos, s.pressure),
            TouchPhase::Started | TouchPhase::Moved => self.stroke_point(id, pos, s.pressure, s.predicted),
            TouchPhase::Ended => {
                if !s.predicted {
                    self.stroke_point(id, pos, s.pressure, false);
                }
                self.stroke_end(id, true);
            }
            TouchPhase::Cancelled => self.stroke_end(id, false),
        }
        if let (false, Some(now)) = (s.predicted, uptime()) {
            self.stats.input_age_ms = Some(now.saturating_sub(s.timestamp).as_secs_f32() * 1000.0);
        }
    }

    // --- fingers ---

    /// Midpoint and spread of the first two fingers.
    fn finger_state(&self) -> Option<Anchor> {
        let a = self.fingers.first()?.1;
        let Some(b) = self.fingers.get(1).map(|f| f.1) else {
            return Some(Anchor { mid: a, dist: 0.0 });
        };
        Some(Anchor { mid: [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0], dist: (a[0] - b[0]).hypot(a[1] - b[1]) })
    }

    fn reanchor(&mut self, now: Instant) {
        self.anchor = self.finger_state();
        self.camera.begin_pan(now);
    }

    fn touch_event(&mut self, e: &TouchEvent, now: Instant) {
        let (id, pos) = (e.id.0, xy(e.position));
        let ended = matches!(e.phase, TouchPhase::Ended | TouchPhase::Cancelled);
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
            self.anchor = None;
            return;
        }
        match e.phase {
            TouchPhase::Started => {
                self.camera.cancel_inertia();
                self.reanchor(now);
            }
            _ if ended && self.fingers.is_empty() => {
                if self.anchor.take().is_some() {
                    self.camera.end_pan(now);
                }
            }
            _ if ended => self.reanchor(now),
            _ => {
                let (Some(cur), Some(prev)) = (self.finger_state(), self.anchor.as_ref()) else {
                    // Anchors were dropped under palm rejection: re-anchor without a jump.
                    self.reanchor(now);
                    return;
                };
                self.camera.pan_by([cur.mid[0] - prev.mid[0], cur.mid[1] - prev.mid[1]], now);
                if cur.dist > 0.0 && prev.dist > 0.0 {
                    self.camera.zoom_around(cur.mid, self.camera.zoom * cur.dist / prev.dist);
                }
                self.anchor = Some(cur);
            }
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
            self.touch_event(&e, at);
        }
        self.touch_buf = buf;
    }

    // --- desktop mouse ---

    fn mouse_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        match e.button {
            MouseButton::Left => self.stroke_begin(MOUSE_ID, xy(e.position), 0.5),
            MouseButton::Middle => {
                self.camera.begin_pan(Instant::now());
                self.mouse_pan = Some(xy(e.position));
            }
            _ => {}
        }
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let pos = xy(e.position);
        self.stroke_point(MOUSE_ID, pos, 0.5, false);
        if let Some(last) = self.mouse_pan {
            self.camera.pan_by([pos[0] - last[0], pos[1] - last[1]], Instant::now());
            self.mouse_pan = Some(pos);
        }
        cx.notify();
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        match e.button {
            MouseButton::Left => self.stroke_end(MOUSE_ID, true),
            MouseButton::Middle => {
                self.mouse_pan = None;
                self.camera.cancel_inertia();
            }
            _ => {}
        }
        cx.notify();
    }

    fn scroll(&mut self, e: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let d = match e.delta {
            ScrollDelta::Pixels(p) => xy(p),
            ScrollDelta::Lines(l) => [l.x * 20.0, l.y * 20.0],
        };
        self.camera.cancel_inertia();
        if e.modifiers.control {
            // gpui's +y is wheel-up (content down); myelin zooms in on wheel-up.
            self.camera.zoom_around(xy(e.position), self.camera.zoom * (0.0025 * d[1]).exp());
        } else {
            self.camera.offset[0] += d[0] / self.camera.zoom;
            self.camera.offset[1] += d[1] / self.camera.zoom;
        }
        cx.notify();
    }

    fn pinch(&mut self, e: &PinchEvent, cx: &mut Context<Self>) {
        self.camera.zoom_around(xy(e.position), self.camera.zoom * (1.0 + e.delta));
        cx.notify();
    }

    // --- stress test ---

    fn synth(&mut self, n: u32) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        if gpu.ink.strokes == 0 {
            (self.camera.zoom, self.camera.offset) = (0.1, [60.0, 60.0]);
        }
        synth::generate(self.synth_next, n, |pts, color| gpu.ink.add_stroke(pts, color));
        self.synth_next += n;
    }

    fn clear(&mut self) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.ink.clear(gpu.ctx.device());
        }
        self.synth_next = 0;
    }

    // --- frame ---

    fn render_gpu(&mut self, window: &Window, colors: &Colors) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        let started = Instant::now();
        let (vp, scale) = (window.viewport_size(), window.scale_factor());
        let (device, queue) = (gpu.ctx.device(), gpu.ctx.queue());
        gpu.target.resize(&gpu.ctx, target_size(window));
        gpu.ink.flush(device, queue);
        let srgb = gpu.target.format().is_srgb();
        macro_rules! rgba {
            ($c:expr) => {
                [$c.red, $c.green, $c.blue, $c.alpha]
            };
        }
        gpu.renderer.set_ink_color(queue, rgba!(colors.text), srgb);

        // Live stroke: confirmed points, the predicted tail, then the two zero records the shader reads past the end.
        let live = &mut self.live;
        live.records.clear();
        let pts = live.raw.iter().chain(&live.tail);
        live.records.extend(pts.enumerate().map(|(i, p)| ink::pack(*p, 0, i > 0)));
        match live.records.len() {
            0 => {}
            1 => live.records.push(ink::pack(live.raw[0], 0, true)),
            _ => {}
        }
        if !live.records.is_empty() {
            live.records.extend([[0; 2]; 2]);
        }

        let (mut min, mut max) = self.camera.visible([vp.width.as_f32(), vp.height.as_f32()]);
        let margin = MARGIN_PX / self.camera.zoom;
        (min, max) = ([min[0] - margin, min[1] - margin], [max[0] + margin, max[1] + margin]);
        let lod = ink::lod_level(self.camera.zoom);
        ink::visible_ranges(&gpu.ink.chunks, lod, min, max, &mut self.ranges);

        let [r, g, b, _] = target_color(rgba!(colors.background), srgb);
        let frame = Frame {
            offset: self.camera.offset,
            zoom: self.camera.zoom,
            scale,
            viewport_px: [gpu.target.size().width.0 as f32, gpu.target.size().height.0 as f32],
            background: [r, g, b, 1.0],
            grid_color: target_color([164.0 / 255.0, 168.0 / 255.0, 172.0 / 255.0, 0.35], srgb),
            lod,
            ranges: &self.ranges,
            live: &live.records,
        };
        self.stats.instances = gpu.renderer.draw(device, queue, gpu.target.view(), &gpu.ink, &frame);
        self.stats.lod = lod;
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        self.stats.gpu_ms += 0.1 * (ms - self.stats.gpu_ms);
    }

    fn stats_text(&self) -> String {
        let s = &self.stats;
        let (strokes, l0, gpu_bytes, bytes) = self.gpu.as_ref().map_or((0, 0, 0, 0), |g| {
            (g.ink.strokes, g.ink.l0_points(), g.ink.gpu_bytes(), g.ink.point_bytes())
        });
        format!(
            "{:.0} fps | gpu fn {:.2} ms | strokes {strokes} | L0 pts {l0} | {:.2} MB gpu | {:.0} B/stroke | inst {} | LOD {} | zoom {:.2} | age {}",
            if s.frame_ms > 0.0 { 1000.0 / s.frame_ms } else { 0.0 },
            s.gpu_ms,
            gpu_bytes as f32 / (1 << 20) as f32,
            bytes as f32 / strokes.max(1) as f32,
            s.instances,
            s.lod,
            self.camera.zoom,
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
        let colors = Colors::for_appearance(window);
        self.ensure_gpu(window);
        if self.gpu.is_some()
            && let Some(n) = self.pending_synth.take()
        {
            self.synth(n);
        }
        self.drain_input();
        self.camera.tick(now);
        if self.live.id.is_some() || !self.fingers.is_empty() || self.mouse_pan.is_some() || self.camera.inertia_running() {
            window.request_animation_frame();
        }
        self.render_gpu(window, &colors);

        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(colors.border)
                .cursor_pointer()
                .child(label)
        };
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
            .child(button("synth", "+10k strokes").on_click(cx.listener(|this, _, _, cx| {
                this.synth(SYNTH_BATCH);
                cx.notify();
            })))
            .child(button("clear", "Clear").on_click(cx.listener(|this, _, _, cx| {
                this.clear();
                cx.notify();
            })));
        // Everything below the bar belongs to the pen and finger streams.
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

        div()
            .size_full()
            .relative()
            .bg(colors.background)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e, _, cx| this.mouse_down(e, cx)))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, e, _, cx| this.mouse_down(e, cx)))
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
            .child(div().absolute().size_full().flex().flex_col().child(bar).child(area))
    }
}
