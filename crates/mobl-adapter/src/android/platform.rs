use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    thread::LocalKey,
};

use anyhow::{Result, anyhow};
use futures::channel::oneshot;
use gpui::{
    Action, AnyWindowHandle, AppLifecyclePhase, BackgroundExecutor, Bounds, ClipboardItem,
    CursorStyle, DisplayId, DummyKeyboardMapper, ForegroundExecutor, Keymap, Menu, MenuItem,
    PathPromptOptions, Pixels, Platform, PlatformDisplay, PlatformKeyboardLayout,
    PlatformKeyboardMapper, PlatformTextSystem, PlatformWindow, Point, Task, ThermalState,
    WindowAppearance, WindowParams,
};
use gpui_parley::ParleyTextSystem;
use gpui_render::SwashGlyphRasterizer;

use super::{dispatcher::AndroidDispatcher, window};

thread_local! {
    static LIFECYCLE: Cell<Option<Box<dyn FnMut(AppLifecyclePhase)>>> = const { Cell::new(None) };
    static MEMORY_WARNING: Cell<Option<Box<dyn FnMut()>>> = const { Cell::new(None) };
}

/// An Activity lifecycle callback (see `MoblActivity`).
pub(super) fn lifecycle(phase: AppLifecyclePhase) {
    log::info!("lifecycle {phase:?}");
    window::lifecycle(phase);
    call(&LIFECYCLE, |callback| callback(phase));
    crate::lifecycle::PHASES.emit(phase);
}

/// `onTrimMemory` at a warning level, or `onLowMemory`.
pub(super) fn memory_warning() {
    log::warn!("memory warning");
    call(&MEMORY_WARNING, |callback| callback());
    crate::lifecycle::MEMORY_WARNINGS.emit(());
}

// Taken out for the call, so a callback registered meanwhile wins over the old one.
fn call<C: ?Sized>(slot: &'static LocalKey<Cell<Option<Box<C>>>>, invoke: impl FnOnce(&mut C)) {
    if let Some(mut callback) = slot.take() {
        invoke(&mut callback);
        slot.set(slot.take().or(Some(callback)));
    }
}

pub(crate) struct AndroidPlatform {
    background_executor: BackgroundExecutor,
    foreground_executor: ForegroundExecutor,
    text_system: Arc<dyn PlatformTextSystem>,
    active_window: Cell<Option<AnyWindowHandle>>,
}

impl AndroidPlatform {
    /// Must be called on the UI thread, which becomes gpui's main thread.
    pub(crate) fn new() -> Self {
        let dispatcher = Arc::new(AndroidDispatcher::new());
        Self {
            background_executor: BackgroundExecutor::new(dispatcher.clone()),
            foreground_executor: ForegroundExecutor::new(dispatcher),
            text_system: Arc::new(
                ParleyTextSystem::new(SwashGlyphRasterizer::default()).with_system_fonts(),
            ),
            active_window: Cell::new(None),
        }
    }
}

fn unsupported<T>(what: &str) -> oneshot::Receiver<Result<T>> {
    let (tx, rx) = oneshot::channel();
    tx.send(Err(anyhow!("{what} is not supported on Android")))
        .ok();
    rx
}

impl Platform for AndroidPlatform {
    fn background_executor(&self) -> BackgroundExecutor {
        self.background_executor.clone()
    }

    fn foreground_executor(&self) -> ForegroundExecutor {
        self.foreground_executor.clone()
    }

    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.text_system.clone()
    }

    /// Returns at once: the Activity owns the run loop. The callback runs once the first
    /// surface has a size (see `window::surface_changed`).
    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        window::set_launch(on_finish_launching);
    }

    fn quit(&self) {}

    fn restart(&self, _binary_path: Option<PathBuf>, _arguments: Vec<std::ffi::OsString>) {}

    fn activate(&self, _ignoring_other_apps: bool) {}

    fn hide(&self) {}

    fn hide_other_apps(&self) {}

    fn unhide_other_apps(&self) {}

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        vec![Rc::new(AndroidDisplay)]
    }

    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(Rc::new(AndroidDisplay))
    }

    fn active_window(&self) -> Option<AnyWindowHandle> {
        self.active_window.get()
    }

    fn open_window(
        &self,
        handle: AnyWindowHandle,
        _options: WindowParams,
    ) -> Result<Box<dyn PlatformWindow>> {
        let window = window::AndroidWindow::new()?;
        self.active_window.set(Some(handle));
        Ok(Box::new(window))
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
        unsupported("prompt_for_paths")
    }

    fn prompt_for_new_path(
        &self,
        _directory: &Path,
        _suggested_name: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        unsupported("prompt_for_new_path")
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
        Err(anyhow!("app_path is not supported on Android"))
    }

    fn path_for_auxiliary_executable(&self, _name: &str) -> Result<PathBuf> {
        Err(anyhow!(
            "auxiliary executables are not supported on Android"
        ))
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
        Task::ready(Err(anyhow!("credentials are not supported on Android yet")))
    }

    fn read_credentials(&self, _url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        Task::ready(Ok(None))
    }

    fn delete_credentials(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        Box::new(AndroidKeyboardLayout)
    }

    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        Rc::new(DummyKeyboardMapper)
    }

    fn on_keyboard_layout_change(&self, _callback: Box<dyn FnMut()>) {}
}

struct AndroidKeyboardLayout;

impl PlatformKeyboardLayout for AndroidKeyboardLayout {
    fn id(&self) -> &str {
        "android"
    }

    fn name(&self) -> &str {
        "Android"
    }
}

/// The one display: the app's surface, in dp.
#[derive(Debug)]
pub(crate) struct AndroidDisplay;

impl PlatformDisplay for AndroidDisplay {
    fn id(&self) -> DisplayId {
        DisplayId::new(0)
    }

    fn uuid(&self) -> Result<uuid::Uuid> {
        Err(anyhow!("Android displays have no stable UUID"))
    }

    fn bounds(&self) -> Bounds<Pixels> {
        Bounds::new(Point::default(), window::logical_size())
    }
}
