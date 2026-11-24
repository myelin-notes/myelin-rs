use std::{
    cell::{Cell, OnceCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use anyhow::{Result, anyhow};
use futures::channel::oneshot;
use gpui::{
    Action, AnyWindowHandle, AppLifecyclePhase, BackgroundExecutor, Bounds, ClipboardItem,
    CursorStyle, DisplayId, DummyKeyboardMapper, ForegroundExecutor, Keymap, Menu, MenuItem,
    PathPromptOptions, Pixels, Platform, PlatformDisplay, PlatformKeyboardLayout,
    PlatformKeyboardMapper, PlatformTextSystem, PlatformWindow, Task, ThermalState,
    WindowAppearance, WindowParams,
};
use gpui_parley::ParleyTextSystem;
use gpui_render::SwashGlyphRasterizer;
use gpui_wgpu::GpuContext;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_foundation::ns_string;
use objc2_ui_kit::{UIApplication, UIView};

use super::{
    dispatcher::IosDispatcher,
    window::{IosWindow, WindowState},
};

thread_local! {
    /// gpui's launch callback, parked by `run` until the shell calls `mobl_start`.
    pub(super) static LAUNCH: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
    /// The scene's root `MoblView` (CAMetalLayer-backed), set once by `mobl_start`.
    pub(super) static ROOT_VIEW: OnceCell<Retained<UIView>> = const { OnceCell::new() };
    pub(super) static LIFECYCLE: Cell<Option<Box<dyn FnMut(AppLifecyclePhase)>>> =
        const { Cell::new(None) };
    pub(super) static MEMORY_WARNING: Cell<Option<Box<dyn FnMut()>>> = const { Cell::new(None) };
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
        Self {
            background_executor: BackgroundExecutor::new(dispatcher.clone()),
            foreground_executor: ForegroundExecutor::new(dispatcher),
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

/// The screen, approximated by the fullscreen root view (points, current orientation).
#[derive(Debug)]
pub(super) struct IosDisplay;

impl PlatformDisplay for IosDisplay {
    fn id(&self) -> DisplayId {
        DisplayId::new(1)
    }

    fn uuid(&self) -> Result<uuid::Uuid> {
        Err(anyhow!("display uuid is not available on iOS"))
    }

    fn bounds(&self) -> Bounds<Pixels> {
        root_view().map_or_else(Bounds::default, |view| WindowState::view_bounds(&view))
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
        WindowAppearance::Light
    }

    fn open_url(&self, _url: &str) {}

    fn on_open_urls(&self, _callback: Box<dyn FnMut(Vec<String>)>) {}

    fn register_url_scheme(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }

    fn prompt_for_paths(
        &self,
        _options: PathPromptOptions,
    ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        let (tx, rx) = oneshot::channel();
        tx.send(Err(anyhow!(
            "prompt_for_paths is not implemented on iOS yet"
        )))
        .ok();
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
        ThermalState::Nominal
    }

    fn on_thermal_state_change(&self, _callback: Box<dyn FnMut()>) {}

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
        None
    }

    fn write_to_clipboard(&self, _item: ClipboardItem) {}

    fn write_credentials(&self, _url: &str, _username: &str, _password: &[u8]) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("credentials are not implemented on iOS yet")))
    }

    fn read_credentials(&self, _url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        Task::ready(Ok(None))
    }

    fn delete_credentials(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("credentials are not implemented on iOS yet")))
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        Box::new(IosKeyboardLayout)
    }

    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        Rc::new(DummyKeyboardMapper)
    }

    fn on_keyboard_layout_change(&self, _callback: Box<dyn FnMut()>) {}
}
