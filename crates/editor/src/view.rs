use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use web_time::{Duration, Instant};

use futures::{
    StreamExt,
    channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded},
    future::poll_fn,
};
use gpui::{
    App, BackgroundExecutor, Context, CursorStyle, DevicePixels, DispatchPhase, Edges,
    ExternalPaths, FocusHandle, HitboxBehavior, HitboxId, KeyDownEvent, KeyUpEvent,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    NavigationDirection, ObjectFit, PinchEvent, Pixels, Point, Render, ScrollDelta,
    ScrollWheelEvent, Task, TouchEvent, TouchPhase, Window, WindowInsets, canvas, div,
    prelude::*, px, size,
};
use gpui_wgpu::{WgpuContextHandle, WgpuRenderTarget};
use platform_adapter::{
    pen::{self, PenSample},
    pencil::{self, PencilAction, PencilGesture},
    tablet, touch,
};
use ui::{
    Keybinds, Theme,
    keybinds::{Action, Combo},
};

use myelin_core::{
    block::BlockId,
    camera::Rect,
    doc::{Document, LayerId},
};

use crate::{
    blocks::{
        RendererInit,
        audio::{self, AudioIo, AudioRenderer},
        code::{self, runs::Runs},
        edit::Edit,
        latex::LatexRenderer,
        page::PageRenderer,
        pdf::{PdfRenderer, chrome::PdfUi},
        text::{self, TextRenderer},
    },
    gpu::GpuInk,
    ink::{self, Ink},
    palette,
    render::Renderer,
    session::{Phase, Session, Tool},
    textures::TextureCache,
};

mod clipboard;
mod hud;
mod hung;
mod paint;
mod text_bar;
pub use text_bar::TextStore;
pub mod thumbnail;
use hung::Hung;
use paint::Scene;
use thumbnail::Target;

pub use hud::{
    CanvasAppearance, CanvasImage, CanvasStyleEditor, CanvasTileSource, DeviceCanvasStyle,
    Editor, Pressed,
};

const MOUSE_ID: u64 = u64::MAX;
const SYNTH_BATCH: u32 = 10_000;
const TOOL_ACTIONS: [(Tool, Action); 7] = [
    (Tool::Select, Action::Select),
    (Tool::Pen, Action::Pen),
    (Tool::Highlighter, Action::Highlighter),
    (Tool::Eraser, Action::Eraser),
    (Tool::Text, Action::Text),
    (Tool::Flag, Action::Flag),
    (Tool::Page, Action::InsertPage),
];

/// A platform event stream readable both by a waking task and synchronously at the top of `render`.
struct Feed<T> {
    rx: RefCell<UnboundedReceiver<T>>,
    queue: RefCell<Vec<(T, Instant)>>,
}

