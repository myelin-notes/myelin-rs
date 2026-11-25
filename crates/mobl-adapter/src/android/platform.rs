use std::{
    cell::{Cell, RefCell},
    future::Future,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    thread::LocalKey,
};

use anyhow::{Result, anyhow};
use futures::channel::oneshot;
use gpui::{
    Action, AnyWindowHandle, AppLifecyclePhase, BackgroundExecutor, Bounds, ClipboardItem,
    CursorStyle, DisplayId, DummyKeyboardMapper, ForegroundExecutor, HapticFeedbackStyle, Keymap,
    Menu, MenuItem, PathPromptOptions, Pixels, Platform, PlatformDisplay, PlatformKeyboardLayout,
    PlatformKeyboardMapper, PlatformTextSystem, PlatformWindow, Point, PromptButton, Task,
    ThermalState, WindowAppearance, WindowParams,
};
use gpui_parley::ParleyTextSystem;
use gpui_render::SwashGlyphRasterizer;
use serde::Deserialize;
use serde_json::json;

use super::{convert, dispatcher::AndroidDispatcher, host, window};
use crate::bridge;

thread_local! {
    static LIFECYCLE: Cell<Option<Box<dyn FnMut(AppLifecyclePhase)>>> = const { Cell::new(None) };
    static MEMORY_WARNING: Cell<Option<Box<dyn FnMut()>>> = const { Cell::new(None) };
    static OPEN_URLS: Cell<Option<Box<dyn FnMut(Vec<String>)>>> = const { Cell::new(None) };
    static THERMAL: Cell<Option<Box<dyn FnMut()>>> = const { Cell::new(None) };
    static APPEARANCE: Cell<Option<Box<dyn FnMut()>>> = const { Cell::new(None) };
    static FOREGROUND: RefCell<Option<ForegroundExecutor>> = const { RefCell::new(None) };
}

/// A deep link from the launch or a new Intent (`MoblActivity`).
pub(super) fn open_url_received(url: String) {
    call(&OPEN_URLS, |callback| callback(vec![url]));
}

pub(super) fn thermal_changed() {
    call(&THERMAL, |callback| callback());
}

/// `Configuration.uiMode` changed.
pub(super) fn appearance_changed() {
    call(&APPEARANCE, |callback| callback());
    // gpui only updates its appearance state, in a task queued by the callback above, and apps that
    // don't observe it would keep the old colors; this task runs after that one.
    spawn(async { window::redraw() });
}

pub(super) fn set_appearance_callback(callback: Box<dyn FnMut()>) {
    APPEARANCE.set(Some(callback));
}

pub(super) fn appearance() -> WindowAppearance {
    let ui_mode = host::sync("appearance", "").and_then(|mode| mode.parse().ok());
    convert::appearance(ui_mode.unwrap_or(0))
}

/// Shows an `AlertDialog`. `None` (gpui draws its own prompt) when it has more than the three buttons a dialog holds.
pub(super) fn prompt(
    msg: &str,
    detail: Option<&str>,
    answers: &[PromptButton],
) -> Option<oneshot::Receiver<usize>> {
    if answers.len() > 3 {
        return None;
    }
    let args = json!({
        "title": msg,
        "detail": detail,
        "buttons": answers.iter().map(|answer| answer.label()).collect::<Vec<_>>(),
        "cancel": answers.iter().position(PromptButton::is_cancel),
    });
    let (tx, rx) = oneshot::channel();
    spawn(async move {
        match bridge::call::<usize>("alert.show", args).await {
            Ok(index) => drop(tx.send(index)),
            Err(error) => log::error!("alert: {error:#}"),
        }
    });
    Some(rx)
}

fn spawn(future: impl Future<Output = ()> + 'static) {
    FOREGROUND.with_borrow(|executor| {
        executor
            .as_ref()
            .expect("platform exists")
            .spawn(future)
            .detach();
    });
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

/// The family name inside assets/NotoColorEmoji.ttf (renamed from "Noto Color Emoji").
const EMOJI_FAMILY: &str = "Noto Color Emoji CBDT";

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
        let foreground_executor = ForegroundExecutor::new(dispatcher.clone());
        FOREGROUND.set(Some(foreground_executor.clone()));
        // Android's own emoji font is COLRv1, which swash can't draw. Bundle a CBDT build, renamed
        // so it doesn't merge into the system "Noto Color Emoji" family, and list it as a fallback:
        // parley tries it before the system script fallback.
        let mut text_system =
            ParleyTextSystem::new(SwashGlyphRasterizer::default()).with_system_fonts();
        if let Some(font) = host::emoji_font() {
            match text_system.add_fonts(vec![font.into()]) {
                Ok(()) => text_system = text_system.with_fallback_families([EMOJI_FAMILY]),
                Err(error) => log::error!("emoji font: {error}"),
            }
        }
        Self {
            background_executor: BackgroundExecutor::new(dispatcher),
            foreground_executor,
            text_system: Arc::new(text_system),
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
        appearance()
    }

    fn open_url(&self, url: &str) {
        host::sync("openUrl", url);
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
        if options.directories {
            return unsupported(
                "selecting folders with prompt_for_paths (use mobl_adapter::folders)",
            );
        }
        let (tx, rx) = oneshot::channel();
        spawn(async move {
            let paths = bridge::call::<Option<Vec<PathBuf>>>(
                "files.pick",
                json!({ "multiple": options.multiple }),
            )
            .await;
            tx.send(paths).ok();
        });
        rx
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
        let status = host::sync("thermal", "").and_then(|status| status.parse().ok());
        convert::thermal(status.unwrap_or(0))
    }

    fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>) {
        THERMAL.set(Some(callback));
    }

    fn supports_haptic_feedback(&self) -> bool {
        true
    }

    fn play_haptic_feedback(&self, style: HapticFeedbackStyle) {
        host::sync("haptic", convert::haptic(style));
    }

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
        host::sync("clipboardRead", "").map(ClipboardItem::new_string)
    }

    fn write_to_clipboard(&self, item: ClipboardItem) {
        // shortcut: text only, images are dropped; add a content-URI path when myelin copies images.
        if let Some(text) = item.text() {
            host::sync("clipboardWrite", &text);
        }
    }

    fn write_credentials(&self, url: &str, username: &str, password: &[u8]) -> Task<Result<()>> {
        let args = json!({ "url": url, "username": username, "password": password });
        self.foreground_executor
            .spawn(bridge::call("credentials.write", args))
    }

    fn read_credentials(&self, url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        #[derive(Deserialize)]
        struct Credentials {
            username: String,
            password: Vec<u8>,
        }
        let call = bridge::call::<Option<Credentials>>("credentials.read", json!({ "url": url }));
        self.foreground_executor
            .spawn(async move { Ok(call.await?.map(|found| (found.username, found.password))) })
    }

    fn delete_credentials(&self, url: &str) -> Task<Result<()>> {
        self.foreground_executor
            .spawn(bridge::call("credentials.delete", json!({ "url": url })))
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
        // There is only ever one display.
        Ok(uuid::Uuid::from_u128(
            0x6d6f626c_616e_6472_6f69_640000000000,
        ))
    }

    fn bounds(&self) -> Bounds<Pixels> {
        Bounds::new(Point::default(), window::logical_size())
    }
}
