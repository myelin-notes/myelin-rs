use super::{Chrome, Drawer, MAC, MOBILE, WINDOWS, bar_height};
use crate::{
    nav::{self, Screen},
    palette, sample,
};
use gpui::{
    Context, Entity, FontWeight, IntoElement, MouseButton, Pixels, Render, Window, WindowControlArea, div, px, prelude::*,
};
use ui::{
    IconButton, Icon, Item, Layout, Menu, Size, TabItem, Theme, WindowControl,
    theme::{Family, TextStyle},
};

const TRAFFIC_LIGHT_INSET: Pixels = px(78.);

pub struct TabBar {
    chrome: Entity<Chrome>,
    active: usize,
    menu: Menu,
}

impl TabBar {
    pub fn new(chrome: Entity<Chrome>, cx: &mut Context<Self>) -> Self {
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let menu = Menu::new("shell.tabbar.tab-menu")
            .item(Item::new("close", "Close").icon(Icon::X))
            .item(Item::new("split-right", "Split Right").icon(Icon::Columns2))
            .item(Item::new("split-down", "Split Down").icon(Icon::Rows2));
        Self { chrome, active: 0, menu }
    }
}

impl Render for TabBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let sp = th.space(layout);
        let p = &th.tokens.palette;
        let screen = nav::current(cx);
        let compact = layout.compact();
        let (collapsed, drawer) = {
            let c = self.chrome.read(cx);
            (c.collapsed, c.drawer)
        };
        let shown = if compact { drawer == Drawer::Open } else { !collapsed };
        let phone = MOBILE && compact;
        let inset = MAC && (collapsed || compact);

        let lead = if MOBILE {
            IconButton::new("shell.tabbar.library", Icon::House, "Library")
                .size(Size::Sm)
                .selected(screen == Screen::Library)
                .on_click(|_, _, cx| nav::go(Screen::Library, cx))
        } else {
            IconButton::new("shell.tabbar.sidebar", Icon::PanelLeft, if shown { "Collapse sidebar" } else { "Expand sidebar" })
                .size(Size::Sm)
                .selected(shown)
                .on_click(cx.listener(|this, _, _, cx| {
                    let compact = Layout::get(cx).compact();
                    this.chrome.update(cx, |c, cx| c.toggle(compact, cx));
                }))
        };

        let mut bar = div()
            .id("shell.tabbar")
            .flex()
            .flex_none()
            .items_stretch()
            .h(bar_height(&th, layout))
            .bg(p.surface)
            .border_b_1()
            .border_color(p.border)
            .when(inset, |e| e.pl(TRAFFIC_LIGHT_INSET))
            .child(div().flex().items_center().px(sp.sm).child(lead));
        if MOBILE {
            bar = bar.child(
                div().flex().items_center().child(
                    IconButton::new("shell.tabbar.palette", Icon::Ellipsis, "Command Palette")
                        .size(Size::Sm)
                        .on_click(|_, window, cx| palette::open(window, cx)),
                ),
            );
        }

        if phone {
            let title = sample::TABS.get(self.active).map_or("Library", |t| t.title);
            bar = bar.child(
                th.text(div(), &TextStyle::new(Family::Ui, th.tokens.text.caption, FontWeight::MEDIUM, p.fg))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .truncate()
                    .child(title),
            );
        } else {
            let mut strip = div().id("shell.tabbar.tabs").flex().items_end().gap(px(1.)).pl(sp.sm).min_w_0().overflow_x_scroll();
            for (i, tab) in sample::TABS.iter().enumerate() {
                strip = strip.child(
                    TabItem::new(tab.id, tab.title)
                        .active(screen == Screen::Canvas && i == self.active)
                        .menu(self.menu.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.active = i;
                            cx.notify();
                            nav::go(Screen::Canvas, cx);
                        })),
                );
            }
            bar = bar
                .child(strip)
                .child(div().flex().items_center().px(sp.xs).child(IconButton::new("shell.tabbar.new-tab", Icon::Plus, "New tab").size(Size::Sm)));
        }

        bar = bar.child(
            div()
                .id("shell.tabbar.drag")
                .flex_1()
                .self_stretch()
                .window_control_area(WindowControlArea::Drag)
                .when(MAC, |e| {
                    e.on_mouse_down(MouseButton::Left, |ev, window, _| {
                        if ev.click_count == 2 {
                            window.titlebar_double_click();
                        } else {
                            window.start_window_move();
                        }
                    })
                }),
        );

        if !phone {
            bar = bar.child(
                div().flex().items_center().px(sp.sm).child(
                    IconButton::new("shell.tabbar.settings", Icon::Settings, "Settings")
                        .size(Size::Sm)
                        .selected(screen == Screen::Settings)
                        .on_click(move |_, _, cx| nav::go(if screen == Screen::Settings { Screen::Canvas } else { Screen::Settings }, cx)),
                ),
            );
        }

        if WINDOWS {
            bar = bar
                .child(
                    WindowControl::new("shell.tabbar.window.minimize", "Minimize", Icon::Minus, WindowControlArea::Min)
                        .on_click(|_, window, _| window.minimize_window()),
                )
                .child(
                    WindowControl::new("shell.tabbar.window.maximize", "Maximize", Icon::Square, WindowControlArea::Max)
                        .on_click(|_, window, _| window.zoom_window()),
                )
                .child(
                    WindowControl::new("shell.tabbar.window.close", "Close", Icon::X, WindowControlArea::Close)
                        .on_click(|_, window, _| window.remove_window()),
                );
        }
        bar
    }
}