impl<T: 'static> Feed<T> {
    fn new(rx: UnboundedReceiver<T>) -> Rc<Self> {
        Rc::new(Self {
            rx: RefCell::new(rx),
            queue: RefCell::new(Vec::new()),
        })
    }

    fn drain(&self, out: &mut Vec<(T, Instant)>) {
        let (mut rx, mut queue) = (self.rx.borrow_mut(), self.queue.borrow_mut());
        while let Ok(item) = rx.try_recv() {
            queue.push((item, Instant::now()));
        }
        out.append(&mut queue);
    }

    fn pump(self: &Rc<Self>, cx: &mut Context<CanvasView>) -> Task<()> {
        let feed = self.clone();
        cx.spawn(async move |this, cx| {
            while let Some(item) = poll_fn(|c| feed.rx.borrow_mut().poll_next_unpin(c)).await {
                feed.queue.borrow_mut().push((item, Instant::now()));
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
    }
}

struct Gpu {
    ctx: thumbnail::Context,
    target: Target,
    renderer: Renderer,
    textures: TextureCache,
    text: TextRenderer,
    latex: LatexRenderer,
    pdf: PdfRenderer,
    audio: AudioRenderer,
    page: PageRenderer,
    layers: HashMap<LayerId, LayerGpu>,
    hung: HashMap<BlockId, Hung>,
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

/// Where the app keeps saved swatches; the editor calls it after each change.
pub struct SwatchStore(pub fn(&serde_json::Value, &mut App));

impl gpui::Global for SwatchStore {}

pub struct CanvasView {
    /// `None` while off screen.
    input: Option<Input>,
    insets_task: Option<Task<()>>,
    pen_buf: Vec<(PenSample, Instant)>,
    touch_buf: Vec<(TouchEvent, Instant)>,
    gpu: Option<Gpu>,
    /// `None` is the whole window.
    pub(crate) area: Option<Area>,
    /// What the last frame drew for.
    drawn: Option<Area>,
    /// Mouse buttons pressed on this canvas and not yet released, one bit each.
    held: u8,
    /// Stands in for the GPU's page renderer so headless tests reach page controls.
    pub(crate) headless_page: Option<PageRenderer>,
    edit: Edit,
    pub(crate) doc: Document,
    pub(crate) session: Session,
    paint: paint::Buffers,
    executor: BackgroundExecutor,
    wake: UnboundedSender<()>,
    focus: FocusHandle,
    stats: Stats,
    text_menu: Rc<std::cell::Cell<crate::blocks::text::controls::Menu>>,
    /// Pen and finger contacts that start where this is hovered draw; the rest reach gpui.
    capture: Rc<Cell<Option<HitboxId>>>,
    renders: u64,
    hover: Option<[f32; 2]>,
    /// What is held down for panning, so a left drag pans.
    pan_hold: Option<Combo>,
    pub(crate) audio: AudioIo,
    pub(crate) runs: Runs,
    pdf_ui: PdfUi,
}

/// What the canvas asks of the HUD over it.
enum CanvasEvent {
    Pressed,
    /// A key that leaves the open popover out of date.
    Dismiss,
    /// The key that opens the web address composer.
    Embed,
    /// The insert menu, at this point on screen.
    Insert([f32; 2]),
}

impl gpui::EventEmitter<CanvasEvent> for CanvasView {}

fn xy(p: Point<Pixels>) -> [f32; 2] {
    [p.x.as_f32(), p.y.as_f32()]
}

fn button_bit(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 4,
        MouseButton::Navigate(NavigationDirection::Back) => 8,
        MouseButton::Navigate(NavigationDirection::Forward) => 16,
    }
}

/// Device uptime on the clock input timestamps use; `None` on desktop.
fn uptime() -> Option<Duration> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        #[cfg(target_os = "ios")]
        let clock = libc::CLOCK_UPTIME_RAW;
        #[cfg(target_os = "android")]
        let clock = libc::CLOCK_MONOTONIC;
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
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

/// The part of the window a canvas has, in window pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    /// Where the canvas starts, and what the camera is stored relative to. A panel may cover some of it.
    pub origin: [f32; 2],
    /// The uncovered part.
    pub shown: Rect,
}

impl Area {
    fn window(window: &Window) -> Self {
        let v = window.viewport_size();
        Self {
            origin: [0.0; 2],
            shown: Rect::sized([v.width.as_f32(), v.height.as_f32()]),
        }
    }
}

/// Where the canvas's texture starts, snapped to a device pixel, and its size from there to the area's far corner.
fn surface(area: Area, scale: f32) -> ([f32; 2], gpui::Size<DevicePixels>) {
    let start = area.origin.map(|v| (v * scale).round());
    let [w, h] = [0, 1].map(|i| {
        DevicePixels(((area.shown.max[i] * scale).round() - start[i]).max(1.0) as i32)
    });
    (start.map(|v| v / scale), size(w, h))
}

/// The system's safe area and keyboard, republished because gpui doesn't hand them out.
#[derive(Clone, Default)]
pub struct Insets(pub WindowInsets);

impl gpui::Global for Insets {}

/// The platform's input streams, which every on-screen canvas listens to; dropping this unsubscribes.
struct Input {
    pen: Rc<Feed<PenSample>>,
    touch: Rc<Feed<TouchEvent>>,
    pencil: Rc<Feed<PencilGesture>>,
    _tasks: [Task<()>; 3],
}

fn subscribe_input(cx: &mut Context<CanvasView>) -> Input {
    let pen = Feed::new(pen::subscribe());
    let touch = Feed::new(touch::subscribe());
    let pencil = Feed::new(pencil::subscribe());
    let _tasks = [pen.pump(cx), touch.pump(cx), pencil.pump(cx)];
    Input {
        pen,
        touch,
        pencil,
        _tasks,
    }
}

fn follow_insets(cx: &mut Context<CanvasView>) -> Task<()> {
    let mut insets = platform_adapter::insets::subscribe();
    cx.spawn(async move |this, cx| {
        while let Some(insets) = insets.next().await {
            let updated = this.update(cx, |_, cx| {
                if cx.try_global::<Insets>().is_none_or(|i| i.0 != insets) {
                    cx.set_global(Insets(insets));
                }
            });
            if updated.is_err() {
                break;
            }
        }
    })
}

/// The GPU state of one note: caches are keyed by ids that another note may repeat.
fn gpu_state(
    ctx: thumbnail::Context,
    renderer: Renderer,
    target: Target,
    window: &Window,
    executor: BackgroundExecutor,
    wake: UnboundedSender<()>,
) -> Gpu {
    let textures = TextureCache::new(
        ctx.device(),
        renderer.quad_layout().clone(),
        ctx.texture_format().is_srgb(),
        executor,
        wake,
    );
    let init = RendererInit {
        device: ctx.device(),
        queue: ctx.queue(),
        format: ctx.texture_format(),
        quad_layout: renderer.quad_layout(),
        text_system: window.text_system().clone(),
    };
    let (text, latex, pdf, page) = (
        TextRenderer::new(&init),
        LatexRenderer::new(&init),
        PdfRenderer::new(&init),
        PageRenderer::new(&init),
    );
    Gpu {
        ctx,
        target,
        renderer,
        textures,
        text,
        latex,
        pdf,
        audio: AudioRenderer::default(),
        page,
        layers: HashMap::new(),
        hung: HashMap::new(),
    }
}

/// An empty document that records undo and writes recordings under this device's id.
pub(crate) fn new_document(peer: Option<&str>) -> Document {
    let mut doc = Document::new();
    if let Some(peer) = peer {
        doc.set_peer_id(peer);
    }
    doc.enable_canvas_history();
    doc
}

/// One note's canvas and everything that belongs to it, so nothing carries over to the next note.
#[derive(Clone)]
pub struct NoteView(pub(crate) gpui::Entity<CanvasView>);

impl NoteView {
    pub fn document<'a>(&self, cx: &'a App) -> &'a Document {
        &self.0.read(cx).doc
    }

    pub fn edit_document<R>(&self, cx: &mut App, f: impl FnOnce(&mut Document) -> R) -> R {
        self.0.update(cx, |c, cx| {
            cx.notify();
            f(&mut c.doc)
        })
    }

    /// Takes the document out, so a large one can be dropped off the UI thread.
    pub fn take_document(&self, cx: &mut App) -> Document {
        self.0
            .update(cx, |c, _| std::mem::replace(&mut c.doc, Document::new()))
    }

    /// Zoom and offset.
    pub fn camera(&self, cx: &App) -> (f32, [f32; 2]) {
        let c = self.0.read(cx);
        let (camera, origin) = (&c.session.camera, c.origin());
        let offset = [0, 1].map(|i| camera.offset[i] - origin[i] / camera.zoom);
        (camera.zoom, offset)
    }

    pub fn set_camera(&self, zoom: f32, offset: [f32; 2], cx: &mut App) {
        self.0.update(cx, |c, cx| {
            let origin = c.origin();
            let offset = [0, 1].map(|i| offset[i] + origin[i] / zoom);
            (c.session.camera.zoom, c.session.camera.offset) = (zoom, offset);
            cx.notify();
        });
    }

    /// Whether a text or formula box is open, whose input would overwrite a merged change.
    pub fn typing_in_box(&self, cx: &App) -> bool {
        let c = self.0.read(cx);
        c.session
            .editing()
            .and_then(|id| c.doc.find_block(id))
            .is_some_and(|(_, b)| Session::edit_text(&b.kind).is_some())
    }

    pub fn end_editing(&self, cx: &mut App) {
        self.0.update(cx, |c, cx| {
            if c.session.editing().is_some() {
                c.session.set_editing(&mut c.doc, None);
                cx.notify();
            }
        });
    }

    pub fn recording(&self, cx: &App) -> bool {
        self.0.read(cx).audio.recording()
    }

    pub fn stop_recording(&self, cx: &mut App) {
        self.0.update(cx, |c, cx| {
            c.audio.stop_recording(&mut c.doc);
            cx.notify();
        });
    }

    /// What rendering does for audio, for a view that is off screen while it records.
    pub fn pump_audio(&self, cx: &mut App) {
        self.0.update(cx, |c, _| c.audio.sync(&mut c.doc));
    }

    /// Merges changes that are already stored, with the media they cite, and returns that media's ids.
    pub fn apply_remote(
        &self,
        update: &[u8],
        media: Vec<std::sync::Arc<[u8]>>,
        cx: &mut App,
    ) -> Result<Vec<myelin_core::block::BlobId>, String> {
        self.0.update(cx, |c, cx| {
            let media = media.into_iter().map(|b| c.doc.blobs.insert(b)).collect();
            let layout = |doc: &Document| {
                doc.layers()
                    .iter()
                    .map(|l| (l.id, l.epoch(), l.removed().len(), l.splice_revision()))
                    .collect::<Vec<_>>()
            };
            let before = layout(&c.doc);
            c.doc.apply_remote(update).map_err(|e| e.to_string())?;
            if layout(&c.doc) != before {
                c.session.drop_stroke_selection(&c.doc);
            }
            cx.notify();
            Ok(media)
        })
    }

    pub fn observe<T: 'static>(
        &self,
        cx: &mut Context<T>,
        f: impl FnMut(&mut T, &mut Context<T>) + 'static,
    ) -> gpui::Subscription {
        let mut f = f;
        cx.observe(&self.0, move |this, _, cx| f(this, cx))
    }
}

