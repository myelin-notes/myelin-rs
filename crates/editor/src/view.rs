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
    block::BlockId,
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
    Editor,
};

const MOUSE_ID: u64 = u64::MAX;
const SYNTH_BATCH: u32 = 10_000;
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
    /// The window size the last frame drew for, in logical pixels, and how much of its left was covered.
    viewport: Option<([f32; 2], f32)>,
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

/// Width of each window's left edge that another panel covers. The canvas still draws under it, so only what must
/// stay reachable moves clear.
#[derive(Default)]
pub struct Covered(HashMap<gpui::WindowId, f32>);

impl gpui::Global for Covered {}

impl Covered {
    pub fn get(window: &Window, cx: &App) -> f32 {
        let id = window.window_handle().window_id();
        let all = cx.try_global::<Self>();
        all.and_then(|c| c.0.get(&id).copied()).unwrap_or_default()
    }

    pub fn set(width: f32, window: &Window, cx: &mut App) {
        let id = window.window_handle().window_id();
        cx.default_global::<Self>().0.insert(id, width);
    }
}

/// The system's safe area and keyboard, republished because the platform's stream has one subscriber, the canvas.
#[derive(Clone, Default)]
pub struct Insets(pub WindowInsets);

impl gpui::Global for Insets {}

pub(crate) fn covered(window: &Window, cx: &App) -> f32 {
    Covered::get(window, cx)
}

/// The middle of the uncovered part of the window.
pub(crate) fn visible_center(window: &Window, cx: &App) -> [f32; 2] {
    let v = window.viewport_size();
    [
        (v.width.as_f32() + covered(window, cx)) / 2.0,
        v.height.as_f32() / 2.0,
    ]
}

/// A size whose middle is `visible_center`, for camera and placement calls that centre in the viewport.
pub(crate) fn centring_size(window: &Window, cx: &App) -> [f32; 2] {
    let v = window.viewport_size();
    [v.width.as_f32() + covered(window, cx), v.height.as_f32()]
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
    /// The pen goes to whichever canvas asked last, so the active window's has to ask again.
    pub(crate) fn take_input(&mut self, cx: &mut Context<Self>) {
        (self.pen, self.touch, self.pencil) = subscribe_input(cx);
    }

    /// Takes over from the canvas that was on screen.
    pub(crate) fn adopt(
        &mut self,
        from: &mut CanvasView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.take_input(cx);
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
            paint: Default::default(),
            executor: cx.background_executor().clone(),
            wake,
            focus,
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
                self.session.delete_selected(&mut self.doc);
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
        self.viewport = Some((vp, covered(window, cx)));
        let started = Instant::now();
        gpu.textures.begin_frame(gpu.ctx.device(), gpu.ctx.queue());
        let scene = Scene::window(&self.doc, &self.session, vp, window.scale_factor(), cx);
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
        let vp = window.viewport_size();
        self.session.visible = Some([
            [covered(window, cx), 0.0],
            [vp.width.as_f32(), vp.height.as_f32()],
        ]);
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

        let text_bar = self.text_bar(&th, window, cx);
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
