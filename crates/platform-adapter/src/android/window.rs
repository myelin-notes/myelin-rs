use std::{
    cell::{Cell, RefCell},
    ffi::{c_long, c_void},
    ptr,
    rc::{Rc, Weak},
    sync::Arc,
};

use anyhow::Context as _;
use futures::channel::oneshot;
use gpui::{
    AppLifecyclePhase, Bounds, Capslock, DevicePixels, DispatchEventResult, Edges, GpuSpecs,
    HitboxId, Modifiers, MouseButton, Pixels, PlatformAtlas, PlatformDisplay, PlatformInput,
    PlatformInputHandler, PlatformWindow, Point, PromptButton, PromptLevel,
    RequestFrameOptions, Scene, Size, TextInputConfiguration, TextInputStateChange,
    WindowAppearance, WindowBackgroundAppearance, WindowBounds, WindowControlArea,
    WindowInsets, px, size,
};
use gpui_wgpu::{GpuContext, WgpuRenderer, WgpuSurfaceConfig};
use ndk::native_window::NativeWindow;
use raw_window_handle as rwh;

use super::{
    convert::{self, Contacts},
    host,
    platform::{self, AndroidDisplay},
};

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// Surface state reported by `MoblSurfaceView`, shared by the platform, the display and the window.
#[derive(Default)]
struct State {
    /// `Platform::run`'s callback; runs once the first surface has a size.
    launch: Option<Box<dyn FnOnce()>>,
    /// A surface that no window has taken yet.
    surface: Option<Surface>,
    /// The Vulkan renderer made for `surface` before launch, for `open_window` to take.
    renderer: Option<(GpuContext, WgpuRenderer)>,
    /// Surface size in physical pixels.
    size: Size<DevicePixels>,
    /// Display density: physical pixels per dp. gpui `Pixels` are dp.
    scale_factor: f32,
    insets: WindowInsets,
    window: Weak<WindowInner>,
}

pub(crate) fn set_launch(launch: Box<dyn FnOnce()>) {
    STATE.with_borrow_mut(|state| state.launch = Some(launch));
}

pub(crate) fn surface_created(surface: NativeWindow) {
    let surface = Surface(surface);
    match current_window() {
        Some(window) => window.attach(surface),
        None => STATE.with_borrow_mut(|state| state.surface = Some(surface)),
    }
}

/// Returns whether the app has a window; false when it couldn't start (no working Vulkan).
pub(crate) fn surface_changed(width: i32, height: i32, density: f32) -> bool {
    log::info!("resize {width}x{height} px, density {density}");
    let launch = STATE.with_borrow_mut(|state| {
        state.size = size(DevicePixels(width), DevicePixels(height));
        state.scale_factor = density;
        state.launch.take()
    });
    if let Some(launch) = launch {
        // The app opens its window during launch, so only launch once there is a renderer.
        match prepare_renderer() {
            Ok(()) => launch(),
            Err(error) => log::error!("not starting the app: {error:#}"),
        }
    } else if let Some(window) = current_window() {
        window.resized();
    }
    current_window().is_some()
}

pub(crate) fn surface_destroyed() {
    match current_window() {
        Some(window) => window.detach(),
        None => STATE.with_borrow_mut(|state| state.surface = None),
    }
}

/// `safe_area` and `ime` in physical pixels, as `MoblBridge.insets` sends them. `scale` is passed
/// along because the first insets arrive before the surface reports its density.
pub(crate) fn insets_changed(safe_area: Edges<f32>, ime: Edges<f32>, scale: f32) {
    let dp = |edges: Edges<f32>| Edges {
        top: px(edges.top / scale),
        right: px(edges.right / scale),
        bottom: px(edges.bottom / scale),
        left: px(edges.left / scale),
    };
    let insets = WindowInsets {
        safe_area: dp(safe_area),
        ime: dp(ime),
    };
    log::info!(
        "insets safe_area {:?} ime {:?}",
        insets.safe_area,
        insets.ime
    );
    STATE.with_borrow_mut(|state| state.insets = insets.clone());
    crate::insets::INSETS.emit(insets.clone());
    if let Some(window) = current_window()
        && let Some(mut callback) = window.insets_changed.take()
    {
        callback(insets);
        window.insets_changed.replace(Some(callback));
    }
}

pub(crate) fn redraw() {
    if let Some(window) = current_window() {
        window.frame(RequestFrameOptions {
            require_presentation: true,
            force_render: true,
        });
    }
}

pub(crate) fn back_pressed() {
    crate::back::PRESSES.emit(());
    if let Some(window) = current_window()
        && let Some(mut callback) = window.back.take()
    {
        callback();
        window.back.replace(Some(callback));
    }
}

pub(crate) fn lifecycle(phase: AppLifecyclePhase) {
    if let Some(window) = current_window() {
        window.lifecycle(phase);
    }
}

