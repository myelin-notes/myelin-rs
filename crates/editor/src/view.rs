use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ops::Range,
    rc::Rc,
};

use web_time::{Duration, Instant};

use futures::{
    StreamExt,
    channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded},
    future::poll_fn,
};
use gpui::{
    App, BackgroundExecutor, Context, CursorStyle, DevicePixels, DispatchPhase, ExternalPaths,
    FocusHandle, HitboxBehavior, HitboxId, KeyDownEvent, KeyUpEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PinchEvent, Pixels, Point, Render,
    ScrollDelta, ScrollWheelEvent, TouchEvent, TouchPhase, Window, WindowInsets, canvas, div,
    prelude::*, size,
};
use gpui_wgpu::{WgpuContextHandle, WgpuRenderTarget};
use platform_adapter::{
    pen::{self, PenSample},
    pencil::{self, PencilAction, PencilGesture},
    tablet, touch,
};
use ui::Theme;

use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Document, LayerId, PaintRun},
    stroke,
    transform::Affine,
};

use crate::{
    blocks::{
        PrepareCtx, RendererInit, VisibleBlock,
        audio::{self, AudioIo, AudioRenderer},
        code::{self, runs::Runs},
        edit::Edit,
        latex::LatexRenderer,
        page::PageRenderer,
        pdf::{PdfRenderer, chrome::PdfUi},
        shape,
        text::{self, TextRenderer},
    },
    gpu::GpuInk,
    ink::{self, Ink},
    palette::{self, Palette},
    render::{FillVertex, Frame, LayerDraw, Placed, Quad, Renderer, target_color},
    session::{Phase, Session, Tool, world_ink_geometry},
    textures::TextureCache,
};

mod clipboard;
mod hud;
mod hung;
mod text_bar;
pub use text_bar::TextStore;
pub mod thumbnail;
use hung::Hung;
use thumbnail::{Still, Target};

pub use hud::{
    CanvasAppearance, CanvasImage, CanvasStyleEditor, CanvasTileSource, DeviceCanvasStyle,
    Editor,
};

const MARGIN_PX: f32 = 2.0;
const MOUSE_ID: u64 = u64::MAX;
const SYNTH_BATCH: u32 = 10_000;
const CULL_MARGIN_PX: f32 = 64.0;
const TOOL_KEYS: [(Tool, &str); 7] = [
    (Tool::Select, "V"),
    (Tool::Pen, "P"),
    (Tool::Highlighter, "H"),
    (Tool::Eraser, "E"),
    (Tool::Text, "T"),
    (Tool::Flag, "B"),
    (Tool::Page, "F"),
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
    pen: Rc<Feed<PenSample>>,
    touch: Rc<Feed<TouchEvent>>,
    pencil: Rc<Feed<PencilGesture>>,
    pen_buf: Vec<(PenSample, Instant)>,
    touch_buf: Vec<(TouchEvent, Instant)>,
    gpu: Option<Gpu>,
    /// The window size the last frame drew for, in logical pixels.
    viewport: Option<[f32; 2]>,
    /// Stands in for the GPU's page renderer so headless tests reach page controls.
    pub(crate) headless_page: Option<PageRenderer>,
    edit: Edit,
    pub(crate) doc: Document,
    pub(crate) session: Session,
    live: Vec<[u32; 2]>,
    /// Per visible layer, the ranges of its strokes being moved, drawn from its buffer at an offset.
    moved: Vec<Vec<Range<u32>>>,
    drag: ink::DragPlan,
    /// Page ink and shape outlines in the transient buffer.
    anchored: Vec<[u32; 2]>,
    fills: Vec<FillVertex>,
    placed: Vec<Placed>,
    fill_scratch: Vec<[f32; 2]>,
    quads: Vec<Quad>,
    executor: BackgroundExecutor,
    wake: UnboundedSender<()>,
    focus: FocusHandle,
    ranges: Vec<Vec<Range<u32>>>,
    stats: Stats,
    text_menu: Rc<std::cell::Cell<crate::blocks::text::controls::Menu>>,
    insets: WindowInsets,
    /// Pen and finger contacts that start where this is hovered draw; the rest reach gpui.
    capture: Rc<Cell<Option<HitboxId>>>,
    renders: u64,
    hover: Option<[f32; 2]>,
    /// Space is down, so a left drag pans.
    space: bool,
    pub(crate) audio: AudioIo,
    pub(crate) runs: Runs,
    pdf_ui: PdfUi,
}

/// What the canvas asks of the HUD over it.
enum CanvasEvent {
    /// A press, or a key that leaves the open popover out of date.
    Pressed,
    /// The key that opens the web address composer.
    Embed,
    /// The insert menu, at this point on screen.
    Insert([f32; 2]),
}

impl gpui::EventEmitter<CanvasEvent> for CanvasView {}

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

fn target_size(window: &Window) -> gpui::Size<DevicePixels> {
    let (vp, scale) = (window.viewport_size(), window.scale_factor());
    size(
        DevicePixels((vp.width.as_f32() * scale).round() as i32),
        DevicePixels((vp.height.as_f32() * scale).round() as i32),
    )
}

type Feeds = (
    Rc<Feed<PenSample>>,
    Rc<Feed<TouchEvent>>,
    Rc<Feed<PencilGesture>>,
);

