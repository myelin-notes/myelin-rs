#[cfg(target_os = "ios")]
use super::ios::Host;
#[cfg(target_os = "macos")]
use super::macos::Host;
use futures::channel::mpsc::UnboundedSender;
use gpui::Window;
use std::borrow::Cow;
use wry::{NewWindowResponse, WebView, WebViewBuilder, http::Response};
#[cfg(target_os = "windows")]
use wry::{
    Rect,
    dpi::{LogicalPosition, LogicalSize},
};

use super::{CSP, Key, Msg, parse_msg};
const PAGE: &[u8] = include_bytes!("../output_frame.html");
const ORIGINS: [&str; 2] = [
    "myelin-output://localhost/",
    "http://myelin-output.localhost/",
];

pub(super) struct View {
    view: WebView,
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    host: objc2::rc::Retained<Host>,
    html: String,
    ready: bool,
    clip: i32,
}
#[cfg(any(target_os = "macos", target_os = "ios"))]
impl Drop for View {
    fn drop(&mut self) {
        self.host.removeFromSuperview();
    }
}

#[cfg(target_os = "windows")]
fn rect(r: [i32; 4]) -> Rect {
    Rect {
        position: LogicalPosition::new(r[0] as f64, r[1] as f64).into(),
        size: LogicalSize::new(r[2].max(1) as f64, r[3].max(1) as f64).into(),
    }
}

impl View {
    pub(super) fn new(
        window: &Window,
        key: Key,
        html: &str,
        tx: UnboundedSender<(Key, Msg)>,
    ) -> Option<Self> {
        #[cfg(target_os = "linux")]
        let window = &super::linux::parent(window)?;
        let view = WebViewBuilder::new()
            .with_custom_protocol("myelin-output".into(), |_, _| {
                Response::builder()
                    .header("Content-Type", "text/html; charset=utf-8")
                    .header("Content-Security-Policy", CSP)
                    .body(Cow::Borrowed(PAGE))
                    .expect("static response is valid")
            })
            .with_url("myelin-output://localhost/")
            .with_background_color((255, 255, 255, 255))
            .with_visible(false)
            .with_navigation_handler(|url| {
                ORIGINS.iter().any(|o| url == *o) || url.starts_with("about:")
            })
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_ipc_handler(move |req| {
                if let Some(m) = parse_msg(req.body()) {
                    tx.unbounded_send((key, m)).ok();
                }
            })
            .build_as_child(window)
            .map_err(|e| log::warn!("output frame: {e}"))
            .ok()?;
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let host = Host::attach(&view)?;

        Some(Self {
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            host,
            view,
            html: html.to_owned(),
            ready: false,
            clip: 0,
        })
    }
    pub(super) fn render(&mut self) {
        let js = format!(
            "window.__render({})",
            serde_json::to_string(&self.html).unwrap_or_default()
        );
        self.ready = self.view.evaluate_script(&js).is_ok();
        self.clip = 0;
    }
    pub(super) fn hide(&self) {
        self.view.set_visible(false).ok();
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        self.host.setHidden(true);
    }
    pub(super) fn place(
        &mut self,
        layout: super::Layout<'_>,
        moved: bool,
        masked: bool,
        zoomed: bool,
        show: bool,
    ) -> bool {
        let super::Layout {
            bounds: b,
            scale: _scale,
            zoom,
            clip,
            mask: visible,
        } = layout;
        if moved {
            #[cfg(target_os = "linux")]
            if !super::linux::position(&self.view, b, _scale) {
                return false;
            }
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            self.host.position(&self.view, b);
            #[cfg(target_os = "windows")]
            if self.view.set_bounds(rect(b)).is_err() {
                return false;
            }
        }
        if masked {
            #[cfg(target_os = "linux")]
            if !super::linux::mask(&self.view, visible, _scale) {
                return false;
            }
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            self.host.mask(visible);
            #[cfg(target_os = "windows")]
            if !super::windows::mask(&self.view, visible, _scale) {
                log::warn!("could not set code output window region");
                return false;
            }
        }

        if zoomed {
            self.view.zoom(zoom as f64).ok();
        }

        if self.ready && self.clip != clip {
            self.view
                .evaluate_script(&format!("window.__clip({clip})"))
                .ok();
            self.clip = clip;
        }
        if show {
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            self.host.setHidden(false);
            return self.view.set_visible(true).is_ok();
        }
        true
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(super) fn mask_layer(layer: &objc2_quartz_core::CALayer, visible: &[[i32; 4]]) {
    use objc2_core_graphics::CGMutablePath;
    use objc2_quartz_core::CAShapeLayer;
    if visible.is_empty() {
        unsafe { layer.setMask(None) };
        return;
    }
    let bounds = layer.bounds();
    let path = CGMutablePath::new();
    for &[x, y, w, h] in visible {
        let mut rect = bounds;
        rect.origin.x = x.into();
        rect.origin.y = y.into();
        rect.size.width = w.into();
        rect.size.height = h.into();
        unsafe { CGMutablePath::add_rect(Some(&path), std::ptr::null(), rect) };
    }
    let mask = CAShapeLayer::new();
    mask.setFrame(bounds);
    mask.setPath(Some(&path));
    // Only an unparented layer can be used as a mask.
    unsafe { layer.setMask(Some(&mask)) };
}