impl CanvasView {
    pub(crate) fn take_input(&mut self, cx: &mut Context<Self>) {
        self.input = Some(subscribe_input(cx));
        self.insets_task = Some(follow_insets(cx));
    }

    pub(crate) fn resume_input(&mut self, cx: &mut Context<Self>) {
        if self.input.is_none() {
            self.take_input(cx);
        }
    }

    /// Insets are still followed, as they are needed while no canvas shows.
    pub(crate) fn drop_input(&mut self, owner: u64) {
        if self.input.take().is_some() {
            touch::set_capture(owner, None);
        }
    }

    fn origin(&self) -> [f32; 2] {
        self.area.map_or([0.0; 2], |a| a.origin)
    }

    pub(crate) fn area(&self, window: &Window) -> Area {
        self.area.unwrap_or_else(|| Area::window(window))
    }

    /// Moves the content with the area's origin.
    pub(crate) fn set_area(&mut self, area: Option<Area>) {
        let from = self.origin();
        self.area = area;
        let to = self.origin();
        let camera = &mut self.session.camera;
        for i in 0..2 {
            camera.offset[i] += (to[i] - from[i]) / camera.zoom;
        }
        if let Some(a) = area {
            self.session.view = a.shown;
        }
    }

    /// The system's insets, as far as they reach into the area.
    pub(crate) fn insets(&self, window: &Window, cx: &App) -> Edges<Pixels> {
        let all = cx.try_global::<Insets>().cloned().unwrap_or_default();
        let (all, area) = (all.0.effective(), self.area(window).shown);
        let v = window.viewport_size();
        let within = |inset: Pixels, gap: f32| (inset - px(gap)).max(px(0.0));
        Edges {
            top: within(all.top, area.min[1]),
            left: within(all.left, area.min[0]),
            right: within(all.right, v.width.as_f32() - area.max[0]),
            bottom: within(all.bottom, v.height.as_f32() - area.max[1]),
        }
    }

