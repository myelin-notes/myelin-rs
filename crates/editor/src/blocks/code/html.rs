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

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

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

    pub fn show(&mut self, _: &gpui::Window, _: Key, _: &str, _: Option<([f32; 4], f32)>, _: f32, _: &[[f32; 4]], _: &mut gpui::Context<crate::view::CanvasView>) {}

    pub fn sweep(&mut self, _: impl Fn(Key) -> bool) {}
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod frame {
    use std::{borrow::Cow, cell::{Cell, RefCell}, collections::{HashMap, HashSet, hash_map::Entry}, rc::Rc};

    use futures::{StreamExt as _, channel::mpsc::{UnboundedSender, unbounded}};
    use gpui::{Context, Task, Window};
    #[cfg(target_os = "windows")]
    use wry::{Rect, dpi::{LogicalPosition, LogicalSize}};
    use wry::{
        NewWindowResponse, WebView, WebViewBuilder,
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
        #[cfg(target_os = "macos")]
        host: objc2::rc::Retained<super::macos::Host>,
        scale: f32,
        placement: Option<([f32; 4], f32, f32)>,
        above: Vec<[f32; 4]>,
        height: f32,
        html: String,
        ready: bool,
        visible: bool,
        bounds: Option<[i32; 4]>,
        zoom: f32,
        clip: i32,
        mask: Vec<[i32; 4]>,
    }

    #[cfg(target_os = "macos")]
    impl Drop for Frame {
        fn drop(&mut self) {
            self.host.removeFromSuperview();
        }
    }

    #[cfg(target_os = "windows")]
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
            #[cfg(target_os = "macos")]
            let host = super::macos::Host::attach(&view)?;
            Some(Self {
                #[cfg(target_os = "macos")]
                host,
                view, height: INITIAL_HEIGHT, html, ready: false, visible: false,
                bounds: None, zoom: 1.0, clip: 0, scale: 1.0,
                placement: None, above: Vec::new(), mask: Vec::new(),
            })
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

        fn hide(&mut self) {
            if std::mem::take(&mut self.visible) {
                self.view.set_visible(false).ok();
                #[cfg(target_os = "macos")]
                self.host.setHidden(true);
            }
        }

        fn place(&mut self, overlays: &[gpui::Hitbox], tooltip: Option<gpui::Bounds<gpui::Pixels>>, scale: f32) {
            let Some((bounds, zoom, clip)) = self.placement else { return self.hide() };
            let b = bounds.map(|v| v.round() as i32);
            let cards = self.above.len();
            let blockers = overlays.iter().filter(|hit| hit.behavior.blocks_mouse()).map(|hit| hit.bounds.intersect(&hit.content_mask.bounds));
            for r in blockers.chain(tooltip) {
                if r.size.width > gpui::px(0.) && r.size.height > gpui::px(0.) {
                    self.above.push([r.origin.x.as_f32(), r.origin.y.as_f32(), r.size.width.as_f32(), r.size.height.as_f32()]);
                }
            }
            let mut visible = super::visible_parts(b, &self.above);
            self.above.truncate(cards);
            if visible.is_empty() { return self.hide(); }
            // An empty native mask restores unrestricted drawing and input.
            if visible == [[0, 0, b[2], b[3]]] {
                visible.clear();
            }
            let resized = self.bounds.is_none_or(|old| old[2..] != b[2..]);
            if self.bounds != Some(b) || self.scale != scale {
                #[cfg(target_os = "macos")]
                self.host.position(&self.view, b);
                #[cfg(target_os = "windows")]
                if self.view.set_bounds(rect(b)).is_err() { return self.hide(); }
                self.bounds = Some(b);
            }
            if self.mask != visible || ((resized || self.scale != scale) && !visible.is_empty()) {
                #[cfg(target_os = "macos")]
                self.host.mask(&visible);
                #[cfg(target_os = "windows")]
                if !super::windows::mask(&self.view, &visible, scale) {
                    log::warn!("could not set code output window region");
                    return self.hide();
                }
                self.mask = visible;
            }
            self.scale = scale;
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
                #[cfg(target_os = "macos")]
                self.host.setHidden(false);
                self.view.set_visible(true).ok();
            }
        }
    }

    /// One child webview per visible HTML item, created on first sight and destroyed when its item goes.
    #[derive(Default)]
    pub struct Frames {
        map: HashMap<Key, Rc<RefCell<Frame>>>,
        marker: Rc<Cell<Option<gpui::HitboxId>>>,
        shown: HashSet<Key>,
        tx: Option<UnboundedSender<(Key, Msg)>>,
        task: Option<Task<()>>,
    }

    impl Frames {
        pub fn height(&self, k: Key) -> f32 {
            self.map.get(&k).map_or(INITIAL_HEIGHT, |f| f.borrow().height)
        }

        pub fn on_msg(&mut self, k: Key, m: Msg) {
            if let Some(f) = self.map.get_mut(&k) {
                f.borrow_mut().on_msg(m);
            }
        }

        pub fn marker(&self) -> Rc<Cell<Option<gpui::HitboxId>>> {
            self.marker.clone()
        }

        /// Places the frame at window px bounds with `clip` CSS px of its top cut off (`None` when out of view), `zoom` times its CSS size.
        pub fn show(&mut self, window: &mut Window, k: Key, html: &str, placed: Option<([f32; 4], f32)>, zoom: f32, above: &[[f32; 4]], cx: &mut Context<CanvasView>) {
            let frame = match self.map.entry(k) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(_) if placed.is_none() => return,
                Entry::Vacant(entry) => {
                    let tx = self.tx.get_or_insert_with(|| {
                        let (tx, mut rx) = unbounded();
                        self.task = Some(cx.spawn(async move |this, cx| {
                            while let Some((k, m)) = rx.next().await {
                                if this.update(cx, |v, cx| {
                                    v.runs.frames.on_msg(k, m);
                                    cx.notify();
                                }).is_err() {
                                    break;
                                }
                            }
                        }));
                        tx
                    });
                    let Some(f) = Frame::new(window, k, html.to_owned(), tx.clone()) else { return };
                    let frame = Rc::new(RefCell::new(f));
                    let weak = Rc::downgrade(&frame);
                    let marker = self.marker.clone();
                    window.observe_hitboxes(move |hits, tooltip, scale| {
                        let Some(frame) = weak.upgrade() else { return false };
                        let mut frame = frame.borrow_mut();
                        if let Some(i) = hits.iter().position(|h| Some(h.id) == marker.get()) {
                            frame.place(&hits[i + 1..], tooltip, scale);
                        } else {
                            frame.hide();
                        }
                        true
                    });
                    entry.insert(frame)
                }
            };
            if placed.is_some() {
                self.shown.insert(k);
            }
            let mut frame = frame.borrow_mut();
            frame.placement = placed.map(|(b, clip)| (b, zoom, clip));
            frame.above.clear();
            frame.above.extend_from_slice(above);
        }

        /// Destroys the frames `keep` rejects and hides the ones not placed since the last sweep.
        pub fn sweep(&mut self, keep: impl Fn(Key) -> bool) {
            self.map.retain(|k, _| keep(*k));
            for (k, f) in &mut self.map {
                if !self.shown.contains(k) {
                    f.borrow_mut().placement = None;
                }
            }
            self.shown.clear();
        }
    }
}

