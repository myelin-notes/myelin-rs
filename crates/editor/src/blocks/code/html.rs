use myelin_core::block::BlockId;

pub const INITIAL_HEIGHT: f32 = 400.0;
pub const MAX_HEIGHT: f32 = 800.0;
pub const FIT_WIDTH: f32 = 640.0;
pub const HTML_FRAMES: bool = cfg!(any(target_os = "macos", target_os = "windows"));

const MIN_HEIGHT: f32 = 24.0;
const MAX_MSG: usize = 128;

#[derive(Debug, PartialEq)]
pub enum Msg {
    Ready,
    Height(f32),
}

/// The only messages the output frame may send; the page runs untrusted output, so anything else is dropped.
pub fn parse_msg(body: &str) -> Option<Msg> {
    if body.len() > MAX_MSG {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    match v.get("type")?.as_str()? {
        "ready" => Some(Msg::Ready),
        "height" => {
            let h = v.get("height")?.as_f64().filter(|h| h.is_finite())?;
            Some(Msg::Height((h as f32).clamp(MIN_HEIGHT, MAX_HEIGHT)))
        }
        _ => None,
    }
}

pub type Key = (BlockId, u64);

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub use frame::Frames;

/// Platforms without a child webview render HTML output as its other representations.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
#[derive(Default)]
pub struct Frames;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl Frames {
    pub fn height(&self, _: Key) -> f32 {
        INITIAL_HEIGHT
    }

    pub fn on_msg(&mut self, _: Key, _: Msg) {}

    pub fn show(&mut self, _: &gpui::Window, _: Key, _: &str, _: Option<([f32; 4], f32)>, _: f32, _: &mut gpui::Context<crate::view::CanvasView>) {}

    pub fn sweep(&mut self, _: impl Fn(Key) -> bool) {}
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod frame {
    use std::borrow::Cow;

    use std::collections::{HashMap, HashSet};

    use futures::{StreamExt as _, channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded}};
    use gpui::{Context, Task, Window};
    use wry::{
        NewWindowResponse, Rect, WebView, WebViewBuilder,
        dpi::{LogicalPosition, LogicalSize},
        http::Response,
    };

    use super::{INITIAL_HEIGHT, Key, Msg, parse_msg};
    use crate::view::CanvasView;

    // Output may load chart libraries from a CDN; nothing else, and no app IPC beyond the frame's own messages.
    const CSP: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' https:; \
        style-src 'unsafe-inline' https:; img-src data: blob: https:; font-src data: https:; \
        connect-src https:; worker-src blob:";
    const PAGE: &[u8] = include_bytes!("output_frame.html");
    const ORIGINS: [&str; 2] = ["myelin-output://localhost/", "http://myelin-output.localhost/"];

    struct Frame {
        view: WebView,
        height: f32,
        html: String,
        ready: bool,
        visible: bool,
        bounds: Option<[i32; 4]>,
        zoom: f32,
        clip: i32,
    }

    fn rect(r: [i32; 4]) -> Rect {
        Rect { position: LogicalPosition::new(r[0] as f64, r[1] as f64).into(), size: LogicalSize::new(r[2].max(1) as f64, r[3].max(1) as f64).into() }
    }

    impl Frame {
        fn new(window: &Window, key: Key, html: String, tx: UnboundedSender<(Key, Msg)>) -> Option<Self> {
            let view = WebViewBuilder::new()
                .with_custom_protocol("myelin-output".into(), |_, _| {
                    Response::builder().header("Content-Type", "text/html; charset=utf-8").header("Content-Security-Policy", CSP).body(Cow::Borrowed(PAGE)).expect("static response is valid")
                })
                .with_url("myelin-output://localhost/")
                .with_background_color((255, 255, 255, 255))
                .with_visible(false)
                .with_navigation_handler(|url| ORIGINS.iter().any(|o| url == *o) || url.starts_with("about:"))
                .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
                .with_ipc_handler(move |req| {
                    if let Some(m) = parse_msg(req.body()) {
                        tx.unbounded_send((key, m)).ok();
                    }
                })
                .build_as_child(window)
                .map_err(|e| log::warn!("output frame: {e}"))
                .ok()?;
            Some(Self { view, height: INITIAL_HEIGHT, html, ready: false, visible: false, bounds: None, zoom: 1.0, clip: 0 })
        }

        fn on_msg(&mut self, m: Msg) {
            match m {
                Msg::Height(h) => self.height = h,
                Msg::Ready => {
                    let js = format!("window.__render({})", serde_json::to_string(&self.html).unwrap_or_default());
                    self.ready = self.view.evaluate_script(&js).is_ok();
                    self.clip = 0;
                }
            }
        }

        /// Shows the frame at `bounds` (window px; `None` hides it), `zoom` times its CSS size, with `clip` CSS px of its top cut off.
        fn place(&mut self, bounds: Option<[f32; 4]>, zoom: f32, clip: f32) {
            let Some(b) = bounds else {
                if std::mem::take(&mut self.visible) {
                    self.view.set_visible(false).ok();
                }
                return;
            };
            let b = b.map(|v| v.round() as i32);
            if self.bounds != Some(b) {
                self.view.set_bounds(rect(b)).ok();
                self.bounds = Some(b);
            }
            if (self.zoom - zoom).abs() > 1e-3 {
                self.view.zoom(zoom as f64).ok();
                self.zoom = zoom;
            }
            let clip = clip.round() as i32;
            if self.ready && self.clip != clip {
                self.view.evaluate_script(&format!("window.__clip({clip})")).ok();
                self.clip = clip;
            }
            if !std::mem::replace(&mut self.visible, true) {
                self.view.set_visible(true).ok();
            }
        }
    }

    /// One child webview per visible HTML item, created on first sight and destroyed when its item goes.
    // ponytail: a native view always paints above gpui, so menus, toolbars and other cards overlapping a frame are hidden behind it; hide frames under overlays if that proves common.
    #[derive(Default)]
    pub struct Frames {
        map: HashMap<Key, Frame>,
        shown: HashSet<Key>,
        tx: Option<UnboundedSender<(Key, Msg)>>,
        task: Option<Task<()>>,
    }

    impl Frames {
        pub fn height(&self, k: Key) -> f32 {
            self.map.get(&k).map_or(INITIAL_HEIGHT, |f| f.height)
        }

        pub fn on_msg(&mut self, k: Key, m: Msg) {
            if let Some(f) = self.map.get_mut(&k) {
                f.on_msg(m);
            }
        }

        /// Places the frame at window px bounds with `clip` CSS px of its top cut off (`None` when out of view), `zoom` times its CSS size.
        pub fn show(&mut self, window: &Window, k: Key, html: &str, placed: Option<([f32; 4], f32)>, zoom: f32, cx: &mut Context<CanvasView>) {
            if placed.is_none() && !self.map.contains_key(&k) {
                return;
            }
            if !self.map.contains_key(&k) {
                let tx = self.tx.get_or_insert_with(|| {
                    let (tx, rx): (_, UnboundedReceiver<(Key, Msg)>) = unbounded();
                    self.task = Some(cx.spawn(async move |this, cx| {
                        let mut rx = rx;
                        while let Some((k, m)) = rx.next().await {
                            if this.update(cx, |v, cx| (v.runs.frames.on_msg(k, m), cx.notify())).is_err() {
                                break;
                            }
                        }
                    }));
                    tx
                });
                let Some(f) = Frame::new(window, k, html.to_owned(), tx.clone()) else { return };
                self.map.insert(k, f);
            }
            if placed.is_some() {
                self.shown.insert(k);
            }
            let (bounds, clip) = placed.map_or((None, 0.0), |(b, c)| (Some(b), c));
            self.map.get_mut(&k).expect("just inserted").place(bounds, zoom, clip);
        }

        /// Destroys the frames `keep` rejects and hides the ones not placed since the last sweep.
        pub fn sweep(&mut self, keep: impl Fn(Key) -> bool) {
            self.map.retain(|k, _| keep(*k));
            for (k, f) in &mut self.map {
                if !self.shown.contains(k) {
                    f.place(None, 1.0, 0.0);
                }
            }
            self.shown.clear();
        }
    }
}
