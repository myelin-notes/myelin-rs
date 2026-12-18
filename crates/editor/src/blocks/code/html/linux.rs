use gtk::{
    cairo::{RectangleInt, Region},
    prelude::*,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle, WindowHandle, XlibWindowHandle};
use wry::{
    Rect, WebView, WebViewExtUnix,
    dpi::{PhysicalPosition, PhysicalSize},
};

pub(super) fn parent(window: &gpui::Window) -> Option<WindowHandle<'_>> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    if !gtk::is_initialized() {
        gtk::gdk::set_allowed_backends("x11");
        gtk::init()
            .inspect_err(|e| log::warn!("GTK initialization: {e}"))
            .ok()?;
    }
    match handle.as_raw() {
        RawWindowHandle::Xlib(_) => Some(handle),
        RawWindowHandle::Xcb(xcb) => {
            // XCB and Xlib refer to the same server-side XID, borrowed from the GPUI window.
            let xlib = XlibWindowHandle::new(xcb.window.get().into());
            Some(unsafe { WindowHandle::borrow_raw(xlib.into()) })
        }
        _ => None,
    }
}

pub(super) fn position(view: &WebView, [x, y, w, h]: [i32; 4], scale: f32) -> bool {
    let px = |v: i32| (v as f32 * scale).round() as i32;
    view.set_bounds(Rect {
        position: PhysicalPosition::new(px(x), px(y)).into(),
        size: PhysicalSize::new(px(w).max(1) as u32, px(h).max(1) as u32).into(),
    })
    .is_ok()
}

pub(super) fn mask(view: &WebView, visible: &[[i32; 4]], scale: f32) -> bool {
    let Some(window) = view.webview().toplevel() else {
        return false;
    };
    let ratio = scale / window.scale_factor() as f32;
    let px = |v: i32| (v as f32 * ratio).round() as i32;
    let region = (!visible.is_empty()).then(|| {
        let rects: Vec<_> = visible
            .iter()
            .map(|&[x, y, w, h]| {
                RectangleInt::new(px(x), px(y), px(x + w) - px(x), px(y + h) - px(y))
            })
            .collect();
        Region::create_rectangles(&rects)
    });
    window.shape_combine_region(region.as_ref());
    true
}