/// Width of the window's left edge that another panel covers. The canvas still draws under it, so only what must
/// stay reachable moves clear.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Covered(pub f32);

impl gpui::Global for Covered {}

/// The system's safe area and keyboard, republished because the platform's stream has one subscriber, the canvas.
#[derive(Clone, Default)]
pub struct Insets(pub WindowInsets);

impl gpui::Global for Insets {}

pub(crate) fn covered(cx: &App) -> f32 {
    cx.try_global::<Covered>().map_or(0.0, |c| c.0)
}

/// The middle of the uncovered part of the window.
pub(crate) fn visible_center(window: &Window, cx: &App) -> [f32; 2] {
    let v = window.viewport_size();
    [
        (v.width.as_f32() + covered(cx)) / 2.0,
        v.height.as_f32() / 2.0,
    ]
}

/// A size whose middle is `visible_center`, for camera and placement calls that centre in the viewport.
pub(crate) fn centring_size(window: &Window, cx: &App) -> [f32; 2] {
    let v = window.viewport_size();
    [v.width.as_f32() + covered(cx), v.height.as_f32()]
}

/// Subscribes to the platform's input and insets, which have one subscriber: the canvas on screen.
fn subscribe_input(cx: &mut Context<CanvasView>) -> Feeds {
    let pen = Feed::new(pen::subscribe());
    let touch = Feed::new(touch::subscribe());
    let pencil = Feed::new(pencil::subscribe());
    pen.pump(cx);
    touch.pump(cx);
    pencil.pump(cx);
    let mut insets = platform_adapter::insets::subscribe();
    cx.spawn(async move |this, cx| {
        while let Some(insets) = insets.next().await {
            let updated = this.update(cx, |this, cx| {
                cx.set_global(Insets(insets.clone()));
                this.insets = insets;
                cx.notify();
            });
            if updated.is_err() {
                break;
            }
        }
    })
    .detach();
    (pen, touch, pencil)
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
        let camera = &self.0.read(cx).session.camera;
        (camera.zoom, camera.offset)
    }

    pub fn set_camera(&self, zoom: f32, offset: [f32; 2], cx: &mut App) {
        self.0.update(cx, |c, cx| {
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
    /// Takes over from the canvas that was on screen.
    pub(crate) fn adopt(
        &mut self,
        from: &mut CanvasView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        (self.pen, self.touch, self.pencil) = subscribe_input(cx);
        window.focus(&self.focus, cx);
        self.session.take_choices(&from.session);
        self.insets = from.insets.clone();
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
        window.focus(&focus, cx);
        // The release goes to whatever has the keys by then.
        cx.on_focus_out(&focus, window, |this, _, _, cx| this.release_space(cx))
            .detach();
        cx.observe_global::<Covered>(|_, cx| cx.notify()).detach();
        crate::blocks::flag::observe(cx);
        tablet::install(window);
        let (pen, touch, pencil) = subscribe_input(cx);
        Self {
            pen,
            touch,
            pencil,
            pen_buf: Vec::new(),
            touch_buf: Vec::new(),
            gpu: None,
            viewport: None,
            headless_page: None,
            edit: Edit::default(),
            doc: new_document(cx.try_global::<audio::PeerId>().map(|p| p.0.as_str())),
            session: Session::default(),
            live: Vec::new(),
            moved: Vec::new(),
            drag: ink::DragPlan::default(),
            anchored: Vec::new(),
            fills: Vec::new(),
            placed: Vec::new(),
            fill_scratch: Vec::new(),
            quads: Vec::new(),
            executor: cx.background_executor().clone(),
            wake,
            focus,
            ranges: Vec::new(),
            stats: Stats::default(),
            text_menu: Default::default(),
            insets: WindowInsets::default(),
            capture: Rc::default(),
            renders: 0,
            hover: None,
            space: false,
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
        if self.gpu.is_none() {
            let renderer = Renderer::new(ctx.device(), ctx.queue(), ctx.texture_format());
            let target = Target::Window(WgpuRenderTarget::new(&ctx, target_size(window)));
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
        let mut buf = std::mem::take(&mut self.pen_buf);
        self.pen.drain(&mut buf);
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
        self.touch.drain(&mut buf);
        for (e, at) in buf.drain(..) {
            let phase = phase(e.phase);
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
        self.pencil.drain(&mut gestures);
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
        cx.emit(CanvasEvent::Pressed);
        self.doc.canvas_undo_boundary();
        self.session.shift = e.modifiers.shift;
        match e.button {
            MouseButton::Left if self.space => {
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
        self.doc.canvas_undo_boundary();
        self.ask_insert(cx);
        cx.notify();
    }

    /// Picks the tool `key` stands for; false when it stands for none.
    fn tool_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some((tool, _)) = TOOL_KEYS.iter().find(|(_, k)| k.eq_ignore_ascii_case(key))
        else {
            return false;
        };
        self.session.pick_tool(&mut self.doc, *tool);
        // An open popover holds the last tool's options.
        cx.emit(CanvasEvent::Pressed);
        true
    }

    fn key_up(&mut self, e: &KeyUpEvent, cx: &mut Context<Self>) {
        if e.keystroke.key == "space" {
            self.release_space(cx);
        }
    }

    fn release_space(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.space) {
            cx.notify();
        }
    }

    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let page = self
            .gpu
            .as_ref()
            .map(|g| &g.page)
            .or(self.headless_page.as_ref());
        let typing = page.is_some_and(|p| p.chrome.typing());
        let free = !typing && self.session.editing().is_none();
        let plain = free && !e.keystroke.modifiers.modified();
        match e.keystroke.key.as_str() {
            "escape" => {
                // A popover opened by pointer leaves focus here.
                cx.emit(CanvasEvent::Pressed);
                self.session.cancel_placement();
                self.session.end_crop(&mut self.doc, false);
                self.session.set_editing(&mut self.doc, None);
                if self.session.point_editing(&self.doc).is_some() {
                    self.session.toggle_point_edit(&self.doc);
                }
            }
            "delete" | "backspace" if free => {
                self.doc.canvas_undo_boundary();
                self.session.delete_selected(&mut self.doc);
                self.doc.canvas_undo_boundary();
            }
            _ if page.is_some_and(|p| p.chrome.key(e)) => {}
            key @ ("b" | "i")
                if e.keystroke.modifiers.secondary() && self.toggle_box(key, cx) =>
            {
                cx.stop_propagation()
            }
            "m" if plain => cx.emit(CanvasEvent::Embed),
            "space" if plain => self.space = true,
            key @ ("[" | "]") if plain => {
                let size = centring_size(window, cx);
                self.session.step_flag(&self.doc, key == "]", size);
            }
            "enter" if plain && self.session.point_editing(&self.doc).is_none() => {
                self.session.toggle_point_edit(&self.doc)
            }
            key if plain && self.tool_key(key, cx) => {}
            "a" if free && e.keystroke.modifiers.secondary() => {
                self.session.select_all(&mut self.doc)
            }
            "z" if free && e.keystroke.modifiers.secondary() => {
                self.session.end_crop(&mut self.doc, true);
                if self.doc.canvas_undo(e.keystroke.modifiers.shift) {
                    self.session.select(&self.doc, None);
                }
            }
            key @ ("c" | "x" | "v") if free && e.keystroke.modifiers.secondary() => match key {
                "v" => self.paste(visible_center(window, cx), window, cx),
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
        let Some(gpu) = self.gpu.as_mut() else { return };
        let vp = window.viewport_size();
        let vp = [vp.width.as_f32(), vp.height.as_f32()];
        gpu.target.resize(&gpu.ctx, target_size(window));
        self.viewport = Some(vp);
        self.render_gpu(vp, window.scale_factor(), None, th, cx);
    }

    fn render_gpu(
        &mut self,
        vp: [f32; 2],
        scale: f32,
        still: Option<&Still>,
        th: &Theme,
        cx: &App,
    ) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        let started = Instant::now();
        let (device, queue) = (gpu.ctx.device(), gpu.ctx.queue());
        if still.is_none() {
            gpu.textures.begin_frame(device, queue);
        }
        let doc = &self.doc;
        gpu.layers.retain(|id, c| {
            doc.layers()
                .iter()
                .any(|l| l.id == *id && l.epoch() == c.ink.epoch())
        });
        for l in doc.layers() {
            let cache = gpu.layers.entry(l.id).or_insert_with(|| LayerGpu {
                ink: Ink::default(),
                gpu: GpuInk::new(device, gpu.renderer.points_layout().clone()),
            });
            cache.ink.sync(doc, l);
            cache.gpu.sync(device, queue, &mut cache.ink);
        }
        let srgb = gpu.ctx.texture_format().is_srgb();
        macro_rules! rgba {
            ($c:expr) => {
                [$c.red, $c.green, $c.blue, $c.alpha]
            };
        }
        let mut colors = Palette::of(doc);
        if still.is_none()
            && let Some((index, rgb)) = self.session.live_color()
        {
            colors.preview(index, rgb);
        }
        gpu.renderer
            .set_palette(queue, &colors, palette::ink(th), srgb);

        let [card, soft] = [th.tokens.palette.card, th.tokens.palette.fg_soft].map(|h| {
            let c = gpui::hsla_to_rgba(h);
            target_color([c.red, c.green, c.blue, 1.0], srgb)
        });

        let pen = self.session.live_pen().unwrap_or_default();
        let mut points: Vec<_> = match still {
            Some(_) => Vec::new(),
            None => self.session.live_points().copied().collect(),
        };
        stroke::dedupe(&mut points);
        let live = stroke::from_pen_points(&points, pen.color, pen.dashed.then_some(pen.width));
        self.live.clear();
        let mut full = Vec::new();
        let live_full = match live {
            Some(stroke::Geometry::Packed(words)) => {
                self.live.extend(words);
                self.live.extend([[0; 2]; 2]);
                None
            }
            Some(stroke::Geometry::Wide(samples)) => Some(append_full(&mut full, samples)),
            None => None,
        };

        let camera = still.map_or(&self.session.camera, |s| &s.camera);
        let (mut min, mut max) = camera.visible(vp);
        let margin = MARGIN_PX / camera.zoom;
        (min, max) = (
            [min[0] - margin, min[1] - margin],
            [max[0] + margin, max[1] + margin],
        );
        let lod = ink::lod_level(camera.zoom);
        let active = self.session.active_layer(doc);
        let visible: Vec<_> = doc.layers().iter().filter(|l| l.visible).collect();

        let drags = match still {
            Some(_) => Vec::new(),
            None => self.session.stroke_drags(doc),
        };
        // Like myelin's per-element offset: a pure move redraws the strokes' uploaded records shifted, so a drag costs nothing per point.
        self.drag.start(&drags, lod);
        self.moved.resize_with(visible.len(), Vec::new);
        let preview_layer = visible
            .iter()
            .rev()
            .find(|l| drags.iter().any(|d| d.layer == l.id))
            .map(|l| l.id);
        let (emin, emax) = {
            let m = (CULL_MARGIN_PX - MARGIN_PX) / camera.zoom;
            ([min[0] - m, min[1] - m], [max[0] + m, max[1] + m])
        };
        self.session.flow.set_shaper(gpu.page.shaper(&doc.blobs));
        let slots = self.session.flow.slots(doc);
        #[derive(Default)]
        struct BlockDraw {
            transform: Option<usize>,
            quads: Range<usize>,
            anchored: Range<u32>,
            fills: Range<u32>,
            full: Vec<Range<u32>>,
            /// The frame whose attached ink the group's ranges are in, and their level of detail.
            hung: Option<(BlockId, usize)>,
        }
        fn append_full(
            stream: &mut Vec<[u32; 4]>,
            samples: impl IntoIterator<Item = stroke::Sample>,
        ) -> Range<u32> {
            let start = stream.len() as u32;
            stream.extend(samples.into_iter().map(stroke::Sample::gpu_words));
            start..stream.len() as u32
        }
        fn push_ink(
            runs: &mut Vec<BlockDraw>,
            geometry: stroke::Geometry,
            packed: &mut Vec<[u32; 2]>,
            full: &mut Vec<[u32; 4]>,
        ) {
            match geometry {
                stroke::Geometry::Packed(words) => {
                    let start = packed.len() as u32;
                    packed.extend(words);
                    let end = packed.len() as u32;
                    if let Some(last) = runs.last_mut()
                        && !last.anchored.is_empty()
                        && last.anchored.end == start
                    {
                        last.anchored.end = end;
                    } else {
                        runs.push(BlockDraw {
                            anchored: start..end,
                            ..Default::default()
                        });
                    }
                }
                stroke::Geometry::Wide(samples) => {
                    let range = append_full(full, samples);
                    if let Some(last) = runs.last_mut()
                        && !last.full.is_empty()
                    {
                        last.full.push(range);
                    } else {
                        runs.push(BlockDraw {
                            full: vec![range],
                            ..Default::default()
                        });
                    }
                }
            }
        }
        let mut prepared = HashMap::new();
        // Visible blocks with a transform: their slot in `placed` and the layout area that shows.
        let mut transformed = HashMap::new();
        self.placed.clear();
        self.quads.clear();
        let defaults = cx
            .try_global::<DeviceCanvasStyle>()
            .cloned()
            .unwrap_or_default();
        let style = hud::appearance(&doc.canvas_style(), &doc.blobs, &defaults);
        let pattern = style.pattern;
        // The legacy app's thumbnails leave out the canvas pattern and background.
        let tile = style.tile.filter(|_| still.is_none()).and_then(|tile| {
            let key = crate::blocks::page::widget::key("canvas-tile", &tile.blob, false);
            if let Some(bytes) = tile.bytes {
                gpu.textures.request(key, 0, move || {
                    crate::blocks::page::widget::decode_raster(&bytes)
                });
            }
            let [w, h] = [vp[0] / camera.zoom, vp[1] / camera.zoom];
            let [tw, th] = tile.world_size;
            let [x, y] = camera.offset.map(|v| -v);
            let [u, v] = [(x.rem_euclid(tw) / tw), (y.rem_euclid(th) / th)];
            if gpu.textures.best(key, 0).is_some()
                && [w / tw, h / th].iter().all(|size| size.is_finite())
            {
                let mut quad = Quad::textured([x, y, w, h], (key, 0), 1.0);
                quad.uv = [u, v, u + w / tw, v + h / th];
                self.quads.push(quad);
                Some((key, 0))
            } else {
                None
            }
        });
        for l in &visible {
            let mut blocks = Vec::new();
            for e in doc.blocks(l.id) {
                let rect = self.session.block_rect(e);
                let mut bounds = if matches!(e.kind, BlockKind::Pdf { .. }) {
                    doc.pdf_display_rect(e.id, rect).unwrap_or(rect)
                } else {
                    rect
                };
                let affine = self.session.block_affine(e);
                if let Some(affine) = affine {
                    bounds = affine.bounds(bounds);
                }
                if bounds[0] > emax[0]
                    || bounds[1] > emax[1]
                    || bounds[0] + bounds[2] < emin[0]
                    || bounds[1] + bounds[3] < emin[1]
                {
                    continue;
                }
                if let Some(affine) = affine {
                    // A collapsed or unrepresentable transform draws nothing.
                    let Some((placed, inverse)) =
                        Placed::new(affine, [rect[0], rect[1]]).zip(affine.inverse())
                    else {
                        continue;
                    };
                    let [x, y, w, h] = inverse.bounds([
                        emin[0],
                        emin[1],
                        emax[0] - emin[0],
                        emax[1] - emin[1],
                    ]);
                    transformed.insert(e.id, (self.placed.len(), [[x, y], [x + w, y + h]]));
                    self.placed.push(placed);
                }
                blocks.push(VisibleBlock { el: e, rect });
            }
            let mut ctx = PrepareCtx {
                layer: l.id,
                blocks: &[],
                offset: camera.offset,
                zoom: camera.zoom,
                scale,
                viewport_px: [vp[0] * scale, vp[1] * scale],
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
                editing: self.session.editing().filter(|_| still.is_none()),
                still: still.is_some(),
            };
            let mut i = 0;
            while i < blocks.len() {
                let start = ctx.quads.len();
                ctx.blocks = &blocks[i..=i];
                // A transformed block is prepared against a camera over its own layout space.
                let (offset, zoom, size) = match transformed.get(&blocks[i].el.id) {
                    Some(&(slot, [min, max])) => {
                        let zoom = camera.zoom * self.placed[slot].stretch;
                        let size = [0, 1].map(|i| (max[i] - min[i]) * zoom * scale);
                        ([-min[0], -min[1]], zoom, size)
                    }
                    None => (camera.offset, camera.zoom, [vp[0] * scale, vp[1] * scale]),
                };
                (ctx.offset, ctx.zoom, ctx.viewport_px) = (offset, zoom, size);
                match blocks[i].el.kind {
                    BlockKind::Pdf { .. } => gpu.pdf.prepare(&mut ctx, doc),
                    BlockKind::Latex { .. } => gpu.latex.prepare(&mut ctx),
                    BlockKind::Audio { .. } => gpu.audio.prepare(
                        &mut ctx,
                        &mut gpu.text,
                        &self.audio,
                        doc,
                        th,
                        srgb,
                        cx,
                    ),
                    BlockKind::Text { .. } => gpu.text.prepare(&mut ctx, doc),
                    BlockKind::Image(_) => crate::blocks::image::prepare(
                        &mut ctx,
                        self.session
                            .crop_of(doc, blocks[i].el.id)
                            .filter(|_| still.is_none()),
                    ),
                    // The legacy app's thumbnails leave flags out.
                    BlockKind::Flag { .. } if still.is_some() => {}
                    BlockKind::Flag { .. } => {
                        crate::blocks::flag::prepare(&mut ctx, &self.session.flag_types)
                    }
                    BlockKind::Page(_) => gpu.page.prepare(&mut ctx, &mut gpu.text.glyphs),
                    // Its output is a web view or gpui elements, which a still can't hold.
                    BlockKind::CodeOutput { .. } if still.is_some() => {
                        let fill = ctx.soft.map(|v| v * 0.13);
                        ctx.quads.push(Quad::rounded(blocks[i].rect, 10.0, fill));
                    }
                    BlockKind::CodeOutput { .. } => {}
                    BlockKind::Widget { .. } => crate::blocks::widget::prepare(&mut ctx, srgb),
                    BlockKind::Shape { .. } => {} // drawn with the ink so it layers and previews drags like a stroke
                }
                if start < ctx.quads.len() {
                    prepared.insert(
                        (l.id, blocks[i].el.id),
                        BlockDraw {
                            quads: start..ctx.quads.len(),
                            ..Default::default()
                        },
                    );
                }
                i += 1;
            }
        }
        let orders: Vec<_> = visible.iter().map(|l| l.paint_order()).collect();
        let mut runs = HashMap::<BlockId, Vec<_>>::new();
        for run in orders.iter().flatten() {
            if let PaintRun::Ink(frame, ids) = run {
                runs.entry(*frame).or_default().push(ids.clone());
            }
        }
        gpu.hung.retain(|frame, _| runs.contains_key(frame));
        for (id, runs) in runs {
            if let Some(frame) = hung::frame_of(doc, id) {
                let hung = gpu.hung.entry(id);
                hung.or_insert_with(|| Hung::new(device, &gpu.renderer))
                    .sync((device, queue), doc, frame, runs, &self.session.flow);
            }
        }
        self.anchored.clear();
        self.fills.clear();
        let colors = *gpu.renderer.colors();
        for l in &visible {
            for b in doc.blocks(l.id) {
                let start = self.anchored.len() as u32;
                let fill_start = self.fills.len() as u32;
                let [emin, emax] = transformed.get(&b.id).map_or([emin, emax], |t| t.1);
                if let Some(geom) = self.session.block_shape(b) {
                    shape::draw(
                        b,
                        geom,
                        (emin, emax),
                        &colors,
                        &mut self.fill_scratch,
                        &mut self.anchored,
                        &mut self.fills,
                    );
                }
                if matches!(b.kind, BlockKind::Shape { .. })
                    && (self.anchored.len() as u32 != start
                        || self.fills.len() as u32 != fill_start)
                {
                    let draw = prepared.entry((l.id, b.id)).or_default();
                    draw.anchored = start..self.anchored.len() as u32;
                    draw.fills = fill_start..self.fills.len() as u32;
                }
            }
        }
        let mut fallback = HashMap::<_, Vec<BlockDraw>>::new();
        for ink in doc.fallback_ink() {
            let geometry = match self.session.ink_preview(doc, ink.page, ink.id) {
                Some(map) => world_ink_geometry(&ink).mapped(map, None),
                None => Some(world_ink_geometry(&ink)),
            };
            let Some(geometry) = geometry else { continue };
            let [x, y, right, bottom] = geometry.bounds();
            if x <= emax[0] && y <= emax[1] && right >= emin[0] && bottom >= emin[1] {
                let band = fallback.entry(ink.layer).or_default();
                push_ink(band, geometry, &mut self.anchored, &mut full);
            }
        }
        if still.is_none() {
            gpu.pdf.end_frame();
            gpu.text.end_frame();
            gpu.page.end_frame(&self.session.flow);
            gpu.textures.end_frame();
        }
        // One submission group per visible block or contiguous ink run.
        // Culled blocks don't break ink batches. Preview overlays come last.
        let mut groups: Vec<(usize, BlockDraw, Option<usize>, bool)> = Vec::new();
        if !transformed.is_empty() {
            for (key, draw) in &mut prepared {
                draw.transform = transformed.get(&key.1).map(|t| t.0);
            }
        }
        // How each frame's ink shows now, against where it was uploaded: its transform, detail and visible area.
        let mut shown =
            HashMap::<BlockId, Option<(Option<usize>, usize, [[f32; 2]; 2])>>::new();
        let mut dragged = HashMap::new();
        for (layer_index, l) in visible.iter().enumerate() {
            let ink = &gpu.layers[&l.id].ink;
            self.drag.layer(
                doc,
                l.id,
                ink,
                &drags,
                &mut Vec::new(),
                &mut self.moved[layer_index],
            );
            let mut pending = None;
            let push_packed_run =
                |slots: Range<u32>,
                 pending: &mut Option<usize>,
                 groups: &mut Vec<(usize, BlockDraw, Option<usize>, bool)>,
                 ranges: &mut Vec<Vec<Range<u32>>>| {
                    if slots.is_empty() {
                        return;
                    }
                    let i = *pending.get_or_insert_with(|| {
                        let i = groups.len();
                        if ranges.len() <= i {
                            ranges.resize_with(i + 1, Vec::new);
                        }
                        ranges[i].clear();
                        groups.push((layer_index, BlockDraw::default(), Some(i), false));
                        i
                    });
                    ink.visible_run(slots, lod, min, max, &mut ranges[i]);
                };
            for run in &orders[layer_index] {
                match run {
                    &PaintRun::Block(id) => {
                        if let Some(block) = prepared.remove(&(l.id, id)) {
                            pending = None;
                            // Keep adjacent quads in one texture/pipeline batch.
                            if let Some((prev_layer, prev, None, _)) = groups.last_mut()
                                && *prev_layer == layer_index
                                && prev.transform == block.transform
                                && prev.anchored.is_empty()
                                && prev.fills.is_empty()
                                && prev.full.is_empty()
                                && !prev.quads.is_empty()
                                && !block.quads.is_empty()
                                && prev.quads.end == block.quads.start
                            {
                                prev.quads.end = block.quads.end;
                                prev.anchored = block.anchored;
                                prev.fills = block.fills;
                            } else {
                                groups.push((layer_index, block, None, false));
                            }
                        }
                    }
                    PaintRun::Ink(id, ids) => {
                        let Some((hung, frame)) =
                            gpu.hung.get(id).zip(hung::frame_of(doc, *id))
                        else {
                            continue;
                        };
                        let slot = transformed.get(id).map(|t| t.0);
                        let &mut Some((transform, lod, [min, max])) =
                            shown.entry(*id).or_insert_with(|| {
                                let (from, to) = (frame.rect, self.session.block_rect(frame));
                                let drag = (from != to).then(|| match frame.kind {
                                    BlockKind::Page(_) => Affine::between(
                                        [from[0], from[1], 1., 1.],
                                        [to[0], to[1], 1., 1.],
                                    ),
                                    _ => Affine::between(from, to),
                                });
                                let map = match (drag, self.session.block_affine(frame)) {
                                    (None, None) => return Some((None, lod, [min, max])),
                                    (Some(drag), Some(affine)) => drag.then(affine),
                                    (drag, affine) => drag.or(affine)?,
                                };
                                let placed = Placed::new(map, [from[0], from[1]])?;
                                let [x, y, w, h] = map.inverse()?.bounds([
                                    min[0],
                                    min[1],
                                    max[0] - min[0],
                                    max[1] - min[1],
                                ]);
                                let slot =
                                    slot.filter(|_| drag.is_none()).unwrap_or_else(|| {
                                        self.placed.push(placed);
                                        self.placed.len() - 1
                                    });
                                let lod = ink::lod_level(camera.zoom * placed.stretch);
                                Some((Some(slot), lod, [[x, y], [x + w, y + h]]))
                            })
                        else {
                            continue;
                        };
                        let slots = hung.slots(ids);
                        // What the frame's buffers can't draw: full precision ink and ink on the move.
                        let mut loose: Vec<_> = hung
                            .ink
                            .wide
                            .range(slots.clone())
                            .map(|(&i, samples)| {
                                (i, transform, Some(stroke::Geometry::Wide(samples.clone())))
                            })
                            .collect();
                        if self.session.moves_ink() {
                            // A page's ink is mapped from where the page shows; a PDF's from where it was.
                            let shift = match frame.kind {
                                BlockKind::Page(_) => {
                                    let to = self.session.block_rect(frame);
                                    [to[0] - frame.rect[0], to[1] - frame.rect[1]]
                                }
                                _ => [0.; 2],
                            };
                            for (i, &ink) in slots.clone().zip(ids.iter()) {
                                if let Some(map) = self.session.ink_preview(doc, *id, ink) {
                                    let sources = dragged.entry(*id).or_insert_with(|| {
                                        let flow = &self.session.flow;
                                        hung::sources(doc, frame, flow)
                                    });
                                    let moved = sources
                                        .get(&ink)
                                        .and_then(hung::Source::geometry)
                                        .and_then(|ink| {
                                            let [dx, dy] = shift;
                                            ink.mapped(
                                                |[x, y, r]| map([x + dx, y + dy, r]),
                                                None,
                                            )
                                        });
                                    if hung.ink.wide.contains_key(&i) {
                                        loose.retain(|l| l.0 != i);
                                    }
                                    loose.push((i, slot, moved));
                                }
                            }
                            loose.sort_unstable_by_key(|l| l.0);
                        }
                        let mut push_hung = |slots: Range<u32>, groups: &mut Vec<_>| {
                            let i = groups.len();
                            if self.ranges.len() <= i {
                                self.ranges.resize_with(i + 1, Vec::new);
                            }
                            self.ranges[i].clear();
                            hung.ink
                                .visible_run(slots, lod, min, max, &mut self.ranges[i]);
                            if !self.ranges[i].is_empty() {
                                pending = None;
                                let draw = BlockDraw {
                                    transform,
                                    hung: Some((*id, lod)),
                                    ..Default::default()
                                };
                                groups.push((layer_index, draw, Some(i), false));
                            }
                        };
                        let mut start = slots.start;
                        for (i, transform, geometry) in loose {
                            push_hung(start..i, &mut groups);
                            start = i + 1;
                            let mut runs = Vec::new();
                            if let Some(geometry) = geometry {
                                push_ink(&mut runs, geometry, &mut self.anchored, &mut full);
                            }
                            groups.extend(runs.into_iter().map(|run| {
                                (layer_index, BlockDraw { transform, ..run }, None, false)
                            }));
                        }
                        push_hung(start..slots.end, &mut groups);
                    }
                    PaintRun::Strokes(slots) => {
                        let mut packed_start = slots.start;
                        for (&index, samples) in ink.wide.range(slots.clone()) {
                            let drag =
                                drags.iter().find(|d| d.layer == l.id && d.index == index);
                            let [x, y, w, h] = if let Some(d) = drag {
                                d.rect
                            } else {
                                let [x, y, right, bottom] = l.stroke_bounds()[index as usize];
                                [x, y, right - x, bottom - y]
                            };
                            if x > max[0] || y > max[1] || x + w < min[0] || y + h < min[1] {
                                continue;
                            }
                            push_packed_run(
                                packed_start..index,
                                &mut pending,
                                &mut groups,
                                &mut self.ranges,
                            );
                            let map = drag.map(|d| stroke::remap(d.base, d.rect));
                            let range = append_full(
                                &mut full,
                                samples.iter().copied().map(|sample| stroke::Sample {
                                    point: map
                                        .as_ref()
                                        .map_or(sample.point, |f| f(sample.point)),
                                    ..sample
                                }),
                            );
                            groups.push((
                                layer_index,
                                BlockDraw {
                                    full: vec![range],
                                    ..Default::default()
                                },
                                None,
                                false,
                            ));
                            packed_start = index + 1;
                            pending = None;
                        }
                        push_packed_run(
                            packed_start..slots.end,
                            &mut pending,
                            &mut groups,
                            &mut self.ranges,
                        );
                    }
                }
            }
            if let Some(runs) = fallback.remove(&l.id) {
                groups.extend(runs.into_iter().map(|run| (layer_index, run, None, false)));
            }
            if active == Some(l.id)
                && let Some(range) = &live_full
            {
                groups.push((
                    layer_index,
                    BlockDraw {
                        full: vec![range.clone()],
                        ..Default::default()
                    },
                    None,
                    false,
                ));
            }
            for (_, draw, index, _) in groups.iter().rev().take_while(|g| g.0 == layer_index) {
                if let Some(i) = index
                    && draw.hung.is_none()
                {
                    self.drag.exclude_dragged(&mut self.ranges[*i]);
                }
            }
            // Live and dragged ink draw with the last group, which must be untransformed and the layer's own.
            if groups.last().is_none_or(|g| {
                g.0 != layer_index || g.1.transform.is_some() || g.1.hung.is_some()
            }) {
                groups.push((layer_index, BlockDraw::default(), None, false));
            }
            groups.last_mut().unwrap().3 = true;
        }
        self.drag.finish();
        // The shader reads two records past the last stroke, where older frames leave theirs.
        if !self.anchored.is_empty() {
            self.anchored.extend([[0; 2]; 2]);
        }
        if !full.is_empty() {
            full.extend([[0; 4]; 2]);
        }
        let draws: Vec<_> = groups
            .iter()
            .filter(|(_, _, run, last)| *last || run.is_none_or(|r| !self.ranges[r].is_empty()))
            .map(|(i, draw, run, last)| {
                let own = &gpu.layers[&visible[*i].id];
                let (ink, buffers, lod) = match draw.hung {
                    Some((frame, lod)) => {
                        let hung = &gpu.hung[&frame];
                        (&hung.ink, &hung.gpu, lod)
                    }
                    None => (&own.ink, &own.gpu, lod),
                };
                LayerDraw {
                    quads: draw.quads.clone(),
                    anchored: draw.anchored.clone(),
                    fills: draw.fills.clone(),
                    full_ranges: &draw.full,
                    bind_group: buffers.bind_group(lod),
                    highlights: ink.highlights(lod),
                    ranges: run.map_or(&[][..], |r| self.ranges[r].as_slice()),
                    moved: if *last { &self.moved[*i] } else { &[] },
                    live: *last && active == Some(visible[*i].id),
                    preview: *last && preview_layer == Some(visible[*i].id),
                    transform: draw.transform,
                }
            })
            .collect();

        let resolve_color = |custom: Option<[u8; 3]>, inherited| match custom {
            Some([r, g, b]) => target_color(
                [r as f32 / 255., g as f32 / 255., b as f32 / 255., 1.],
                srgb,
            ),
            None => target_color(rgba!(gpui::hsla_to_rgba(inherited)), srgb),
        };
        let custom = style.background.filter(|_| still.is_none());
        let [r, g, b, _] = resolve_color(custom, th.tokens.palette.page);
        let frame = Frame {
            offset: camera.offset,
            zoom: camera.zoom,
            scale,
            viewport_px: still
                .map_or_else(|| gpu.target.size(), |s| s.size)
                .map(|v| v as f32),
            // Opaque even in a still: the highlighter passes keep their coverage in the target's alpha.
            background: [r, g, b, 1.0],
            pattern: match still {
                Some(_) => myelin_core::doc::CanvasPattern::Blank,
                None => pattern,
            },
            grid_color: resolve_color(style.pattern_color, th.tokens.palette.canvas_grid),
            tile,
            layers: &draws,
            live: &self.live,
            preview: &self.drag.preview,
            moved_by: self.drag.by,
            anchored: &self.anchored,
            full: &full,
            quads: &self.quads,
            fills: &self.fills,
            textures: &gpu.textures,
            glyph_atlas: gpu.text.atlas_bind_group(),
            color_atlas: gpu.text.color_bind_group(),
            placed: &self.placed,
        };
        let view = still.map_or_else(|| gpu.target.view(), |s| &s.view);
        let instances = gpu.renderer.draw(device, queue, view, &frame);
        if still.is_some() {
            return;
        }
        self.stats.instances = instances;
        self.stats.lod = lod;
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
        let vp = window.viewport_size();
        self.session.visible =
            Some([[covered(cx), 0.0], [vp.width.as_f32(), vp.height.as_f32()]]);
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

        let area = div().absolute().size_full().child(
            canvas(
                {
                    let capture = self.capture.clone();
                    move |bounds, window, _| {
                        // Inserted before every overlay and HUD surface, so whatever occludes it is on top.
                        let id = window.insert_hitbox(bounds, HitboxBehavior::Normal).id;
                        capture.set(Some(id));
                        touch::set_capture(Some(id));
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
        } else if self.space {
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

        let text_bar = self.text_bar(&th, cx);
        let code_ui = code::ui::overlay(self, window, &th, cx);
        let pdf_ui = self.pdf_ui.view(&self.doc, &self.session, window, cx);

        div()
            .size_full()
            .relative()
            .bg(th.tokens.palette.page)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e, window, cx| this.key_down(e, window, cx)))
            .on_key_up(cx.listener(|this, e, _, cx| this.key_up(e, cx)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let at = xy(window.mouse_position());
                this.add_image_files(paths.paths().to_vec(), at, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e, window, cx| this.mouse_down(e, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, e, window, cx| this.mouse_down(e, window, cx)),
            )
            // A held button keeps feeding the canvas over occluding chrome, so a drag never stalls under a button.
            .on_mouse_move_all({
                let view = cx.entity().downgrade();
                move |e: &MouseMoveEvent, phase, hitbox, window, cx| {
                    let routed = if e.pressed_button.is_some() {
                        phase == DispatchPhase::Capture
                    } else {
                        phase == DispatchPhase::Bubble && hitbox.is_hovered(window)
                    };
                    if routed {
                        view.update(cx, |this, cx| this.mouse_move(e, cx)).ok();
                    }
                }
            })
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e, _, cx| this.mouse_up(e, cx)),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, e, _, cx| this.mouse_up(e, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, e, _, cx| this.mouse_up(e, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Middle,
                cx.listener(|this, e, _, cx| this.mouse_up(e, cx)),
            )
            .on_scroll_wheel(cx.listener(|this, e, _, cx| this.scroll(e, cx)))
            .on_pinch(cx.listener(|this, e, _, cx| this.pinch(e, cx)))
            .children(self.gpu.as_ref().and_then(|g| {
                match &g.target {
                    Target::Window(t) => Some(
                        t.surface()
                            .object_fit(ObjectFit::Fill)
                            .absolute()
                            .size_full(),
                    ),
                    Target::Offscreen(_) => None,
                }
            }))
            .when_some(ruler_cursor.or(cursor), |d, c| d.cursor(c))
            .child(area)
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
