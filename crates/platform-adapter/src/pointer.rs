/// Whether `window` is the topmost one under the mouse; `None` where the platform can't say.
/// gpui can't answer this on macOS: its window bounds are relative to each window's own screen.
#[cfg(target_os = "macos")]
pub fn over(window: &gpui::Window) -> Option<bool> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSEvent, NSView, NSWindow};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    // SAFETY: gpui keeps the view alive as long as its window.
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    let top = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(
        NSEvent::mouseLocation(),
        0,
        MainThreadMarker::new()?,
    );
    Some(view.window()?.windowNumber() == top)
}

#[cfg(target_os = "windows")]
pub fn over(window: &gpui::Window) -> Option<bool> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::POINT,
        UI::WindowsAndMessaging::{GetCursorPos, WindowFromPoint},
    };

    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    let mut at = POINT::default();
    // SAFETY: plain queries; `at` outlives the call that fills it.
    let top = unsafe {
        GetCursorPos(&mut at).ok()?;
        WindowFromPoint(at)
    };
    Some(top.0 as isize == handle.hwnd.get())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn over(_: &gpui::Window) -> Option<bool> {
    None
}
