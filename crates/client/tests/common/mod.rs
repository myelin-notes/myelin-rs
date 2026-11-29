#![allow(dead_code)]
use gpui::{AnyWindowHandle, HeadlessAppContext, Render, Window, accesskit, App, Entity, px, size};
use std::{path::PathBuf, sync::Arc, time::Instant};

pub const SIZES: [(u32, u32); 4] = [(390, 844), (820, 1180), (1180, 820), (1440, 900)];

#[derive(Debug, Clone)]
pub struct Node {
    pub id: Option<String>,
    pub role: String,
    pub label: Option<String>,
    pub bounds: Option<gpui::Bounds<gpui::Pixels>>,
}

pub struct Harness {
    pub cx: HeadlessAppContext,
    pub window: AnyWindowHandle,
}

impl Harness {
    // ponytail: the live app's frame ring (gpui::recent_frame_times) is only fed by a platform frame loop, so tests time `frame()` themselves.
    pub fn open<V: Render + 'static>(width: u32, height: u32, build: impl FnOnce(&mut Window, &mut App) -> Entity<V>) -> Self {
        Self::open_with(width, height, |_| {}, build)
    }

    pub fn open_with<V: Render + 'static>(width: u32, height: u32, setup: impl FnOnce(&mut App), build: impl FnOnce(&mut Window, &mut App) -> Entity<V>) -> Self {
        let text_system = gpui_platform::current_platform(true).text_system();
        let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(ui::Assets), gpui_platform::current_headless_renderer);
        cx.update(|cx| {
            ui::init(cx);
            setup(cx);
        });
        let window = cx.open_window(size(px(width as f32), px(height as f32)), build).expect("open window").into();
        cx.update_window(window, |_, window, _| window.set_a11y_forced(true)).expect("window");
        let mut harness = Self { cx, window };
        harness.frame();
        harness.frame();
        harness
    }

    pub fn frame(&mut self) -> std::time::Duration {
        self.cx.run_until_parked();
        let start = Instant::now();
        self.cx.update_window(self.window, |_, window, cx| { window.draw(cx).clear(cx); window.present_if_needed(); }).expect("window");
        start.elapsed()
    }

    pub fn tree(&mut self) -> Vec<Node> {
        self.cx
            .update_window(self.window, |_, window, _| {
                let Some(tree) = window.a11y_tree() else { return vec![] };
                tree.nodes
                    .iter()
                    .map(|(nid, n)| Node {
                        id: n.author_id().map(str::to_owned),
                        role: format!("{:?}", n.role()),
                        label: n.label().map(str::to_owned),
                        bounds: window.a11y_node_bounds(*nid),
                    })
                    .collect()
            })
            .expect("window")
    }

    pub fn find(&mut self, id: &str) -> Option<Node> {
        self.tree().into_iter().find(|n| n.id.as_deref() == Some(id))
    }

    pub fn click(&mut self, id: &str) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                let node = window
                    .a11y_tree()
                    .and_then(|t| t.nodes.iter().find(|(_, n)| n.author_id() == Some(id)).map(|(nid, _)| *nid))
                    .unwrap_or_else(|| panic!("no node with id `{id}`"));
                window.perform_a11y_action(node, accesskit::Action::Click, None, cx);
            })
            .expect("window");
        self.frame();
        self.frame();
    }

    pub fn screenshot(&mut self, name: &str, width: u32, height: u32) -> PathBuf {
        let image = self.cx.capture_screenshot(self.window).expect("screenshot");
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-shots");
        std::fs::create_dir_all(&dir).expect("create ui-shots");
        let path = dir.join(format!("{name}-{width}x{height}.png"));
        image.save(&path).expect("write png");
        path
    }
}

pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() as f64 * p).ceil() as usize).saturating_sub(1)]
}
