use std::{
    cell::{Cell, OnceCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use anyhow::{Result, anyhow};
use futures::channel::oneshot;
use gpui::{
    Action, AnyWindowHandle, AppLifecyclePhase, BackgroundExecutor, Bounds, ClipboardEntry,
    ClipboardItem, ClipboardString, CursorStyle, DisplayId, DummyKeyboardMapper,
    ForegroundExecutor, HapticFeedbackStyle, Image, ImageFormat, Keymap, Menu, MenuItem,
    PathPromptOptions, Pixels, Platform, PlatformDisplay, PlatformKeyboardLayout,
    PlatformKeyboardMapper, PlatformTextSystem, PlatformWindow, Point, Task, ThermalState,
    WindowAppearance, WindowParams, px, size,
};
use gpui_parley::ParleyTextSystem;
use gpui_render::SwashGlyphRasterizer;
use gpui_wgpu::GpuContext;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_foundation::ns_string;
use objc2_ui_kit::{UIApplication, UIView};

use serde::Deserialize;
use serde_json::json;

use crate::bridge;

#[derive(Deserialize)]
struct Credential {
    user: String,
    password: Vec<u8>,
}

use super::{dispatcher::IosDispatcher, native, window::IosWindow};

thread_local! {
    /// gpui's launch callback, parked by `run` until the shell calls `mobl_start`.
    pub(super) static LAUNCH: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
    /// The scene's root `MoblView` (CAMetalLayer-backed), set once by `mobl_start`.
    pub(super) static ROOT_VIEW: OnceCell<Retained<UIView>> = const { OnceCell::new() };
    pub(super) static LIFECYCLE: Cell<Option<Box<dyn FnMut(AppLifecyclePhase)>>> =
        const { Cell::new(None) };
    pub(super) static MEMORY_WARNING: Cell<Option<Box<dyn FnMut()>>> = const { Cell::new(None) };
    pub(super) static OPEN_URLS: Cell<Option<Box<dyn FnMut(Vec<String>)>>> = const { Cell::new(None) };
    pub(super) static THERMAL: Cell<Option<Box<dyn FnMut()>>> = const { Cell::new(None) };
}

pub(crate) struct IosPlatform {
    background_executor: BackgroundExecutor,
    foreground_executor: ForegroundExecutor,
    text_system: Arc<dyn PlatformTextSystem>,
    gpu_context: GpuContext,
}

impl IosPlatform {
    pub(crate) fn new() -> Self {
        let dispatcher = Arc::new(IosDispatcher);
        let foreground_executor = ForegroundExecutor::new(dispatcher.clone());
        native::set_foreground_executor(foreground_executor.clone());
        Self {
            background_executor: BackgroundExecutor::new(dispatcher),
            foreground_executor,
            text_system: Arc::new(
                ParleyTextSystem::new(SwashGlyphRasterizer::default())
                    .with_system_fallback_family(".AppleSystemUIFont")
                    .with_fallback_families([".AppleSystemUIFont", "Helvetica", "Arial"])
                    .with_system_fonts(),
            ),
            gpu_context: GpuContext::default(),
        }
    }
}

fn root_view() -> Option<Retained<UIView>> {
    ROOT_VIEW.with(|view| view.get().cloned())
}

pub(super) fn appearance() -> WindowAppearance {
    if native::is_dark() {
        WindowAppearance::Dark
    } else {
        WindowAppearance::Light
    }
}

#[derive(Debug)]
pub(super) struct IosDisplay;

impl PlatformDisplay for IosDisplay {
    fn id(&self) -> DisplayId {
        DisplayId::new(1)
    }

    fn uuid(&self) -> Result<uuid::Uuid> {
        Ok(uuid::Uuid::from_u128(1)) // the one built-in screen
    }

    fn bounds(&self) -> Bounds<Pixels> {
        let (width, height) = native::screen_size();
        Bounds::new(Point::default(), size(px(width as f32), px(height as f32)))
    }
}

struct IosKeyboardLayout;

impl PlatformKeyboardLayout for IosKeyboardLayout {
    fn id(&self) -> &str {
        "us"
    }

    fn name(&self) -> &str {
        "US"
    }
}

impl Platform for IosPlatform {
    fn background_executor(&self) -> BackgroundExecutor {
        self.background_executor.clone()
    }

    fn foreground_executor(&self) -> ForegroundExecutor {
        self.foreground_executor.clone()
    }

    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.text_system.clone()
    }

    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        LAUNCH.set(Some(on_finish_launching));
        let mtm = MainThreadMarker::new().expect("mobl_main must run on the main thread");
        // Never returns. `MoblAppDelegate` is the Swift class in the Mobl package.
        UIApplication::main(None, Some(ns_string!("MoblAppDelegate")), mtm);
    }

    fn quit(&self) {}

    fn restart(&self, _binary_path: Option<PathBuf>, _arguments: Vec<std::ffi::OsString>) {}

    fn activate(&self, _ignoring_other_apps: bool) {}

    fn hide(&self) {}

    fn hide_other_apps(&self) {}

    fn unhide_other_apps(&self) {}

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        vec![Rc::new(IosDisplay)]
    }

    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(Rc::new(IosDisplay))
    }

    fn active_window(&self) -> Option<AnyWindowHandle> {
        None
    }

    fn open_window(
        &self,
        _handle: AnyWindowHandle,
        _options: WindowParams,
    ) -> Result<Box<dyn PlatformWindow>> {
        let view = root_view().ok_or_else(|| anyhow!("open_window before mobl_start"))?;
        Ok(Box::new(IosWindow::new(view, self.gpu_context.clone())?))
    }

    fn window_appearance(&self) -> WindowAppearance {
        appearance()
    }

    fn open_url(&self, url: &str) {
        native::open_url(url);
    }

    fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>) {
        OPEN_URLS.set(Some(callback));
    }

    fn register_url_scheme(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }

    fn prompt_for_paths(
        &self,
        options: PathPromptOptions,
    ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        let (tx, rx) = oneshot::channel();
        if options.directories {
            tx.send(Err(anyhow!(
                "directories are picked with platform_adapter::folders"
            )))
            .ok();
        } else {
            native::spawn(async move {
                let paths =
                    bridge::call("system.pickFiles", json!({ "multiple": options.multiple }));
                tx.send(paths.await).ok();
            })
            .detach();
        }
        rx
    }

    fn prompt_for_new_path(
        &self,
        _directory: &Path,
        _suggested_name: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        let (tx, rx) = oneshot::channel();
        tx.send(Err(anyhow!("prompt_for_new_path is not supported on iOS")))
            .ok();
        rx
    }

    fn can_select_mixed_files_and_dirs(&self) -> bool {
        false
    }

    fn reveal_path(&self, _path: &Path) {}

    fn open_with_system(&self, _path: &Path) {}

    fn on_quit(&self, _callback: Box<dyn FnMut() -> bool>) {}

    fn on_reopen(&self, _callback: Box<dyn FnMut()>) {}

    fn on_system_wake(&self, _callback: Box<dyn FnMut()>) {}

    fn on_app_lifecycle(&self, callback: Box<dyn FnMut(AppLifecyclePhase)>) {
        LIFECYCLE.set(Some(callback));
    }

    fn on_memory_warning(&self, callback: Box<dyn FnMut()>) {
        MEMORY_WARNING.set(Some(callback));
    }

    fn set_menus(&self, _menus: Vec<Menu>, _keymap: &Keymap) {}

    fn set_dock_menu(&self, _menu: Vec<MenuItem>, _keymap: &Keymap) {}

    fn on_app_menu_action(&self, _callback: Box<dyn FnMut(&dyn Action)>) {}

    fn on_will_open_app_menu(&self, _callback: Box<dyn FnMut()>) {}

    fn on_validate_app_menu_command(&self, _callback: Box<dyn FnMut(&dyn Action) -> bool>) {}

    fn thermal_state(&self) -> ThermalState {
        match native::thermal() {
            0 => ThermalState::Nominal,
            1 => ThermalState::Fair,
            2 => ThermalState::Serious,
            _ => ThermalState::Critical,
        }
    }

    fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>) {
        THERMAL.set(Some(callback));
    }

    fn supports_haptic_feedback(&self) -> bool {
        native::supports_haptics()
    }

    fn play_haptic_feedback(&self, style: HapticFeedbackStyle) {
        native::haptic(match style {
            HapticFeedbackStyle::Generic => 0,
            HapticFeedbackStyle::Alignment => 1,
            HapticFeedbackStyle::LevelChange => 2,
        });
    }

    fn app_path(&self) -> Result<PathBuf> {
        Err(anyhow!("app_path is not available on iOS"))
    }

    fn path_for_auxiliary_executable(&self, _name: &str) -> Result<PathBuf> {
        Err(anyhow!("auxiliary executables are not available on iOS"))
    }

    fn set_cursor_style(&self, _style: CursorStyle) {}

    fn hide_cursor_until_mouse_moves(&self) {}

    fn is_cursor_visible(&self) -> bool {
        false
    }

    fn should_auto_hide_scrollbars(&self) -> bool {
        true
    }

    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        let mut entries = Vec::new();
        let (text, html) = (native::clipboard_text(), native::clipboard_html());
        if text.is_some() || html.is_some() {
            entries.push(ClipboardEntry::String(ClipboardString {
                html,
                ..ClipboardString::new(text.unwrap_or_default())
            }));
        }
        if let Some(png) = native::clipboard_image() {
            entries.push(ClipboardEntry::Image(Image::from_bytes(
                ImageFormat::Png,
                png,
            )));
        }
        (!entries.is_empty()).then_some(ClipboardItem { entries })
    }

    // UIPasteboard's `string` and `image` are alternatives, so text wins over an image.
    fn write_to_clipboard(&self, item: ClipboardItem) {
        if let Some(text) = item.text() {
            native::set_clipboard_text(&text);
        } else if let Some(ClipboardEntry::Image(image)) = item
            .entries
            .iter()
            .find(|entry| matches!(entry, ClipboardEntry::Image(_)))
        {
            native::set_clipboard_image(&image.bytes);
        }
    }

    fn write_credentials(
        &self,
        url: &str,
        username: &str,
        password: &[u8],
    ) -> Task<Result<()>> {
        let args = json!({ "url": url, "username": username, "password": password });
        native::spawn(bridge::call("credentials.write", args))
    }

    fn read_credentials(&self, url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        let args = json!({ "url": url });
        native::spawn(async move {
            let found: Option<Credential> = bridge::call("credentials.read", args).await?;
            Ok(found.map(|found| (found.user, found.password)))
        })
    }

    fn delete_credentials(&self, url: &str) -> Task<Result<()>> {
        native::spawn(bridge::call("credentials.delete", json!({ "url": url })))
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        Box::new(IosKeyboardLayout)
    }

    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        Rc::new(DummyKeyboardMapper)
    }

    fn on_keyboard_layout_change(&self, _callback: Box<dyn FnMut()>) {}
}
