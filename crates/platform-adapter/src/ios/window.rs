use std::{
    cell::{Cell, OnceCell, RefCell},
    ffi::c_void,
    ptr::NonNull,
    rc::Rc,
    sync::Arc,
};

use futures::channel::oneshot;
use gpui::{
    AppLifecyclePhase, Bounds, Capslock, DispatchEventResult, GpuSpecs, HitboxId, Modifiers,
    Pixels, PlatformAtlas, PlatformDisplay, PlatformInput, PlatformInputHandler,
    PlatformWindow, Point, PromptButton, PromptLevel, RequestFrameOptions, Scene, Size,
    TextInputConfiguration, TextInputStateChange, WindowAppearance, WindowBackgroundAppearance,
    WindowBounds, WindowControlArea, WindowInsets, px, size,
};
use gpui_wgpu::{GpuContext, WgpuRenderer, WgpuSurfaceConfig};
use objc2::rc::Retained;
use objc2_ui_kit::UIView;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, UiKitWindowHandle,
    WindowHandle,
};

use super::{convert::Contacts, native::spawn, platform::IosDisplay, text::TextState};

thread_local! {
    /// The one window, reached by the shell's callbacks in `ffi.rs`.
    static WINDOW: OnceCell<Rc<WindowState>> = const { OnceCell::new() };
}

pub(super) fn window() -> Option<Rc<WindowState>> {
    WINDOW.with(|window| window.get().cloned())
}

#[derive(Default)]
struct Callbacks {
    request_frame: Option<Box<dyn FnMut(RequestFrameOptions)>>,
    resize: Option<Box<dyn FnMut(Size<Pixels>, f32)>>,
    active_status_change: Option<Box<dyn FnMut(bool)>>,
    input: Option<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>,
    insets_changed: Option<Box<dyn FnMut(WindowInsets)>>,
    appearance_changed: Option<Box<dyn FnMut()>>,
    hovered_hitboxes: Option<Box<dyn FnMut(Point<Pixels>) -> Vec<HitboxId>>>,
}

/// Fullscreen window on the scene's root `MoblView`, whose layer is a `CAMetalLayer`.
pub(super) struct WindowState {
    pub(super) view: Retained<UIView>,
    renderer: RefCell<WgpuRenderer>,
    callbacks: RefCell<Callbacks>,
    active: Cell<bool>,
    /// False while the scene is in the background, where iOS forbids GPU work.
    visible: Cell<bool>,
    /// Redraw everything on the next frame (layer contents may be stale after background).
    force_render: Cell<bool>,
    pub(super) contacts: RefCell<Contacts>,
    pub(super) modifiers: Cell<Modifiers>,
    pub(super) capslock: Cell<Capslock>,
    /// The focused element's handler; gpui takes and replaces it on every draw.
    input_handler: RefCell<Option<PlatformInputHandler>>,
    pub(super) text: RefCell<TextState>,
    insets: RefCell<WindowInsets>,
}

impl WindowState {
    /// UIKit points map 1:1 to gpui logical `Pixels`.
    pub(super) fn view_bounds(view: &UIView) -> Bounds<Pixels> {
        let rect = view.bounds();
        Bounds::new(
            Point::default(),
            size(px(rect.size.width as f32), px(rect.size.height as f32)),
        )
    }

    fn content_size(&self) -> Size<Pixels> {
        Self::view_bounds(&self.view).size
    }

    fn scale_factor(&self) -> f32 {
        self.view.contentScaleFactor() as f32
    }

    // Taken out for the call: gpui re-enters the window (e.g. `draw`) from inside callbacks.
    fn with_callback<C: ?Sized, R>(
        &self,
        select: impl Fn(&mut Callbacks) -> &mut Option<Box<C>>,
        invoke: impl FnOnce(&mut C) -> R,
    ) -> Option<R> {
        let mut callback = select(&mut self.callbacks.borrow_mut()).take()?;
        let result = invoke(&mut callback);
        select(&mut self.callbacks.borrow_mut()).get_or_insert(callback);
        Some(result)
    }

    /// Runs `f` on the focused input handler, outside gpui's own borrow of it.
    pub(super) fn with_input_handler<R>(
        &self,
        f: impl FnOnce(&mut PlatformInputHandler) -> R,
    ) -> Option<R> {
        let mut handler = self.input_handler.borrow_mut().take()?;
        let result = f(&mut handler);
        self.input_handler.borrow_mut().get_or_insert(handler);
        Some(result)
    }

    pub(super) fn set_insets(&self, insets: WindowInsets) {
        if *self.insets.borrow() == insets {
            return;
        }
        let (safe, ime) = (&insets.safe_area, &insets.ime);
        log::info!(
            "insets safe top {} left {} bottom {} right {} · ime bottom {:.1}",
            safe.top,
            safe.left,
            safe.bottom,
            safe.right,
            ime.bottom.as_f32()
        );
        *self.insets.borrow_mut() = insets.clone();
        crate::insets::INSETS.emit(insets.clone());
        self.with_callback(
            |callbacks| &mut callbacks.insets_changed,
            |callback| callback(insets),
        );
    }