// Native webviews sit above the canvas. Subtract higher cards in paint order, in local pixels.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn visible_parts([x, y, w, h]: [i32; 4], above: &[[f32; 4]]) -> Vec<[i32; 4]> {
    if w <= 0 || h <= 0 {
        return Vec::new();
    }
    let mut parts = vec![[0, 0, w, h]];
    for &[left, top, width, height] in above {
        let l = (left.floor() as i32).saturating_sub(x);
        let t = (top.floor() as i32).saturating_sub(y);
        let r = ((left + width).ceil() as i32).saturating_sub(x);
        let b = ((top + height).ceil() as i32).saturating_sub(y);
        if l >= w || t >= h || r <= 0 || b <= 0 {
            continue;
        }
        let mut next = Vec::new();
        for [a, c, dw, dh] in parts {
            let (right, bottom) = (a + dw, c + dh);
            let (x0, y0, x1, y1) = (a.max(l), c.max(t), right.min(r), bottom.min(b));
            if x0 >= x1 || y0 >= y1 {
                next.push([a, c, dw, dh]);
                continue;
            }
            next.extend([
                [a, c, dw, y0 - c],
                [a, y1, dw, bottom - y1],
                [a, y0, x0 - a, y1 - y0],
                [x1, y0, right - x1, y1 - y0],
            ].into_iter().filter(|p| p[2] > 0 && p[3] > 0));
        }
        parts = next;
    }
    parts
}

#[test]
fn overlapping_cards_leave_only_exposed_plot_regions() {
    let frame = [100, 200, 80, 60];
    let above = [[120., 150., 90., 90.], [110., 230., 40., 60.]];
    let parts = visible_parts(frame, &above);
    for y in 0..60 {
        for x in 0..80 {
            let count = parts.iter().filter(|&&[l, t, w, h]| x >= l && x < l + w && y >= t && y < t + h).count();
            assert_eq!(count, usize::from(!(x >= 20 && y < 40 || (10..50).contains(&x) && y >= 30)));
        }
    }
    assert!(visible_parts(frame, &[[90., 190., 100., 100.]]).is_empty());
}
