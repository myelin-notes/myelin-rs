mod canvas_style;
mod dialogs;
mod keybinds;
mod parts;
mod repository;
mod sections;

use gpui::{AnyElement, App, Bounds, Context, IntoElement, ListAlignment, ListOffset, ListState, Pixels, Render, Window, div, list, px, prelude::*};
use ui::{Button, Icon, Item, Layout, ListRow, Menu, Variant, Width, theme::Theme};


struct Meta {
    id: &'static str,
    title: &'static str,
    icon: Icon,
    desktop_only: bool,
}

const SECTIONS: [Meta; 12] = [
    Meta { id: "appearance", title: "Canvas Style", icon: Icon::Brush, desktop_only: false },
    Meta { id: "language", title: "Language", icon: Icon::Languages, desktop_only: false },
    Meta { id: "input", title: "Input", icon: Icon::Pointer, desktop_only: false },
    Meta { id: "editing", title: "Page Frame Editing", icon: Icon::PenLine, desktop_only: false },
    Meta { id: "transcription", title: "Transcription", icon: Icon::Mic, desktop_only: false },
    Meta { id: "sync", title: "Repository", icon: Icon::Cloud, desktop_only: false },
    Meta { id: "data", title: "Data", icon: Icon::HardDriveDownload, desktop_only: false },
    Meta { id: "privacy", title: "Privacy", icon: Icon::ShieldCheck, desktop_only: false },
    Meta { id: "mcp", title: "Model Context Protocol", icon: Icon::Bot, desktop_only: true },
    Meta { id: "keybinds", title: "Keybinds", icon: Icon::Keyboard, desktop_only: true },
    Meta { id: "pro", title: "Myelin Notes Pro", icon: Icon::Sparkles, desktop_only: false },
    Meta { id: "about", title: "About", icon: Icon::Info, desktop_only: false },
];

// Tailwind `lg`, where the TS rail appears.
const RAIL_FROM: f32 = 1024.;
const RAIL_WIDTH: f32 = 192.;
const FRAME_WIDTH: f32 = 1008.;
const CONTENT_WIDTH: f32 = 768.;

const MOBILE: bool = cfg!(any(target_os = "ios", target_os = "android"));

fn section(id: &str) -> AnyElement {
    match id {
        "appearance" => sections::Appearance.into_any_element(),
        "language" => sections::Language.into_any_element(),
        "input" => sections::Input.into_any_element(),
        "editing" => sections::Editing.into_any_element(),
        "transcription" => sections::Transcription.into_any_element(),
        "sync" => repository::Repository.into_any_element(),
        "data" => sections::Data.into_any_element(),
        "privacy" => sections::Privacy.into_any_element(),
        "mcp" => sections::Mcp.into_any_element(),
        "keybinds" => keybinds::Keybinds.into_any_element(),
        "pro" => sections::Pro.into_any_element(),
        _ => sections::About.into_any_element(),
    }
}

pub struct SettingsView {
    list: ListState,
    sections: Vec<&'static Meta>,
    active: usize,
}

impl SettingsView {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        let sections: Vec<_> = SECTIONS.iter().filter(|s| !(MOBILE && s.desktop_only)).collect();
        // Item 0 is the page header, item i + 1 is section i.
        let list = ListState::new(sections.len() + 1, ListAlignment::Top, px(400.));
        Self { list, sections, active: 0 }
    }

    fn spy(&mut self) {
        let view = self.list.viewport_bounds();
        let top = self.list.logical_scroll_top();
        let last = self.sections.len();
        // The last sections are shorter than the band, so at the bottom the last one wins.
        if (top.item_ix > 0 || top.offset_in_item > Pixels::ZERO) && self.list.bounds_for_item(last).is_some_and(|b| b.bottom() <= view.bottom() + px(1.)) {
            self.active = last - 1;
            return;
        }
        let (band_top, band_bottom) = (view.top() + view.size.height * 0.2, view.top() + view.size.height * 0.3);
        for i in 0..self.sections.len() {
            if let Some(b) = self.list.bounds_for_item(i + 1)
                && b.bottom() >= band_top
                && b.top() <= band_bottom
            {
                self.active = i;
                return;
            }
        }
    }

    fn header(&self, window: &mut Window, cx: &mut App, railed: bool) -> AnyElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let list = self.list.clone();
        div()
            .pt(sp.xl * 2.)
            .flex()
            .flex_col()
            .gap(sp.md)
            .child(th.text(div(), &th.recipes.text.page_title).child("Settings"))
            .when(!railed, |e| {
                let mut menu = Menu::new("settings.jump.menu");
                for (i, s) in self.sections.iter().enumerate() {
                    let list = list.clone();
                    menu = menu.item(Item::new(s.id, s.title).icon(s.icon).radio(i == self.active).on_select(move |_, _| jump(&list, i)));
                }
                e.child(menu.dropdown(
                    Button::new("settings.jump", self.sections[self.active].title).variant(Variant::Outline).icon(self.sections[self.active].icon).icon_end(Icon::ChevronDown),
                    window,
                    cx,
                ))
            })
            .into_any_element()
    }
}

fn jump(list: &ListState, section: usize) {
    list.scroll_to(ListOffset { item_ix: section + 1, offset_in_item: Pixels::ZERO });
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.spy();
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let sp = th.space(layout);
        let p = &th.tokens.palette;
        let railed = f32::from(window.viewport_size().width) >= RAIL_FROM;
        let gap = if layout.width == Width::Compact { sp.xl + sp.md } else { sp.xl * 2. };
        let last = self.sections.len();

        let content = div().flex_1().min_w_0().max_w(px(CONTENT_WIDTH)).h_full().child(
            list(
                self.list.clone(),
                cx.processor(move |this, ix: usize, window, cx| {
                    if ix == 0 {
                        return this.header(window, cx, railed);
                    }
                    let s = this.sections[ix - 1];
                    div().id(s.id).pt(gap).when(ix == last, |e| e.pb(gap)).child(section(s.id)).into_any_element()
                }),
            )
            .size_full(),
        );

        let rail = railed.then(|| {
            let list = self.list.clone();
            let wheel = self.list.clone();
            let mut nav = div().flex().flex_col().gap(sp.xs / 2.);
            for (i, s) in self.sections.iter().enumerate() {
                let list = list.clone();
                nav = nav.child(ListRow::new(format!("settings.rail.{}", s.id), s.title).icon(s.icon).selected(i == self.active).on_click(move |_, w, _| {
                    jump(&list, i);
                    w.refresh();
                }));
            }
            div()
                .id("settings.rail")
                .w(px(RAIL_WIDTH))
                .flex_none()
                .pt(sp.xl * 2.)
                .child(th.text(div(), &th.recipes.text.eyebrow).mb(sp.lg).child("Settings"))
                .child(nav)
                // The rail sits outside the list, so wheel events over it are forwarded.
                .on_scroll_wheel(move |e, w, _| {
                    wheel.scroll_by(-e.delta.pixel_delta(px(20.)).y);
                    w.refresh();
                })
        });

        div()
            .size_full()
            .bg(p.page)
            .flex()
            .justify_center()
            .px(if layout.width == Width::Compact { sp.lg } else { sp.xl * 2. })
            .child(div().size_full().max_w(px(FRAME_WIDTH)).flex().gap(sp.xl * 2.).children(rail).child(content))
    }
}
