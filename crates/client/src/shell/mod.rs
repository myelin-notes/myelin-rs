mod home;
mod sidebar;
mod tab_bar;

use crate::{
    library::LibraryView,
    nav::{self, Screen},
    settings::SettingsView,
};
use editor::CanvasView;
use futures::StreamExt as _;
use gpui::{
    Animation, AnimationExt as _, AnyView, Context, Edges, Entity, FocusHandle, IntoElement, Pixels, Render, StyleRefinement, Window, div,
    ease_out_quint, px,
    prelude::*,
};
use sidebar::Sidebar;
use std::time::Duration;
use tab_bar::TabBar;
use ui::{Layout, OverlayHost, ResizeHandle, Theme, theme::{Fill, Surface}};

const MIN_WIDTH: Pixels = px(220.);
const MAX_WIDTH: Pixels = px(480.);
const DRAWER_WIDTH: Pixels = px(320.);

pub const MOBILE: bool = cfg!(any(target_os = "ios", target_os = "android"));
pub const MAC: bool = cfg!(target_os = "macos");
pub const WINDOWS: bool = cfg!(windows);

pub fn bar_height(th: &Theme, layout: Layout) -> Pixels {
    let sp = th.space(layout);
    if MAC || layout.touch() { sp.control } else { sp.control + sp.sm }
}