pub(crate) fn logical_size() -> Size<Pixels> {
    STATE.with_borrow(|state| {
        size(
            px(state.size.width.0 as f32 / state.scale_factor),
            px(state.size.height.0 as f32 / state.scale_factor),
        )
    })
}

pub(super) fn scale_factor() -> f32 {
    STATE.with_borrow(|state| state.scale_factor)
}

pub(super) fn current_window() -> Option<Rc<WindowInner>> {
    STATE.with_borrow(|state| state.window.upgrade())
}

/// An `ANativeWindow` with the display handle wgpu wants alongside it.
#[derive(Clone, Debug)]
struct Surface(NativeWindow);

impl rwh::HasWindowHandle for Surface {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        self.0.window_handle()
    }
}

impl rwh::HasDisplayHandle for Surface {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        Ok(rwh::DisplayHandle::android())
    }
}

fn prepare_renderer() -> anyhow::Result<()> {
    let (surface, size) = STATE.with_borrow(|state| (state.surface.clone(), state.size));
    let surface = surface.context("no Android surface")?;
    let gpu_context = GpuContext::default();
    let renderer = WgpuRenderer::new(
        gpu_context.clone(),
        &surface,
        surface_config(size),
        None,
        None,
    )?;
    let info = gpu_context
        .borrow()
        .as_ref()
        .context("no GPU context")?
        .adapter
        .get_info();
    // gpui_wgpu falls back to GL on its own, but its GL renderer draws nothing on Android.
    anyhow::ensure!(
        info.backend == gpui_wgpu::wgpu::Backend::Vulkan,
        "Vulkan is required, but the GPU adapter is {} ({:?})",
        info.name,
        info.backend
    );
    log::info!("wgpu adapter: {info:?}");
    STATE.with_borrow_mut(|state| state.renderer = Some((gpu_context, renderer)));
    Ok(())
}

fn surface_config(size: Size<DevicePixels>) -> WgpuSurfaceConfig {
    WgpuSurfaceConfig {
        size,
        transparent: false,
        preferred_present_mode: None,
    }
}

pub(super) struct WindowInner {
    gpu_context: GpuContext,
    renderer: RefCell<WgpuRenderer>,
    /// The surface the renderer presents to. Kept alive while detached, because the detached
    /// wgpu surface still points at it until `attach` replaces it.
    surface: RefCell<Surface>,
    attached: Cell<bool>,
    /// Between `onStart` and `onStop`; no frames are requested outside it.
    visible: Cell<bool>,
    /// Between `onResume` and `onPause`.
    active: Cell<bool>,
    frame_pending: Cell<bool>,
    request_frame: RefCell<Option<Box<dyn FnMut(RequestFrameOptions)>>>,
    resize: RefCell<Option<Box<dyn FnMut(Size<Pixels>, f32)>>>,
    active_status_change: RefCell<Option<Box<dyn FnMut(bool)>>>,
    input: RefCell<Option<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>>,
    hovered_hitboxes: RefCell<Option<Box<dyn FnMut(Point<Pixels>) -> Vec<HitboxId>>>>,
    pub(super) input_handler: RefCell<Option<PlatformInputHandler>>,
    insets_changed: RefCell<Option<Box<dyn FnMut(WindowInsets)>>>,
    back: RefCell<Option<Box<dyn FnMut()>>>,
    pub(super) contacts: RefCell<Contacts>,
    pub(super) modifiers: Cell<Modifiers>,
    pub(super) capslock: Cell<Capslock>,
    pub(super) mouse_button: Cell<Option<MouseButton>>,
    pub(super) mouse_position: Cell<Point<Pixels>>,
}

impl WindowInner {
    pub(super) fn hovered_hitboxes(&self, at: Point<Pixels>) -> Vec<HitboxId> {
        // Taken out while it runs, like `input`.
        let Some(mut callback) = self.hovered_hitboxes.take() else {
            return Vec::new();
        };
        let ids = callback(at);
        self.hovered_hitboxes.borrow_mut().get_or_insert(callback);
        ids
    }

    pub(super) fn dispatch(&self, input: PlatformInput) -> bool {
        // Taken out while it runs, because gpui re-enters this window.
        let Some(mut callback) = self.input.take() else {
            return false;
        };
        let result = callback(input);
        self.input.replace(Some(callback));
        !result.propagate || result.default_prevented
    }

    fn attach(&self, surface: Surface) {
        let size = size(
            DevicePixels(surface.0.width()),
            DevicePixels(surface.0.height()),
        );
        let instance = self
            .gpu_context
            .borrow()
            .as_ref()
            .map(|c| c.instance.clone());
        let result = instance.context("no GPU context").and_then(|instance| {
            self.renderer.borrow_mut().replace_surface(
                &surface,
                surface_config(size),
                &instance,
            )
        });
        match result {
            Ok(()) => {
                // Drops the old surface only now that wgpu no longer references it.
                *self.surface.borrow_mut() = surface;
                self.attached.set(true);
            }
            Err(error) => log::error!("failed to attach the new surface: {error:#}"),
        }
    }