    pub(super) fn hovered_hitboxes(&self, at: Point<Pixels>) -> Vec<HitboxId> {
        self.with_callback(
            |callbacks| &mut callbacks.hovered_hitboxes,
            |callback| callback(at),
        )
        .unwrap_or_default()
    }

    pub(super) fn dispatch(&self, input: PlatformInput) -> bool {
        self.with_callback(|callbacks| &mut callbacks.input, |callback| callback(input))
            .is_some_and(|result| !result.propagate || result.default_prevented)
    }

    fn request_frame(&self, options: RequestFrameOptions) {
        self.with_callback(
            |callbacks| &mut callbacks.request_frame,
            |callback| callback(options),
        );
    }

    pub(super) fn frame(&self) {
        // A failed or reconfigured surface frame must be redrawn even if gpui isn't dirty.
        let force_render = self.renderer.borrow_mut().needs_redraw() | self.force_render.take();
        self.request_frame(RequestFrameOptions {
            require_presentation: false,
            force_render,
        });
    }

    /// The view was laid out (rotation, iPad multitasking): resize the surface and redraw at
    /// the new size before the layout transaction commits, so no stretched frame shows.
    pub(super) fn resize(&self) {
        let (size, scale) = (self.content_size(), self.scale_factor());
        let device_size = size.to_device_pixels(scale);
        {
            let mut renderer = self.renderer.borrow_mut();
            if renderer.viewport_size() == device_size {
                return;
            }
            renderer.update_drawable_size(device_size);
        }
        log::info!("resize to {size:?} @{scale}x");
        self.with_callback(
            |callbacks| &mut callbacks.resize,
            |callback| callback(size, scale),
        );
        if self.visible.get() {
            self.request_frame(RequestFrameOptions {
                require_presentation: true,
                force_render: true,
            });
        } else {
            // Layout also runs in background (app switcher snapshots); draw once foregrounded.
            self.force_render.set(true);
        }
    }

    pub(super) fn appearance_changed(&self) {
        // gpui only notifies observers; unlike AppKit, nothing here invalidates the window.
        self.force_render.set(true);
        self.with_callback(
            |callbacks| &mut callbacks.appearance_changed,
            |callback| callback(),
        );
    }

    pub(super) fn lifecycle(&self, phase: AppLifecyclePhase) {
        match phase {
            AppLifecyclePhase::Active | AppLifecyclePhase::Inactive => {
                let active = phase == AppLifecyclePhase::Active;
                self.active.set(active);
                self.with_callback(
                    |callbacks| &mut callbacks.active_status_change,
                    |callback| callback(active),
                );
            }
            AppLifecyclePhase::Background => self.visible.set(false),
            AppLifecyclePhase::Foreground => {
                self.visible.set(true);
                self.force_render.set(true);
            }
        }
    }
}

pub(crate) struct IosWindow {
    state: Rc<WindowState>,
}

impl IosWindow {
    pub(crate) fn new(view: Retained<UIView>, gpu_context: GpuContext) -> anyhow::Result<Self> {
        let scale = view.contentScaleFactor() as f32;
        let config = WgpuSurfaceConfig {
            size: WindowState::view_bounds(&view).size.to_device_pixels(scale),
            transparent: false,
            preferred_present_mode: None,
        };
        // wgpu adopts the view's root CAMetalLayer as the surface.
        let renderer = WgpuRenderer::new(gpu_context, &RawView::of(&view), config, None, None)?;
        let state = Rc::new(WindowState {
            view,
            renderer: RefCell::new(renderer),
            callbacks: RefCell::default(),
            active: Cell::new(false),
            visible: Cell::new(true),
            force_render: Cell::new(false),
            contacts: RefCell::default(),
            modifiers: Cell::default(),
            capslock: Cell::default(),
            input_handler: RefCell::default(),
            text: RefCell::default(),
            insets: RefCell::default(),
        });
        WINDOW
            .with(|window| window.set(state.clone()))
            .map_err(|_| anyhow::anyhow!("iOS supports only one window"))?;
        Ok(Self { state })
    }
}

/// `Send + Sync` handle to the view, as `WgpuRenderer::new` requires; only used on the main thread.
#[derive(Clone, Debug)]
struct RawView(NonNull<c_void>);

unsafe impl Send for RawView {}
unsafe impl Sync for RawView {}

impl RawView {
    fn of(view: &UIView) -> Self {
        Self(NonNull::from(view).cast())
    }
}