pub fn screen_from_env() -> Screen {
    match std::env::var("MYELIN_SCREEN").as_deref() {
        Ok("canvas") => Screen::Canvas,
        Ok("settings") => Screen::Settings,
        Ok("library") => Screen::Library,
        _ => Screen::Home,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Drawer {
    Closed,
    Open,
    Closing,
}

pub struct Chrome {
    pub width: Pixels,
    pub collapsed: bool,
    pub drawer: Drawer,
}

impl Chrome {
    fn resize(&mut self, delta: Pixels, cx: &mut Context<Self>) {
        self.width = (self.width + delta).clamp(MIN_WIDTH, MAX_WIDTH);
        cx.notify();
    }

    pub fn toggle(&mut self, compact: bool, cx: &mut Context<Self>) {
        if !compact {
            self.collapsed = !self.collapsed;
        } else if self.drawer == Drawer::Open {
            return self.close_drawer(cx);
        } else {
            self.drawer = Drawer::Open;
        }
        cx.notify();
    }

    pub fn close_drawer(&mut self, cx: &mut Context<Self>) {
        if self.drawer != Drawer::Open {
            return;
        }
        self.drawer = Drawer::Closing;
        cx.notify();
        let ms = Theme::get(cx).tokens.motion.base_ms;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
            this.update(cx, |c, cx| {
                if c.drawer == Drawer::Closing {
                    c.drawer = Drawer::Closed;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

pub struct Root {
    chrome: Entity<Chrome>,
    sidebar: Entity<Sidebar>,
    tab_bar: Entity<TabBar>,
    host: Entity<OverlayHost>,
    canvas: Option<Entity<CanvasView>>,
    settings: Option<Entity<SettingsView>>,
    library: Option<Entity<LibraryView>>,
    insets: Edges<Pixels>,
    last: Screen,
    drawer_focus: FocusHandle,
    drawer_seen: bool,
}

impl Root {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let chrome = cx.new(|_| Chrome { width: px(288.), collapsed: false, drawer: Drawer::Closed });
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let mut insets = mobl_adapter::insets::subscribe();
        cx.spawn(async move |this, cx| {
            while let Some(i) = insets.next().await {
                this.update(cx, |t, cx| {
                    t.insets = i.effective();
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        Self {
            sidebar: cx.new(|_| Sidebar::new()),
            tab_bar: cx.new(|cx| TabBar::new(chrome.clone(), cx)),
            chrome,
            host: OverlayHost::install(window, cx),
            canvas: None,
            settings: None,
            library: None,
            insets: Edges::default(),
            last: nav::current(cx),
            drawer_focus: cx.focus_handle(),
            drawer_seen: false,
        }
    }

    fn content(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        if screen == Screen::Home {
            self.canvas = None;
        }
        // Home on a phone is the library, as in the TS app's mobile build.
        let view: AnyView = match screen {
            Screen::Canvas => self.canvas.get_or_insert_with(|| cx.new(|cx| CanvasView::new(window, cx))).clone().into(),
            Screen::Settings => self.settings.get_or_insert_with(|| cx.new(|cx| SettingsView::new(window, cx))).clone().into(),
            Screen::Library => self.library.get_or_insert_with(|| cx.new(|cx| LibraryView::new(window, cx))).clone().into(),
            Screen::Home if MOBILE => {
                self.library.get_or_insert_with(|| cx.new(|cx| LibraryView::new(window, cx))).clone().into()
            }
            Screen::Home => return home::page(window, cx).into_any_element(),
        };
        view.cached(full()).into_any_element()
    }
}

// Canvas frames notify every ancestor; cached children keep them from rebuilding the sidebar and screens.
fn full() -> StyleRefinement {
    StyleRefinement::default().size_full()
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        Layout::update(window, cx);
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let p = &th.tokens.palette;
        let screen = nav::current(cx);
        let (width, collapsed, drawer) = {
            let c = self.chrome.read(cx);
            (c.width, c.collapsed, c.drawer)
        };

        if screen != self.last {
            self.last = screen;
            let chrome = self.chrome.clone();
            window.defer(cx, move |_, cx| chrome.update(cx, |c, cx| c.close_drawer(cx)));
        }
        let drawer_open = !MOBILE && layout.compact() && drawer != Drawer::Closed;
        if drawer == Drawer::Open && !self.drawer_seen {
            let focus = self.drawer_focus.clone();
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }
        self.drawer_seen = drawer == Drawer::Open;

        let column = !MOBILE && !layout.compact() && !collapsed;
        let content = self.content(screen, window, cx);
        let chrome = self.chrome.clone();

        let mut row = div().flex().size_full().overflow_hidden();
        if column {
            row = row
                .child(div().h_full().flex_none().w(width).child(AnyView::from(self.sidebar.clone()).cached(full())))
                .child(ResizeHandle::new("shell.sidebar.resize", "Resize sidebar", move |d, _, cx| {
                    chrome.update(cx, |c, cx| c.resize(d, cx))
                }));
        }
        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(div().w_full().h(bar_height(&th, layout)).flex_none().child(AnyView::from(self.tab_bar.clone()).cached(full())))
            .child(div().flex_1().min_h_0().bg(p.page).child(content));

        let mut root = th
            .text(div(), &th.recipes.app.text)
            .id("shell")
            .relative()
            .size_full()
            .bg(p.surface)
            .pt(self.insets.top)
            .pr(self.insets.right)
            .pb(self.insets.bottom)
            .pl(self.insets.left)
            .child(row.child(main));

        if drawer_open {
            let open = drawer == Drawer::Open;
            let ms = th.tokens.motion.base_ms;
            let w: Pixels = DRAWER_WIDTH.min(window.viewport_size().width * 0.85);
            let anim = || Animation::new(Duration::from_millis(ms)).with_easing(ease_out_quint());
            let progress = move |t: f32| if open { t } else { 1. - t };
            let close = {
                let chrome = self.chrome.clone();
                move |cx: &mut gpui::App| chrome.update(cx, |c, cx| c.close_drawer(cx))
            };
            let close_key = close.clone();
            let panel = Surface::new(Fill::Solid(p.surface), px(0.)).shadows(th.tokens.shadows.elevated.clone());
            root = root
                .child(
                    div()
                        .id("shell.drawer.scrim")
                        .absolute()
                        .inset_0()
                        .bg(p.scrim)
                        .on_click(move |_, _, cx| close(cx))
                        .with_animation(if open { "scrim-in" } else { "scrim-out" }, anim(), move |e, t| e.opacity(progress(t))),
                )
                .child(
                    Theme::surface(div(), &panel)
                        .id("shell.drawer")
                        .track_focus(&self.drawer_focus)
                        .on_key_down(move |ev, _, cx| {
                            if ev.keystroke.key == "escape" {
                                close_key(cx);
                            }
                        })
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w(w)
                        .child(AnyView::from(self.sidebar.clone()).cached(full()))
                        .with_animation(if open { "drawer-in" } else { "drawer-out" }, anim(), move |e, t| e.left(-w * (1. - progress(t)))),
                );
        }
        root.child(self.host.clone())
    }
}