    /// `surfaceDestroyed`: the surface must not be drawn to after this returns.
    fn detach(&self) {
        self.attached.set(false);
        self.renderer.borrow_mut().unconfigure_surface();
    }

    fn resized(&self) {
        let (size, scale_factor) = STATE.with_borrow(|state| (state.size, state.scale_factor));
        self.renderer.borrow_mut().update_drawable_size(size);
        // Callbacks are taken out while they run, because they re-enter this window.
        if let Some(mut resize) = self.resize.take() {
            resize(logical_size(), scale_factor);
            self.resize.replace(Some(resize));
        }
        // Render now so the resized surface never shows a stale or empty buffer.
        self.frame(RequestFrameOptions {
            require_presentation: true,
            force_render: true,
        });
    }

    fn lifecycle(&self, phase: AppLifecyclePhase) {
        match phase {
            AppLifecyclePhase::Active | AppLifecyclePhase::Inactive => {
                let active = phase == AppLifecyclePhase::Active;
                self.active.set(active);
                if let Some(mut callback) = self.active_status_change.take() {
                    callback(active);
                    self.active_status_change.replace(Some(callback));
                }
            }
            AppLifecyclePhase::Background => self.visible.set(false),
            AppLifecyclePhase::Foreground => {
                self.visible.set(true);
                self.post_frame();
            }
        }
    }

    fn frame(&self, options: RequestFrameOptions) {
        if !self.attached.get() || !self.visible.get() {
            return;
        }
        if let Some(mut request_frame) = self.request_frame.take() {
            request_frame(options);
            self.request_frame.replace(Some(request_frame));
        }
    }

    fn post_frame(&self) {
        if self.visible.get() && !self.frame_pending.replace(true) {
            // SAFETY: called on the UI thread, which has a looper and therefore a choreographer.
            unsafe {
                ndk_sys::AChoreographer_postFrameCallback(
                    ndk_sys::AChoreographer_getInstance(),
                    Some(on_frame),
                    ptr::null_mut(),
                )
            };
        }
    }
}

// `AChoreographer_postFrameCallback64` needs API 29; the time argument is unused, so the
// 32-bit `long` overflow on armeabi-v7a does not matter.
unsafe extern "C" fn on_frame(_frame_time_nanos: c_long, _data: *mut c_void) {
    if let Some(window) = current_window() {
        window.frame_pending.set(false);
        let force_render = window.renderer.borrow_mut().needs_redraw();
        window.frame(RequestFrameOptions {
            require_presentation: false,
            force_render,
        });
    }
}

pub(crate) struct AndroidWindow {
    inner: Rc<WindowInner>,
    display: Rc<dyn PlatformDisplay>,
}

impl AndroidWindow {
    pub(crate) fn new() -> anyhow::Result<Self> {
        let (surface, renderer) =
            STATE.with_borrow_mut(|state| (state.surface.take(), state.renderer.take()));
        let (surface, (gpu_context, renderer)) = surface
            .zip(renderer)
            .context("no Android surface and renderer to open a window on")?;
        let inner = Rc::new(WindowInner {
            gpu_context,
            renderer: RefCell::new(renderer),
            surface: RefCell::new(surface),
            attached: Cell::new(true),
            visible: Cell::new(true),
            active: Cell::new(true),
            frame_pending: Cell::new(false),
            request_frame: RefCell::default(),
            resize: RefCell::default(),
            active_status_change: RefCell::default(),
            input: RefCell::default(),
            hovered_hitboxes: RefCell::default(),
            input_handler: RefCell::default(),
            insets_changed: RefCell::default(),
            back: RefCell::default(),
            contacts: RefCell::default(),
            modifiers: Cell::default(),
            capslock: Cell::default(),
            mouse_button: Cell::default(),
            mouse_position: Cell::default(),
        });
        STATE.with_borrow_mut(|state| state.window = Rc::downgrade(&inner));
        Ok(Self {
            inner,
            display: Rc::new(AndroidDisplay),
        })
    }
}

impl rwh::HasWindowHandle for AndroidWindow {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        let raw = self.inner.surface.borrow().window_handle()?.as_raw();
        // SAFETY: the surface is only replaced from a JNI callback, which cannot run while
        // this borrow of the window is held on the UI thread.
        Ok(unsafe { rwh::WindowHandle::borrow_raw(raw) })
    }
}

impl rwh::HasDisplayHandle for AndroidWindow {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        Ok(rwh::DisplayHandle::android())
    }
}

