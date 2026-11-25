//! The canvas view: gpui input → `Canvas`, the layers panel, and the per-frame GPU pass.

use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc};

use web_time::{Duration, Instant};

use futures::{StreamExt, channel::mpsc::UnboundedReceiver, future::poll_fn};
use ui::button;
use gpui::{
    Context, DevicePixels, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PinchEvent,
    Point, Pixels, Render, ScrollDelta, Stateful, Div, ScrollWheelEvent, TouchEvent, TouchPhase, Window, WindowInsets, canvas, px,
    colors::Colors, div, prelude::*, size,
};
use gpui_wgpu::{WgpuContextHandle, WgpuRenderTarget};
use mobl_adapter::{
    pen::{self, PenSample},
    touch,
};

use myelin_core::{
    canvas::{Canvas, Phase},
    doc::LayerId,
};

use crate::{
    gpu::GpuInk,
    ink::{self, Ink},
    render::{Frame, LayerDraw, Renderer, target_color},
};

const MARGIN_PX: f32 = 2.0;
const MOUSE_ID: u64 = u64::MAX;
const SYNTH_BATCH: u32 = 10_000;
const PANEL_WIDTH: f32 = 200.0;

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
    layers: HashMap<LayerId, LayerGpu>,
    epoch: u64,
}

/// A layer's render cache and its GPU buffers; `seen` counts the doc's stroke entries already added to `ink`.
struct LayerGpu {
    ink: Ink,
    gpu: GpuInk,
    seen: u32,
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
    canvas: Canvas,
    live: Vec<[u32; 2]>,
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
            canvas: Canvas::new(),
            live: Vec::new(),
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
            let renderer = Renderer::new(ctx.device(), ctx.texture_format());
            let target = WgpuRenderTarget::new(&ctx, target_size(window));
            self.gpu = Some(Gpu { ctx, target, renderer, layers: HashMap::new(), epoch: 0 });
        }
    }

    fn pen_sample(&mut self, s: &PenSample) {
        if s.eraser {
            return;
        }
        self.canvas.pen(s.id.0, phase(s.phase), xy(s.position), s.pressure, s.predicted);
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
            self.canvas.touch(e.id.0, phase(e.phase), xy(e.position), at);
        }
        self.touch_buf = buf;
    }

    // --- desktop mouse ---

    fn mouse_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        match e.button {
            MouseButton::Left => self.canvas.stroke_begin(MOUSE_ID, xy(e.position), 0.5),
            MouseButton::Middle => self.canvas.pan_begin(xy(e.position), Instant::now()),
            _ => {}
        }
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let pos = xy(e.position);
        self.canvas.stroke_point(MOUSE_ID, pos, 0.5, false);
        self.canvas.pan_to(pos, Instant::now());
        cx.notify();
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        match e.button {
            MouseButton::Left => self.canvas.stroke_end(MOUSE_ID, true),
            MouseButton::Middle => self.canvas.pan_end(),
            _ => {}
        }
        cx.notify();
    }

    fn scroll(&mut self, e: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let d = match e.delta {
            ScrollDelta::Pixels(p) => xy(p),
            ScrollDelta::Lines(l) => [l.x * 20.0, l.y * 20.0],
        };
        self.canvas.scroll(d, xy(e.position), e.modifiers.control);
        cx.notify();
    }

    fn pinch(&mut self, e: &PinchEvent, cx: &mut Context<Self>) {
        self.canvas.pinch(xy(e.position), e.delta);
        cx.notify();
    }

    // --- frame ---

    fn render_gpu(&mut self, window: &Window, colors: &Colors) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        let started = Instant::now();
        let (vp, scale) = (window.viewport_size(), window.scale_factor());
        let (device, queue) = (gpu.ctx.device(), gpu.ctx.queue());
        gpu.target.resize(&gpu.ctx, target_size(window));
        let doc = &self.canvas.doc;
        if doc.epoch() != gpu.epoch {
            gpu.layers.clear();
            gpu.epoch = doc.epoch();
        }
        gpu.layers.retain(|id, _| doc.layers().iter().any(|l| l.id == *id));
        for l in doc.layers() {
            let cache = gpu.layers.entry(l.id.clone()).or_insert_with(|| LayerGpu {
                ink: Ink::default(),
                gpu: GpuInk::new(device, gpu.renderer.points_layout().clone()),
                seen: 0,
            });
            if l.strokes > cache.seen {
                for s in doc.strokes(&l.id, cache.seen as usize) {
                    cache.ink.add(&s);
                }
                cache.seen = l.strokes;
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

        ink::live_records(self.canvas.live_points(), &mut self.live);

        let camera = &self.canvas.camera;
        let (mut min, mut max) = camera.visible([vp.width.as_f32(), vp.height.as_f32()]);
        let margin = MARGIN_PX / camera.zoom;
        (min, max) = ([min[0] - margin, min[1] - margin], [max[0] + margin, max[1] + margin]);
        let lod = ink::lod_level(camera.zoom);
        let active = self.canvas.active_layer();
        let visible: Vec<_> = self.canvas.doc.layers().iter().filter(|l| l.visible).collect();
        self.ranges.resize_with(visible.len(), Vec::new);
        for (l, ranges) in visible.iter().zip(&mut self.ranges) {
            ink::visible_ranges(&gpu.layers[&l.id].ink.chunks, lod, min, max, ranges);
        }
        let draws: Vec<_> = visible
            .iter()
            .zip(&self.ranges)
            .map(|(l, ranges)| LayerDraw { bind_group: gpu.layers[&l.id].gpu.bind_group(lod), ranges, live: active.as_ref() == Some(&l.id) })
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
            "{:.0} fps | gpu fn {:.2} ms | strokes {strokes} | L0 pts {l0} | {:.2} MB gpu | {:.0} B/stroke | inst {} | LOD {} | zoom {:.2} | age {}",
            if s.frame_ms > 0.0 { 1000.0 / s.frame_ms } else { 0.0 },
            s.gpu_ms,
            gpu_bytes as f32 / (1 << 20) as f32,
            bytes as f32 / strokes.max(1) as f32,
            s.instances,
            s.lod,
            self.canvas.camera.zoom,
            s.input_age_ms.map_or("–".to_string(), |a| format!("{a:.1} ms")),
        )
    }
}