    /// Takes over from the canvas that was on screen.
    pub(crate) fn adopt(
        &mut self,
        from: &mut CanvasView,
        window: &mut Window,
        from_owner: u64,
        cx: &mut Context<Self>,
    ) {
        self.take_input(cx);
        window.focus(&self.focus, cx);
        self.session.take_choices(&from.session);
        self.set_area(from.area);
        from.drop_input(from_owner);
        from.insets_task = None;
        if let Some(old) = from.gpu.take() {
            self.gpu = Some(gpu_state(
                old.ctx,
                old.renderer,
                old.target,
                window,
                self.executor.clone(),
                self.wake.clone(),
            ));
        }
        if from.headless_page.is_some() {
            self.headless_page =
                Some(PageRenderer::with_text(window.text_system().clone(), true));
        }
    }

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
        cx.observe_global::<DeviceCanvasStyle>(|_, cx| cx.notify())
            .detach();
        // The release goes to whatever has the keys by then.
        cx.on_focus_out(&focus, window, |this, _, _, cx| this.release_pan(cx))
            .detach();
        cx.observe_global::<Insets>(|_, cx| cx.notify()).detach();
        let owner = cx.entity_id().as_u64();
        cx.on_release(move |_, _| touch::set_capture(owner, None))
            .detach();
        crate::blocks::flag::observe(cx);
        tablet::install(window);
        Self {
            input: None,
            insets_task: None,
            pen_buf: Vec::new(),
            touch_buf: Vec::new(),
            gpu: None,
            area: None,
            drawn: None,
            held: 0,
            headless_page: None,
            edit: Edit::default(),
            doc: new_document(cx.try_global::<audio::PeerId>().map(|p| p.0.as_str())),
            session: Session::default(),
            paint: Default::default(),
            executor: cx.background_executor().clone(),
            wake,
            focus,
            stats: Stats::default(),
            text_menu: Default::default(),
            capture: Rc::default(),
            renders: 0,
            hover: None,
            pan_hold: None,
            audio: AudioIo::new(Default::default()),
            runs: Runs::default(),
            pdf_ui: PdfUi::default(),
        }
    }

    fn swatches_changed(&self, cx: &mut App) {
        if let Some(store) = cx.try_global::<SwatchStore>() {
            (store.0)(&self.session.swatches.0.clone(), cx);
        }
    }

    fn ensure_gpu(&mut self, window: &Window) {
        // A test's device stands in for the window's.
        if self.gpu.as_ref().is_some_and(|g| g.ctx.window.is_none()) {
            return;
        }
        let Some(ctx) = WgpuContextHandle::from_window(window).filter(|c| !c.device_lost())
        else {
            self.gpu = None;
            return;
        };
        if self
            .gpu
            .as_ref()
            .is_some_and(|g| !g.ctx.window.as_ref().is_some_and(|w| ctx.is_same_device(w)))
        {
            self.gpu = None;
        }
        let area = self.area(window);
        if self.gpu.is_none() {
            let renderer = Renderer::new(ctx.device(), ctx.queue(), ctx.texture_format());
            let (_, to) = surface(area, window.scale_factor());
            let target = Target::Window(WgpuRenderTarget::new(&ctx, to));
            self.gpu = Some(gpu_state(
                thumbnail::Context::new(ctx),
                renderer,
                target,
                window,
                self.executor.clone(),
                self.wake.clone(),
            ));
        }
    }

    fn pen_sample(&mut self, s: &PenSample, at: Instant, cx: &mut Context<Self>) {
        let (id, at_xy) = ((false, s.id.0), xy(s.position));
        if !self.session.admits(id, phase(s.phase), at_xy) {
            return;
        }
        if !s.predicted && phase(s.phase) == Phase::Started {
            cx.emit(CanvasEvent::Pressed);
            self.doc.canvas_undo_boundary();
        }
        self.session.pen_input(
            &mut self.doc,
            s.id.0,
            phase(s.phase),
            s.eraser,
            xy(s.position),
            s.pressure,
            s.predicted,
            at,
        );
        if !s.predicted && matches!(phase(s.phase), Phase::Started) {
            // Samples drain once per frame, so this is within a frame of the real touch-down.
            self.session
                .double_tap(&mut self.doc, xy(s.position), Instant::now());
        }
        if !s.predicted && matches!(phase(s.phase), Phase::Ended | Phase::Cancelled) {
            self.doc.canvas_undo_boundary();
        }
        if let (false, Some(now)) = (s.predicted, uptime()) {
            self.stats.input_age_ms =
                Some(now.saturating_sub(s.timestamp).as_secs_f32() * 1000.0);
        }
    }

    fn drain_input(&mut self, cx: &mut Context<Self>) {
        let Some(input) = &self.input else {
            return self.ask_insert(cx);
        };
        let (pen, touch, pencil) =
            (input.pen.clone(), input.touch.clone(), input.pencil.clone());
        let mut buf = std::mem::take(&mut self.pen_buf);
        pen.drain(&mut buf);
        let (now, up) = (Instant::now(), uptime());
        for (s, drained) in buf.drain(..) {
            // The sample's hardware time on the drain clock; samples drained together keep their real spacing.
            let at = up
                .and_then(|up| now.checked_sub(up.checked_sub(s.timestamp)?))
                .unwrap_or(drained);
            self.pen_sample(&s, at, cx);
        }
        self.pen_buf = buf;
        let mut buf = std::mem::take(&mut self.touch_buf);
        touch.drain(&mut buf);
        for (e, at) in buf.drain(..) {
            let phase = phase(e.phase);
            if !self.session.admits((true, e.id.0), phase, xy(e.position)) {
                continue;
            }
            if phase == Phase::Started {
                cx.emit(CanvasEvent::Pressed);
                self.doc.canvas_undo_boundary();
            }
            self.session
                .touch(&mut self.doc, e.id.0, phase, xy(e.position), at);
            if matches!(phase, Phase::Ended | Phase::Cancelled) {
                self.doc.canvas_undo_boundary();
            }
        }
        self.touch_buf = buf;
        let mut gestures = Vec::new();
        pencil.drain(&mut gestures);
        for (g, _) in gestures {
            if matches!(
                g.action,
                PencilAction::SwitchEraser | PencilAction::SwitchPrevious
            ) {
                self.session.finish_ink(&mut self.doc);
            }
            match g.action {
                PencilAction::SwitchEraser => self.session.switch_eraser(),
                PencilAction::SwitchPrevious => self.session.switch_previous(),
                _ => {}
            }
        }
        self.ask_insert(cx);
    }

    fn ask_insert(&mut self, cx: &mut Context<Self>) {
        if let Some(at) = self.session.take_insert_at() {
            cx.emit(CanvasEvent::Insert(at));
        }
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.held |= button_bit(e.button);
        cx.emit(CanvasEvent::Pressed);
        self.doc.canvas_undo_boundary();
        self.session.shift = e.modifiers.shift;
        match e.button {
            MouseButton::Left if self.pan_hold.is_some() => {
                self.session.pan_begin(xy(e.position), Instant::now())
            }
            MouseButton::Left => {
                self.session.mouse_input(
                    &mut self.doc,
                    MOUSE_ID,
                    Phase::Started,
                    tablet::eraser(),
                    xy(e.position),
                    Instant::now(),
                );
                if e.click_count == 2 {
                    self.session.edit_at(&mut self.doc, xy(e.position));
                }
                if self.session.editing().is_none() {
                    window.focus(&self.focus, cx);
                }
            }
            MouseButton::Middle => self.session.pan_begin(xy(e.position), Instant::now()),
            _ => {}
        }
        // A pen's barrel button arrives as a mouse button too, and is the eraser.
        if let Some(press) = Combo::mouse(e.button, &e.modifiers).filter(|_| !tablet::eraser())
        {
            self.run_bound(&press, cx);
        }
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let pos = xy(e.position);
        self.hover = Some(pos);
        self.session.shift = e.modifiers.shift;
        self.session.mouse_input(
            &mut self.doc,
            MOUSE_ID,
            Phase::Moved,
            tablet::eraser(),
            pos,
            Instant::now(),
        );
        self.session.pan_to(pos, Instant::now());
        cx.notify();
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        // Every canvas hears every release outside it.
        if self.held & button_bit(e.button) == 0 {
            return;
        }
        self.held &= !button_bit(e.button);
        match e.button {
            MouseButton::Left => {
                self.session.mouse_input(
                    &mut self.doc,
                    MOUSE_ID,
                    Phase::Ended,
                    tablet::eraser(),
                    xy(e.position),
                    Instant::now(),
                );
                self.session.pan_end();
            }
            MouseButton::Middle => self.session.pan_end(),
            _ => {}
        }
        if let Some(up) = Combo::mouse(e.button, &e.modifiers) {
            self.key_released(&up, cx);
        }
        self.doc.canvas_undo_boundary();
        self.ask_insert(cx);
        cx.notify();
    }

    fn key_released(&mut self, up: &Combo, cx: &mut Context<Self>) {
        if self.pan_hold.as_ref().is_some_and(|c| c.same_key(up)) {
            self.release_pan(cx);
        }
    }

    fn release_pan(&mut self, cx: &mut Context<Self>) {
        if self.pan_hold.take().is_some() {
            cx.notify();
        }
    }

    fn page(&self) -> Option<&PageRenderer> {
        self.gpu
            .as_ref()
            .map(|g| &g.page)
            .or(self.headless_page.as_ref())
    }

    /// No text is being edited, so plain keys are the canvas's.
    fn keys_free(&self) -> bool {
        !self.page().is_some_and(|p| p.chrome.typing()) && self.session.editing().is_none()
    }

    /// Runs every action bound to `press`; false when none was.
    fn run_bound(&mut self, press: &Combo, cx: &mut Context<Self>) -> bool {
        let bound: Vec<_> = Keybinds::get(cx).pressed(press).collect();
        let free = self.keys_free();
        let mut ran = false;
        for action in bound {
            ran |= self.run_action(action, press, free, cx);
        }
        ran
    }

    fn run_action(
        &mut self,
        action: Action,
        press: &Combo,
        free: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        match action {
            Action::Find => {
                let Some(page) = self.page() else {
                    return false;
                };
                page.chrome.open_find();
            }
            Action::Bold | Action::Italic => return self.toggle_box(action, cx),
            _ if !free => return false,
            Action::Pan => self.pan_hold = Some(press.clone()),
            Action::Undo | Action::Redo => {
                self.session.end_crop(&mut self.doc, true);
                if self.doc.canvas_undo(action == Action::Redo) {
                    self.session.select(&self.doc, None);
                }
            }
            Action::SelectAll => self.session.select_all(&mut self.doc),
            Action::Delete => {
                self.session.delete_selected(&mut self.doc);
            }
            Action::PreviousFlag | Action::NextFlag => {
                self.session
                    .step_flag(&self.doc, action == Action::NextFlag);
            }
            Action::InsertEmbed => cx.emit(CanvasEvent::Embed),
            _ => {
                let Some((tool, _)) = TOOL_ACTIONS.iter().find(|t| t.1 == action) else {
                    return false;
                };
                self.session.pick_tool(&mut self.doc, *tool);
                // An open popover holds the last tool's options.
                cx.emit(CanvasEvent::Dismiss);
            }
        }
        true
    }

    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let free = self.keys_free();
        let modifiers = e.keystroke.modifiers;
        match e.keystroke.key.as_str() {
            "escape" => {
                // A popover opened by pointer leaves focus here.
                cx.emit(CanvasEvent::Dismiss);
                self.session.cancel_placement();
                self.session.end_crop(&mut self.doc, false);
                self.session.set_editing(&mut self.doc, None);
                if self.session.point_editing(&self.doc).is_some() {
                    self.session.toggle_point_edit(&self.doc);
                }
            }
            _ if self.page().is_some_and(|p| p.chrome.key(e)) => {}
            // Stopped so the platform neither types the key nor moves focus with it.
            _ if self.run_bound(&(&e.keystroke).into(), cx) => cx.stop_propagation(),
            "enter"
                if free
                    && !modifiers.modified()
                    && self.session.point_editing(&self.doc).is_none() =>
            {
                self.session.toggle_point_edit(&self.doc)
            }
            key @ ("c" | "x" | "v") if free && modifiers.secondary() => match key {
                "v" => self.paste(self.session.view.center(), window, cx),
                _ => self.copy(key == "x", cx),
            },
            _ => return,
        }
        cx.notify();
    }

    pub(crate) fn scroll(&mut self, e: &ScrollWheelEvent, cx: &mut Context<Self>) {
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

    fn render_window(&mut self, window: &Window, th: &Theme, cx: &App) {
        let area = self.area(window);
        let Some(gpu) = self.gpu.as_mut() else { return };
        let scale = window.scale_factor();
        let (origin, to) = surface(area, scale);
        gpu.target.resize(&gpu.ctx, to);
        self.drawn = Some(area);
        let started = Instant::now();
        gpu.textures.begin_frame(gpu.ctx.device(), gpu.ctx.queue());
        let viewport = [to.width.0, to.height.0].map(|v| v as f32 / scale);
        let scene = Scene::window(&self.doc, &self.session, origin, viewport, scale, cx);
        let target = (&gpu.target.view().clone(), gpu.target.size());
        let shown = (&self.doc, &self.session, &self.audio);
        self.stats.instances = gpu.paint(&mut self.paint, shown, &scene, target, th, cx);
        gpu.pdf.end_frame();
        gpu.text.end_frame();
        gpu.page.end_frame(&self.session.flow);
        gpu.textures.end_frame();
        self.stats.lod = ink::lod_level(self.session.camera.zoom);
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        self.stats.gpu_ms += 0.1 * (ms - self.stats.gpu_ms);
    }

    fn stats_text(&self) -> String {
        let s = &self.stats;
        let caches = self.gpu.iter().flat_map(|g| {
            let hung = g.hung.values().map(|h| (&h.ink, &h.gpu));
            g.layers.values().map(|l| (&l.ink, &l.gpu)).chain(hung)
        });
        let strokes: u32 = caches.clone().map(|l| l.0.strokes).sum();
        let l0: u32 = caches.clone().map(|l| l.0.total(0)).sum();
        let bytes: u64 = caches
            .clone()
            .map(|l| {
                (0..ink::LEVELS)
                    .map(|k| l.0.total(k) as u64 * 8)
                    .sum::<u64>()
            })
            .sum();
        let gpu_bytes: u64 = caches.map(|l| l.1.gpu_bytes()).sum();
        format!(
            "{:.0} fps | gpu fn {:.2} ms | strokes {strokes} | L0 pts {l0} | {:.2} MB gpu | tex {:.1} MB / {} | {:.0} B/stroke | inst {} | LOD {} | zoom {:.2} | age {}",
            if s.frame_ms > 0.0 {
                1000.0 / s.frame_ms
            } else {
                0.0
            },
            s.gpu_ms,
            gpu_bytes as f32 / (1 << 20) as f32,
            self.gpu.as_ref().map_or(0, |g| g.textures.bytes()) as f32 / (1 << 20) as f32,
            self.gpu.as_ref().map_or(0, |g| g.textures.len()),
            bytes as f32 / strokes.max(1) as f32,
            s.instances,
            s.lod,
            self.session.camera.zoom,
            s.input_age_ms
                .map_or("–".to_string(), |a| format!("{a:.1} ms")),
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
        let area = self.area(window);
        self.session.view = area.shown;
        self.session.flag_types = crate::blocks::flag::types(cx);
        self.session.flag_pdf_label = ui::t!(
            cx,
            canvas.flags.pdfPage,
            fileName = "{file}",
            page = "{page}"
        )
        .to_string();
        self.drain_input(cx);
        self.session.tick(&mut self.doc, now);
        self.audio.sync(&mut self.doc);
        self.runs.prune(&self.doc);
        let moved = self.runs.layout_cards(&self.doc, &mut self.session);
        if self.session.animating() || self.audio.animating() || self.runs.live() || moved {
            window.request_animation_frame();
        }
        self.render_window(window, &th, cx);
        self.pdf_ui.extract(&self.doc, cx);

        let (origin, to) = surface(area, window.scale_factor());
        let shown = [to.width.0, to.height.0].map(|v| px(v as f32 / window.scale_factor()));
        let owner = cx.entity_id().as_u64();
        let hit_area = div().absolute().size_full().child(
            canvas(
                {
                    let capture = self.capture.clone();
                    move |bounds, window, _| {
                        // Inserted before every overlay and HUD surface, so whatever occludes it is on top.
                        let id = window.insert_hitbox(bounds, HitboxBehavior::Normal).id;
                        capture.set(Some(id));
                        touch::set_capture(owner, Some(id));
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        );

        let audio = audio::overlay(&self.audio, &self.doc, &self.session, window, cx);
        let selection = self.selection(&th, cx);
        let eraser = self.eraser_overlay(&th);
        let placement = self.placement_overlay(&th);
        let cursor = if self.session.panning() {
            Some(CursorStyle::ClosedHand)
        } else if self.pan_hold.is_some() {
            Some(CursorStyle::OpenHand)
        } else {
            let placing = self.session.tool.placed_size();
            placing.map(|_| CursorStyle::DragCopy)
        };
        let ruler = self.ruler_overlay(&th);
        let cam = &self.session.camera;
        let ruler_cursor = self
            .hover
            .and_then(|p| self.session.ruler.hit(cam.screen_to_world(p), cam.zoom))
            .map(|part| hud::ruler_cursor(&self.session.ruler, part));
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
                let edited = self
                    .edit
                    .frame(&mut self.doc, &mut self.session, window, cx);
                let text = edited.and_then(|(id, state)| {
                    let ink = palette::ink(&th);
                    text::editor(id, &state, &self.doc, &self.session, ink).or_else(|| {
                        g.latex
                            .editor(id, &state, &self.doc, &self.session, &th, cx)
                    })
                });
                text.or(page)
            }
            None => self.headless_page.as_mut().and_then(|page| {
                self.session.flow.set_shaper(page.shaper(&self.doc.blobs));
                let overlay = page.overlay(&mut self.doc, &mut self.session, window, cx);
                chrome = page.chrome(&mut self.doc, &mut self.session, window, cx);
                let edited = self
                    .edit
                    .frame(&mut self.doc, &mut self.session, window, cx);
                let ink = palette::ink(&th);
                edited
                    .and_then(|(id, state)| {
                        text::editor(id, &state, &self.doc, &self.session, ink)
                    })
                    .or(overlay)
            }),
        };

        let text_bar = self.text_bar(&th, window, cx);
        let code_ui = code::ui::overlay(self, window, &th, cx);
        let pdf_ui = self.pdf_ui.view(&self.doc, &self.session, window, cx);

        div()
            .size_full()
            .relative()
            .bg(th.tokens.palette.page)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e, window, cx| this.key_down(e, window, cx)))
            .on_key_up(cx.listener(|this, e: &KeyUpEvent, _, cx| {
                this.key_released(&(&e.keystroke).into(), cx)
            }))
            // macOS reports no key-up while Command is down.
            .on_modifiers_changed(cx.listener(|this, e: &ModifiersChangedEvent, _, cx| {
                if this
                    .pan_hold
                    .as_ref()
                    .is_some_and(|c| !c.held_by(&e.modifiers))
                {
                    this.release_pan(cx);
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let at = xy(window.mouse_position());
                this.add_image_files(paths.paths().to_vec(), at, window, cx)
            }))
            .on_any_mouse_down(
                cx.listener(|this, e, window, cx| this.mouse_down(e, window, cx)),
            )
            // A held button keeps feeding the canvas over occluding chrome, so a drag never stalls under a button.
            .on_mouse_move_all({
                let view = cx.entity().downgrade();
                move |e: &MouseMoveEvent, phase, hitbox, window, cx| {
                    let held = view.upgrade().is_some_and(|v| v.read(cx).held != 0);
                    let routed = if held && e.pressed_button.is_some() {
                        phase == DispatchPhase::Capture
                    } else {
                        phase == DispatchPhase::Bubble && hitbox.is_hovered(window)
                    };
                    if routed {
                        view.update(cx, |this, cx| this.mouse_move(e, cx)).ok();
                    }
                }
            })
            .map(|d| {
                MouseButton::all().into_iter().fold(d, |d, button| {
                    d.on_mouse_up(button, cx.listener(|this, e, _, cx| this.mouse_up(e, cx)))
                        .on_mouse_up_out(
                            button,
                            cx.listener(|this, e, _, cx| this.mouse_up(e, cx)),
                        )
                })
            })
            .on_scroll_wheel(cx.listener(|this, e, _, cx| this.scroll(e, cx)))
            .on_pinch(cx.listener(|this, e, _, cx| this.pinch(e, cx)))
            .children(self.gpu.as_ref().and_then(|g| {
                match &g.target {
                    Target::Window(t) => Some(
                        t.surface()
                            .object_fit(ObjectFit::Fill)
                            .absolute()
                            .left(px(origin[0]))
                            .top(px(origin[1]))
                            .w(shown[0])
                            .h(shown[1]),
                    ),
                    Target::Offscreen(_) => None,
                }
            }))
            .when_some(ruler_cursor.or(cursor), |d, c| d.cursor(c))
            .child(hit_area)
            .children(ruler)
            .children(selection)
            .children(placement)
            .children(eraser)
            .children(audio)
            .children(pdf_ui)
            .children(text_bar)
            .children(chrome)
            .children(overlay)
            .children(code_ui)
    }
}
