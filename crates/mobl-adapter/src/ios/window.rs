use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr::NonNull,
    rc::Rc,
    sync::Arc,
};

use futures::channel::oneshot;
use gpui::{
    Bounds, Capslock, DevicePixels, DispatchEventResult, GpuSpecs, Modifiers, Pixels,
    PlatformAtlas, PlatformDisplay, PlatformInput, PlatformInputHandler, PlatformWindow, Point,
    PromptButton, PromptLevel, RequestFrameOptions, Scene, Size, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, px, size,
};
use gpui_wgpu::{GpuContext, WgpuRenderer, WgpuSurfaceConfig};
use objc2::rc::Retained;
use objc2_ui_kit::UIView;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, UiKitWindowHandle, WindowHandle,
};

use super::platform::IosDisplay;

thread_local! {
    /// gpui's frame callback for the one window, driven by the shell's CADisplayLink via `mobl_frame`.
    pub(super) static FRAME: Cell<Option<Box<dyn FnMut()>>> = const { Cell::new(None) };
}

/// Fullscreen window on the scene's root `MoblView`, whose layer is a `CAMetalLayer`.
pub(crate) struct IosWindow {
    view: Retained<UIView>,
    renderer: Rc<RefCell<WgpuRenderer>>,
    input_handler: Option<PlatformInputHandler>,
}

impl IosWindow {
    pub(crate) fn new(view: Retained<UIView>, gpu_context: GpuContext) -> anyhow::Result<Self> {
        let logical = Self::view_bounds(&view).size;
        let scale = view.contentScaleFactor() as f32;
        let config = WgpuSurfaceConfig {
            size: size(
                DevicePixels((logical.width.as_f32() * scale).round() as i32),
                DevicePixels((logical.height.as_f32() * scale).round() as i32),
            ),
            transparent: false,
            preferred_present_mode: None,
        };
        // wgpu adopts the view's root CAMetalLayer as the surface.
        let renderer = WgpuRenderer::new(gpu_context, &RawView::of(&view), config, None, None)?;
        Ok(Self {
            view,
            renderer: Rc::new(RefCell::new(renderer)),
            input_handler: None,
        })
    }

    /// UIKit points map 1:1 to gpui logical `Pixels`.
    pub(crate) fn view_bounds(view: &UIView) -> Bounds<Pixels> {
        let rect = view.bounds();
        Bounds::new(
            Point::default(),
            size(px(rect.size.width as f32), px(rect.size.height as f32)),
        )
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
        let view = RawView::of(&self.view).0;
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
        Self::view_bounds(&self.view)
    }

    fn is_maximized(&self) -> bool {
        false
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Windowed(self.bounds())
    }

    fn content_size(&self) -> Size<Pixels> {
        self.bounds().size
    }

    fn resize(&mut self, _size: Size<Pixels>) {}

    fn scale_factor(&self) -> f32 {
        self.view.contentScaleFactor() as f32
    }

    fn appearance(&self) -> WindowAppearance {
        WindowAppearance::Light
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(Rc::new(IosDisplay))
    }

    fn mouse_position(&self) -> Point<Pixels> {
        Point::default()
    }

    fn modifiers(&self) -> Modifiers {
        Modifiers::default()
    }

    fn capslock(&self) -> Capslock {
        Capslock::default()
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.input_handler = Some(input_handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.input_handler.take()
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        _msg: &str,
        _detail: Option<&str>,
        _answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        None
    }

    fn activate(&self, _token: Option<&str>) -> bool {
        false
    }

    // gpui throttles inactive windows; the one fullscreen window is always active for now.
    fn is_active(&self) -> bool {
        true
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

    fn on_request_frame(&self, mut callback: Box<dyn FnMut(RequestFrameOptions)>) {
        let renderer = self.renderer.clone();
        FRAME.set(Some(Box::new(move || {
            // A failed or reconfigured surface frame must be redrawn even if gpui isn't dirty.
            let force_render = renderer.borrow_mut().needs_redraw();
            callback(RequestFrameOptions {
                require_presentation: false,
                force_render,
            });
        })));
    }

    fn on_input(&self, _callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {}

    fn on_active_status_change(&self, _callback: Box<dyn FnMut(bool)>) {}

    fn on_hover_status_change(&self, _callback: Box<dyn FnMut(bool)>) {}

    fn on_resize(&self, _callback: Box<dyn FnMut(Size<Pixels>, f32)>) {}

    fn on_moved(&self, _callback: Box<dyn FnMut()>) {}

    fn on_should_close(&self, _callback: Box<dyn FnMut() -> bool>) {}

    fn on_hit_test_window_control(&self, _callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
    }

    fn on_close(&self, _callback: Box<dyn FnOnce()>) {}

    fn on_appearance_changed(&self, _callback: Box<dyn FnMut()>) {}

    fn draw(&self, scene: &Scene) {
        self.renderer.borrow_mut().draw(scene);
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.renderer.borrow().sprite_atlas().clone()
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        Some(self.renderer.borrow().gpu_specs())
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {}
}
