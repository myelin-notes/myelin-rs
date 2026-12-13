use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, DeleteObject, RGN_ERROR, RGN_OR, SetWindowRgn,
};
use wry::{WebView, WebViewExtWindows};

pub(super) fn mask(web: &WebView, visible: &[[i32; 4]], scale: f32) -> bool {
    let pixel = |v: i32| (v as f32 * scale).round() as i32;
    // SetWindowRgn transfers ownership to Windows only on success.
    unsafe {
        if visible.is_empty() {
            return SetWindowRgn(web.hwnd(), None, true) != 0;
        }
        let region = CreateRectRgn(0, 0, 0, 0);
        if region.is_invalid() {
            return false;
        }
        for &[x, y, w, h] in visible {
            let part = CreateRectRgn(pixel(x), pixel(y), pixel(x + w), pixel(y + h));
            if part.is_invalid() {
                let _ = DeleteObject(region.into());
                return false;
            }
            let result = CombineRgn(Some(region), Some(region), Some(part), RGN_OR);
            let _ = DeleteObject(part.into());
            if result == RGN_ERROR {
                let _ = DeleteObject(region.into());
                return false;
            }
        }
        if SetWindowRgn(web.hwnd(), Some(region), true) == 0 {
            let _ = DeleteObject(region.into());
            return false;
        }
        true
    }
}