impl PlatformWindow for AndroidWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        Bounds::new(Point::default(), logical_size())
    }

    fn is_maximized(&self) -> bool {
        false
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Fullscreen(self.bounds())
    }

    fn content_size(&self) -> Size<Pixels> {
        logical_size()
    }

    fn resize(&mut self, _size: Size<Pixels>) {}

    fn scale_factor(&self) -> f32 {
        STATE.with_borrow(|state| state.scale_factor)
    }

    fn appearance(&self) -> WindowAppearance {
        platform::appearance()
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(self.display.clone())
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.inner.mouse_position.get()
    }

    fn modifiers(&self) -> Modifiers {
        self.inner.modifiers.get()
    }

    fn capslock(&self) -> Capslock {
        self.inner.capslock.get()
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.inner.input_handler.replace(Some(input_handler));
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.inner.input_handler.take()
    }

    fn set_text_input_configuration(&mut self, configuration: TextInputConfiguration) {
        host::text_input_config(
            convert::input_type(&configuration),
            convert::ime_options(&configuration),
        );
    }

    // gpui calls this when a text field gains or loses focus, and never calls
    // `show_soft_keyboard`/`hide_soft_keyboard` itself. Kotlin defers the IME calls past the
    // current frame, because the IME calls back into the input handler.
    fn text_input_state_changed(&self, change: TextInputStateChange) {
        match change {
            TextInputStateChange::FocusGained => host::text_input_active(true),
            TextInputStateChange::FocusLost => host::text_input_active(false),
            TextInputStateChange::SelectionChanged | TextInputStateChange::ContentChanged => {
                host::text_state_changed()
            }
        }
    }

    fn show_soft_keyboard(&self) {
        host::text_input_active(true);
    }

    fn hide_soft_keyboard(&self) {
        host::text_input_active(false);
    }

    fn insets(&self) -> WindowInsets {
        STATE.with_borrow(|state| state.insets.clone())
    }

    fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>) {
        self.inner.insets_changed.replace(Some(callback));
    }

    fn set_back_handler(&self, callback: Box<dyn FnMut()>) {
        self.inner.back.replace(Some(callback));
    }

    fn set_back_enabled(&self, enabled: bool) {
        host::back_enabled(enabled);
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        msg: &str,
        detail: Option<&str>,
        answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        platform::prompt(msg, detail, answers)
    }

    fn activate(&self, _token: Option<&str>) -> bool {
        false
    }

    fn is_active(&self) -> bool {
        self.inner.active.get()
    }

    fn is_hovered(&self) -> bool {
        false
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Opaque
    }

    fn set_title(&mut self, _title: &str) {}

    fn set_background_appearance(&self, _background_appearance: WindowBackgroundAppearance) {}

    fn minimize(&self) {}

    fn zoom(&self) {}

    fn toggle_fullscreen(&self) {}

    fn is_fullscreen(&self) -> bool {
        true
    }

    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        // Weak: gpui stores the waker in state that `request_frame` captures.
        let inner = Rc::downgrade(&self.inner);
        Some(Rc::new(move || {
            if let Some(inner) = inner.upgrade() {
                inner.post_frame();
            }
        }))
    }

    fn schedule_frame(&self) {
        self.inner.post_frame();
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.inner.request_frame.replace(Some(callback));
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.inner.input.replace(Some(callback));
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.inner.active_status_change.replace(Some(callback));
    }

    fn on_hover_status_change(&self, _callback: Box<dyn FnMut(bool)>) {}

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.inner.resize.replace(Some(callback));
    }

    fn on_moved(&self, _callback: Box<dyn FnMut()>) {}

    fn on_should_close(&self, _callback: Box<dyn FnMut() -> bool>) {}

    fn on_hit_test_window_control(
        &self,
        _callback: Box<dyn FnMut() -> Option<WindowControlArea>>,
    ) {
    }

    fn on_hovered_hitboxes(&self, callback: Box<dyn FnMut(Point<Pixels>) -> Vec<HitboxId>>) {
        self.inner.hovered_hitboxes.replace(Some(callback));
    }

    fn on_close(&self, _callback: Box<dyn FnOnce()>) {}

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        platform::set_appearance_callback(callback);
    }

    fn draw(&self, scene: &Scene) {
        if !self.inner.renderer.borrow_mut().draw(scene) {
            // The renderer reconfigured a lost or outdated surface; retry on the next vsync.
            self.inner.post_frame();
        }
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.inner.renderer.borrow().sprite_atlas().clone()
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        Some(self.inner.renderer.borrow().gpu_specs())
    }

    fn gpu_context_info(&self) -> Option<Box<dyn std::any::Any>> {
        self.inner
            .renderer
            .borrow()
            .gpu_context_info()
            .map(|context| Box::new(context) as Box<dyn std::any::Any>)
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {}
}