impl HasWindowHandle for RawView {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        Ok(unsafe { WindowHandle::borrow_raw(UiKitWindowHandle::new(self.0).into()) })
    }
}

impl HasDisplayHandle for RawView {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::uikit())
    }
}

impl HasWindowHandle for IosWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let view = RawView::of(&self.state.view).0;
        Ok(unsafe { WindowHandle::borrow_raw(UiKitWindowHandle::new(view).into()) })
    }
}

impl HasDisplayHandle for IosWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::uikit())
    }
}

impl PlatformWindow for IosWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        WindowState::view_bounds(&self.state.view)
    }

    fn is_maximized(&self) -> bool {
        false
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Windowed(self.bounds())
    }

    fn content_size(&self) -> Size<Pixels> {
        self.state.content_size()
    }

    fn resize(&mut self, _size: Size<Pixels>) {}

    fn scale_factor(&self) -> f32 {
        self.state.scale_factor()
    }

    fn appearance(&self) -> WindowAppearance {
        super::platform::appearance()
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(Rc::new(IosDisplay))
    }

    fn mouse_position(&self) -> Point<Pixels> {
        Point::default()
    }

    fn modifiers(&self) -> Modifiers {
        self.state.modifiers.get()
    }

    fn capslock(&self) -> Capslock {
        self.state.capslock.get()
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        *self.state.input_handler.borrow_mut() = Some(input_handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.state.input_handler.borrow_mut().take()
    }

    // The shell applies these on its next display-link tick (`mobl_text_sync`): UIKit
    // re-enters UITextInput synchronously, and gpui can't serve that from inside a draw.
    fn set_text_input_configuration(&mut self, configuration: TextInputConfiguration) {
        self.state.text.borrow_mut().configuration = Some(configuration);
    }

    fn text_input_state_changed(&self, change: TextInputStateChange) {
        let mut text = self.state.text.borrow_mut();
        match change {
            TextInputStateChange::FocusGained | TextInputStateChange::FocusLost => {
                text.focused = change == TextInputStateChange::FocusGained;
                text.focus_changed = true;
            }
            TextInputStateChange::SelectionChanged | TextInputStateChange::ContentChanged => {
                text.drew = true;
            }
        }
    }

    fn insets(&self) -> WindowInsets {
        self.state.insets.borrow().clone()
    }

    fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>) {
        self.state.callbacks.borrow_mut().insets_changed = Some(callback);
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        msg: &str,
        detail: Option<&str>,
        answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        let (tx, rx) = oneshot::channel();
        let buttons: Vec<_> = answers.iter().map(PromptButton::label).collect();
        let args = serde_json::json!({ "title": msg, "detail": detail, "buttons": buttons });
        spawn(async move {
            // On error `tx` drops and the receiver reports it as cancelled.
            match crate::bridge::call("system.alert", args).await {
                Ok(index) => drop(tx.send(index)),
                Err(error) => log::warn!("alert: {error}"),
            }
        })
        .detach();
        Some(rx)
    }

    fn activate(&self, _token: Option<&str>) -> bool {
        false
    }

    fn is_active(&self) -> bool {
        self.state.active.get()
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
        false
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.state.callbacks.borrow_mut().request_frame = Some(callback);
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.state.callbacks.borrow_mut().input = Some(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.state.callbacks.borrow_mut().active_status_change = Some(callback);
    }

    fn on_hover_status_change(&self, _callback: Box<dyn FnMut(bool)>) {}

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.state.callbacks.borrow_mut().resize = Some(callback);
    }

    fn on_moved(&self, _callback: Box<dyn FnMut()>) {}

    fn on_should_close(&self, _callback: Box<dyn FnMut() -> bool>) {}

    fn on_hit_test_window_control(
        &self,
        _callback: Box<dyn FnMut() -> Option<WindowControlArea>>,
    ) {
    }

    fn on_hovered_hitboxes(&self, callback: Box<dyn FnMut(Point<Pixels>) -> Vec<HitboxId>>) {
        self.state.callbacks.borrow_mut().hovered_hitboxes = Some(callback);
    }

    fn on_close(&self, _callback: Box<dyn FnOnce()>) {}

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.state.callbacks.borrow_mut().appearance_changed = Some(callback);
    }

    fn draw(&self, scene: &Scene) {
        self.state.renderer.borrow_mut().draw(scene);
        // gpui may have changed the focused text or selection on its own; `text_sync` checks.
        self.state.text.borrow_mut().drew = true;
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.state.renderer.borrow().sprite_atlas().clone()
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        Some(self.state.renderer.borrow().gpu_specs())
    }

    fn gpu_context_info(&self) -> Option<Box<dyn std::any::Any>> {
        self.state
            .renderer
            .borrow()
            .gpu_context_info()
            .map(|context| Box::new(context) as Box<dyn std::any::Any>)
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {}
}
