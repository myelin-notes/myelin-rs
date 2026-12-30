use std::{path::PathBuf, sync::Arc, time::Instant};

use gpui::{
    AnyWindowHandle, App, Bounds, Entity, HeadlessAppContext, Pixels, Render, Window,
    accesskit, px, size,
};

pub use gpui::accesskit::Role;

#[derive(Clone, Debug)]
pub struct Node {
    pub id: Option<String>,
    pub role: Role,
    pub label: Option<String>,
    pub value: Option<f64>,
    pub selected: Option<bool>,
    pub disabled: bool,
    pub hidden: bool,
    pub bounds: Option<Bounds<Pixels>>,
}

impl Node {
    fn line(&self) -> String {
        let b = self.bounds.map(|b| {
            format!(
                "{:.0},{:.0} {:.0}x{:.0}",
                b.origin.x.as_f32(),
                b.origin.y.as_f32(),
                b.size.width.as_f32(),
                b.size.height.as_f32()
            )
        });
        format!(
            "{:?} id={:?} label={:?} value={:?} @ {}",
            self.role,
            self.id,
            self.label,
            self.value,
            b.unwrap_or_default()
        )
    }
}

struct Icons;

impl gpui::AssetSource for Icons {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        Ok(crate::hud::ALL
            .iter()
            .chain(crate::i18n::CATALOGS)
            .find(|(p, _)| *p == path)
            .map(|(_, svg)| std::borrow::Cow::Borrowed(svg.as_bytes())))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<gpui::SharedString>> {
        Ok(crate::hud::ALL
            .iter()
            .chain(crate::i18n::CATALOGS)
            .map(|(p, _)| (*p).into())
            .collect())
    }
}

/// Drives a view through its accessibility tree in a headless window, so a test needs no screen or screenshot to click, read and measure controls.
pub struct Harness {
    pub cx: HeadlessAppContext,
    pub window: AnyWindowHandle,
}

