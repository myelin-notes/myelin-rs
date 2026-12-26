//! Rust side of the system services implemented in Swift (`ios/Sources/Mobl/Services.swift`).
//! All calls are main-thread only.

use std::{
    cell::OnceCell,
    ffi::{CStr, CString, c_char, c_void},
};

use anyhow::Result;
use gpui::{ForegroundExecutor, Task};

unsafe extern "C" {
    fn mobl_clipboard_text() -> *mut c_char;
    fn mobl_clipboard_html() -> *mut c_char;
    fn mobl_clipboard_image(length: *mut usize) -> *mut u8;
    fn mobl_clipboard_set_text(text: *const c_char);
    fn mobl_clipboard_set_image(bytes: *const u8, length: usize);
    fn mobl_open_external_url(url: *const c_char);
    fn mobl_appearance() -> i32;
    fn mobl_thermal() -> i32;
    fn mobl_supports_haptics() -> bool;
    fn mobl_haptic(style: i32);
    fn mobl_screen_size(width: *mut f64, height: *mut f64);
    fn mobl_invoke(id: u64, method: *const c_char, args: *const c_char);
    fn free(pointer: *mut c_void);
}

/// Copies a malloc'd C string from Swift and frees it.
fn take_string(pointer: *mut c_char) -> Option<String> {
    if pointer.is_null() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned();
    unsafe { free(pointer.cast()) };
    Some(text)
}

pub(super) fn clipboard_text() -> Option<String> {
    take_string(unsafe { mobl_clipboard_text() })
}

pub(super) fn clipboard_html() -> Option<String> {
    take_string(unsafe { mobl_clipboard_html() })
}

/// PNG bytes.
pub(super) fn clipboard_image() -> Option<Vec<u8>> {
    let mut length = 0;
    let bytes = unsafe { mobl_clipboard_image(&mut length) };
    if bytes.is_null() {
        return None;
    }
    let image = unsafe { std::slice::from_raw_parts(bytes, length) }.to_vec();
    unsafe { free(bytes.cast()) };
    Some(image)
}

pub(super) fn set_clipboard_text(text: &str) {
    if let Ok(text) = CString::new(text) {
        unsafe { mobl_clipboard_set_text(text.as_ptr()) };
    }
}

pub(super) fn set_clipboard_image(bytes: &[u8]) {
    unsafe { mobl_clipboard_set_image(bytes.as_ptr(), bytes.len()) };
}

pub(super) fn open_url(url: &str) {
    if let Ok(url) = CString::new(url) {
        unsafe { mobl_open_external_url(url.as_ptr()) };
    }
}

pub(super) fn is_dark() -> bool {
    unsafe { mobl_appearance() == 1 }
}

/// `ProcessInfo.ThermalState` raw value, 0 nominal ... 3 critical.
pub(super) fn thermal() -> i32 {
    unsafe { mobl_thermal() }
}

pub(super) fn supports_haptics() -> bool {
    unsafe { mobl_supports_haptics() }
}

pub(super) fn haptic(style: i32) {
    unsafe { mobl_haptic(style) };
}

pub(super) fn screen_size() -> (f64, f64) {
    let (mut width, mut height) = (0.0, 0.0);
    unsafe { mobl_screen_size(&mut width, &mut height) };
    (width, height)
}

pub(crate) fn invoke(id: u64, method: &str, args: &str) -> Result<()> {
    let (method, args) = (CString::new(method)?, CString::new(args)?);
    unsafe { mobl_invoke(id, method.as_ptr(), args.as_ptr()) };
    Ok(())
}

thread_local! {
    static FOREGROUND: OnceCell<ForegroundExecutor> = const { OnceCell::new() };
}

/// A task dies with its executor's scheduler, so every caller shares the platform's one.
pub(super) fn set_foreground_executor(executor: ForegroundExecutor) {
    FOREGROUND.with(|slot| slot.set(executor).ok());
}

/// Runs `future` (a `bridge::call`) on the main thread.
pub(super) fn spawn<T: 'static>(future: impl Future<Output = T> + 'static) -> Task<T> {
    FOREGROUND.with(|executor| executor.get().expect("platform not created").spawn(future))
}
