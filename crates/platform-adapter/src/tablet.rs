use std::sync::atomic::{AtomicBool, Ordering};

static ERASER: AtomicBool = AtomicBool::new(false);

pub fn eraser() -> bool {
    ERASER.load(Ordering::Relaxed)
}

#[cfg(target_os = "macos")]
pub fn install(_window: &gpui::Window) {
    use std::ptr::NonNull;
    use std::sync::Once;

    use block2::RcBlock;
    use objc2_app_kit::{NSEvent, NSEventMask, NSPointingDeviceType};

    static ONCE: Once = Once::new();
    // Wacom reports the eraser (tail end, or a side button mapped to "Eraser") only through tablet
    // proximity events; the contacts that follow are plain left-mouse events.
    // ponytail: a local monitor misses proximity changes made while another app is frontmost.
    ONCE.call_once(|| {
        let handler = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
            let e = unsafe { event.as_ref() };
            let eraser = e.isEnteringProximity()
                && e.pointingDeviceType() == NSPointingDeviceType::Eraser;
            ERASER.store(eraser, Ordering::Relaxed);
            event.as_ptr()
        });
        let monitor = unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(
                NSEventMask::TabletProximity,
                &handler,
            )
        };
        // The monitor lives for the app's lifetime.
        std::mem::forget(monitor);
    });
}

#[cfg(target_os = "windows")]
pub fn install(window: &gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Input::Pointer::{
        GetPointerPenInfo, GetPointerType, POINTER_PEN_INFO,
    };
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        PEN_FLAG_BARREL, PEN_FLAG_ERASER, POINTER_INPUT_TYPE, PT_PEN, WM_POINTERCAPTURECHANGED,
        WM_POINTERDOWN, WM_POINTERENTER, WM_POINTERLEAVE, WM_POINTERUP, WM_POINTERUPDATE,
    };

    unsafe extern "system" fn subclass(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        match msg {
            WM_POINTERENTER | WM_POINTERUPDATE | WM_POINTERDOWN | WM_POINTERUP => {
                let id = (wparam.0 & 0xffff) as u32;
                let mut kind = POINTER_INPUT_TYPE::default();
                if unsafe { GetPointerType(id, &mut kind) }.is_ok() && kind == PT_PEN {
                    let mut info = POINTER_PEN_INFO::default();
                    if unsafe { GetPointerPenInfo(id, &mut info) }.is_ok() {
                        let held = info.penFlags & (PEN_FLAG_ERASER | PEN_FLAG_BARREL);
                        ERASER.store(held != 0, Ordering::Relaxed);
                    }
                }
            }
            WM_POINTERLEAVE | WM_POINTERCAPTURECHANGED => {
                ERASER.store(false, Ordering::Relaxed)
            }
            _ => {}
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(h.hwnd.get() as *mut _);
    // Re-subclassing with the same proc and id only updates it, so repeat calls are harmless.
    let _ = unsafe { SetWindowSubclass(hwnd, Some(subclass), 1, 0) };
}

// ponytail: Linux tablet erasers are unsupported (gpui_linux has no tablet input); upgrade via XInput2 / the wl tablet protocol.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn install(_window: &gpui::Window) {}