impl Harness {
    /// macOS creates its platform on the main thread only, so a test binary using this needs `harness = false`.
    pub fn open<V: Render + 'static>(
        width: f32,
        height: f32,
        setup: impl FnOnce(&mut App),
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
    ) -> Self {
        let text_system = gpui_platform::current_platform(true).text_system();
        let mut cx = HeadlessAppContext::with_platform(
            text_system,
            Arc::new(Icons),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            crate::Theme::install(cx);
            crate::i18n::set_locale(cx, "en");
            setup(cx);
        });
        let window = cx
            .open_window(size(px(width), px(height)), build)
            .expect("open window")
            .into();
        cx.update_window(window, |_, window, _| window.set_a11y_forced(true))
            .expect("window");
        let mut h = Self { cx, window };
        h.frame();
        h.frame();
        h
    }

    pub fn frame(&mut self) -> std::time::Duration {
        self.cx.run_until_parked();
        let start = Instant::now();
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.draw(cx).clear(cx);
            })
            .expect("window");
        start.elapsed()
    }

    /// Moves the clock on, delivers pending next-frame callbacks and draws; returns how many ran, so 0 means nothing is animating.
    pub fn advance(&mut self, d: std::time::Duration) -> usize {
        self.cx.advance_clock(d);
        let ran = self
            .cx
            .update_window(self.window, |_, window, cx| window.simulate_next_frame(cx))
            .expect("window");
        self.frame();
        ran
    }

    pub fn tree(&mut self) -> Vec<Node> {
        self.cx
            .update_window(self.window, |_, window, _| {
                let Some(tree) = window.a11y_tree() else {
                    return vec![];
                };
                tree.nodes
                    .iter()
                    .map(|(nid, n)| Node {
                        id: n.author_id().map(str::to_owned),
                        role: n.role(),
                        label: n.label().map(str::to_owned),
                        value: n.numeric_value(),
                        selected: n.is_selected(),
                        disabled: n.is_disabled(),
                        hidden: n.is_hidden(),
                        bounds: window.a11y_node_bounds(*nid),
                    })
                    .collect()
            })
            .expect("window")
    }

    pub fn find(&mut self, id: &str) -> Option<Node> {
        self.tree()
            .into_iter()
            .find(|n| n.id.as_deref() == Some(id))
    }

    /// The one node with this id; a miss prints the ids that contain it, not the whole tree.
    pub fn get(&mut self, id: &str) -> Node {
        let tree = self.tree();
        tree.iter()
            .find(|n| n.id.as_deref() == Some(id))
            .cloned()
            .unwrap_or_else(|| {
                let near: Vec<_> = tree
                    .iter()
                    .filter(|n| {
                        n.id.as_deref()
                            .is_some_and(|i| i.contains(id) || id.contains(i))
                            || n.label.as_deref().is_some_and(|l| l.contains(id))
                    })
                    .map(Node::line)
                    .collect();
                panic!(
                    "no node with id `{id}`; {} nodes in tree, similar: {near:#?}",
                    tree.len()
                )
            })
    }

    pub fn ids(&mut self, prefix: &str) -> Vec<String> {
        self.tree()
            .into_iter()
            .filter_map(|n| n.id)
            .filter(|i| i.starts_with(prefix))
            .collect()
    }

    pub fn click(&mut self, id: &str) {
        self.act(id, accesskit::Action::Click, None);
    }

    pub fn send(&mut self, event: gpui::PlatformInput) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .expect("window");
        self.frame();
    }

    pub fn mouse_down(&mut self, button: gpui::MouseButton, at: gpui::Point<gpui::Pixels>) {
        self.send(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            button,
            position: at,
            click_count: 1,
            ..Default::default()
        }));
    }

    pub fn mouse_up(&mut self, button: gpui::MouseButton, at: gpui::Point<gpui::Pixels>) {
        self.send(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            button,
            position: at,
            click_count: 1,
            ..Default::default()
        }));
    }

    /// Moves a mouse whose left button is held from `from` to `to`, then lets go.
    pub fn drag(&mut self, from: gpui::Point<gpui::Pixels>, to: gpui::Point<gpui::Pixels>) {
        self.mouse_down(gpui::MouseButton::Left, from);
        self.send(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
            position: to,
            pressed_button: Some(gpui::MouseButton::Left),
            ..Default::default()
        }));
        self.mouse_up(gpui::MouseButton::Left, to);
    }

    /// A real left mouse press and release at `at`, so bubbling and hitboxes apply.
    pub fn mouse_click(&mut self, at: gpui::Point<gpui::Pixels>) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                let modifiers = gpui::Modifiers::default();
                window.dispatch_event(
                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        button: gpui::MouseButton::Left,
                        position: at,
                        modifiers,
                        click_count: 1,
                        first_mouse: false,
                    }),
                    cx,
                );
                window.dispatch_event(
                    gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                        button: gpui::MouseButton::Left,
                        position: at,
                        modifiers,
                        click_count: 1,
                    }),
                    cx,
                );
            })
            .expect("window");
        self.frame();
    }

    pub fn hover(&mut self, id: &str) {
        let at = self.get(id).bounds.expect("node has bounds").center();
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position: at,
                        pressed_button: None,
                        modifiers: gpui::Modifiers::default(),
                    }),
                    cx,
                );
            })
            .expect("window");
        self.frame();
        self.frame();
    }

    /// The id of the control that has keyboard focus.
    pub fn focused(&mut self) -> Option<String> {
        self.cx
            .update_window(self.window, |_, window, _| {
                let tree = window.a11y_tree()?;
                tree.nodes
                    .iter()
                    .find(|(nid, _)| *nid == tree.focus)
                    .and_then(|(_, n)| n.author_id().map(str::to_owned))
            })
            .expect("window")
    }

    pub fn has_focus(&mut self, handle: &gpui::FocusHandle) -> bool {
        self.cx
            .update_window(self.window, |_, window, _| handle.is_focused(window))
            .expect("window")
    }

    pub fn focus(&mut self, id: &str) {
        self.act(id, accesskit::Action::Focus, None);
    }

    /// Presses and releases a key, such as `tab`, `shift-tab`, `down` or `space`.
    pub fn press(&mut self, keys: &str) {
        let keystroke = gpui::Keystroke::parse(keys).expect("keystroke");
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_keystroke(keystroke.clone(), cx);
                window.dispatch_event(
                    gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                    cx,
                );
            })
            .expect("window");
        self.frame();
        self.frame();
    }

    /// Answers the oldest open file dialog with `paths`.
    pub fn choose_paths(&mut self, paths: Vec<std::path::PathBuf>) {
        self.cx.simulate_path_prompt_response(|_| Some(paths));
        self.frame();
        self.frame();
    }

    pub fn set_value(&mut self, id: &str, value: f64) {
        self.act(
            id,
            accesskit::Action::SetValue,
            Some(accesskit::ActionData::NumericValue(value)),
        );
    }

    fn act(
        &mut self,
        id: &str,
        action: accesskit::Action,
        data: Option<accesskit::ActionData>,
    ) {
        self.get(id);
        self.cx
            .update_window(self.window, |_, window, cx| {
                let node = window
                    .a11y_tree()
                    .and_then(|t| {
                        t.nodes
                            .iter()
                            .find(|(_, n)| n.author_id() == Some(id))
                            .map(|(nid, _)| *nid)
                    })
                    .expect("checked by get");
                window.perform_a11y_action(node, action, data, cx);
            })
            .expect("window");
        self.frame();
        self.frame();
    }

    /// Fails when `region` (logical px) of the window differs from `tests/goldens/<name>.png`; `UPDATE_GOLDENS=1` rewrites it.
    pub fn golden(&mut self, dir: &str, name: &str, region: Bounds<Pixels>) {
        let shot = self.cx.capture_screenshot(self.window).expect("screenshot");
        let view = self
            .cx
            .update_window(self.window, |_, window, _| window.viewport_size())
            .expect("window");
        let k = shot.width() as f32 / view.width.as_f32();
        let rect = |v: f32| (v * k).round() as u32;
        let shot = image::imageops::crop_imm(
            &shot,
            rect(region.origin.x.as_f32()),
            rect(region.origin.y.as_f32()),
            rect(region.size.width.as_f32()),
            rect(region.size.height.as_f32()),
        )
        .to_image();
        let path = PathBuf::from(dir)
            .join("tests/goldens")
            .join(format!("{name}.png"));
        if std::env::var_os("UPDATE_GOLDENS").is_some() || !path.exists() {
            std::fs::create_dir_all(path.parent().expect("dir")).expect("goldens dir");
            shot.save(&path).expect("write golden");
            return;
        }
        let want = image::open(&path).expect("read golden").to_rgba8();
        assert_eq!(
            want.dimensions(),
            shot.dimensions(),
            "golden `{name}` changed size"
        );
        let bad = want
            .pixels()
            .zip(shot.pixels())
            .filter(|(a, b)| a.0.iter().zip(b.0).any(|(x, y)| x.abs_diff(y) > 2))
            .count();
        if bad > want.pixels().len() / 2000 {
            shot.save(path.with_extension("actual.png"))
                .expect("write actual");
            panic!("golden `{name}`: {bad} pixels differ, actual saved next to it");
        }
    }
}

/// Runs each case in order and exits non-zero on the first panic, for `harness = false` binaries. Arguments pick cases by part of their name.
pub fn run(cases: &[(&str, fn())]) {
    let picked: Vec<_> = std::env::args().skip(1).collect();
    let mut passed = 0;
    for (name, case) in cases {
        if picked.is_empty() || picked.iter().any(|p| name.contains(p.as_str())) {
            println!("test {name} ...");
            case();
            passed += 1;
        }
    }
    println!("{passed} passed");
}