impl CanvasView {
    fn layers_panel(&self, colors: &Colors, cx: &mut Context<Self>) -> Stateful<Div> {
        let active = self.canvas.active_layer();
        let layers = self.canvas.doc.layers();
        let rows = layers.iter().enumerate().rev().map(|(i, l)| {
            let (id, visible) = (l.id.clone(), l.visible);
            let act = |f: fn(&mut Canvas, &str, usize)| {
                let id = id.clone();
                cx.listener(move |this, _, _, cx| {
                    f(&mut this.canvas, &id, i);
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
                .when(active.as_ref() == Some(&l.id), |d| d.bg(colors.selected).text_color(colors.selected_text))
                .on_click(act(|c, id, _| c.set_active_layer(id)))
                .child(format!("Layer {}", i + 1))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(button(("hide", i), if visible { "Hide" } else { "Show" }, colors).on_click(act(|c, id, _| {
                            let v = c.doc.layers().iter().find(|l| &*l.id == id).is_some_and(|l| l.visible);
                            c.doc.set_visible(id, !v)
                        })))
                        .child(button(("up", i), "Up", colors).on_click(act(|c, id, i| c.doc.move_layer(id, i + 1))))
                        .child(button(("down", i), "Down", colors).on_click(act(|c, id, i| c.doc.move_layer(id, i.saturating_sub(1)))))
                        .child(button(("del", i), "Delete", colors).on_click(act(|c, id, _| c.doc.remove_layer(id)))),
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
                let id = this.canvas.doc.add_layer();
                this.canvas.set_active_layer(&id);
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
            self.canvas.synth(n);
        }
        self.drain_input();
        self.canvas.tick(now);
        if self.canvas.animating() {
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
            .child(button("synth", "+10k strokes", &colors).on_click(cx.listener(|this, _, _, cx| {
                this.canvas.synth(SYNTH_BATCH);
                cx.notify();
            })))
            .child(button("clear", "Clear", &colors).on_click(cx.listener(|this, _, _, cx| {
                this.canvas.clear();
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

        let panel = self.layers_panel(&colors, cx);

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
            .child(div().absolute().size_full().flex().flex_col().child(bar).child(div().flex_1().flex().child(area).child(panel)))
    }
}
