mod canvas_style;
mod dialogs;
mod keybinds;
mod parts;
mod repository;
mod sections;

use gpui::{AnyElement, Bounds, Context, IntoElement, Pixels, Render, ScrollHandle, Window, canvas, div, point, px, prelude::*};
use std::{cell::Cell, rc::Rc};
use ui::{Button, Icon, Item, Layout, ListRow, Menu, Variant, Width, scroll_area, theme::Theme};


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
// scroll-mt-12 in the TS source.
const ANCHOR: f32 = 48.;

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
    scroll: ScrollHandle,
    sections: Vec<&'static Meta>,
    // Each section's window-space bounds, written during prepaint by a probe inside it.
    bounds: Rc<[Cell<Bounds<Pixels>>]>,
    active: usize,
}

impl SettingsView {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        let sections: Vec<_> = SECTIONS.iter().filter(|s| !(MOBILE && s.desktop_only)).collect();
        let bounds = sections.iter().map(|_| Cell::default()).collect();
        Self { scroll: ScrollHandle::new(), sections, bounds, active: 0 }
    }

    fn spy(&mut self) {
        let view = self.scroll.bounds();
        let (band_top, band_bottom) = (view.top() + view.size.height * 0.2, view.top() + view.size.height * 0.3);
        for (i, b) in self.bounds.iter().enumerate() {
            let b = b.get();
            if b.size.height > px(0.) && b.bottom() >= band_top && b.top() <= band_bottom {
                self.active = i;
                return;
            }
        }
    }
}

fn jump(scroll: &ScrollHandle, bounds: &Cell<Bounds<Pixels>>, window: &mut Window) {
    let b = bounds.get();
    let y = (scroll.offset().y + scroll.bounds().top() + px(ANCHOR) - b.top()).clamp(-scroll.max_offset().y, Pixels::ZERO);
    scroll.set_offset(point(Pixels::ZERO, y));
    window.refresh();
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

        let mut content = scroll_area("settings.scroll")
            .track_scroll(&self.scroll)
            .flex_1()
            .min_w_0()
            .max_w(px(CONTENT_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .gap(gap)
            .pt(sp.xl * 2.)
            .pb(sp.xl * 2.)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp.md)
                    .child(th.text(div(), &th.recipes.text.page_title).child("Settings"))
                    .when(!railed, |e| {
                        let scroll = self.scroll.clone();
                        let mut menu = Menu::new("settings.jump.menu");
                        for (i, s) in self.sections.iter().enumerate() {
                            let (scroll, bounds) = (scroll.clone(), self.bounds.clone());
                            menu = menu.item(Item::new(s.id, s.title).icon(s.icon).radio(i == self.active).on_select(move |w, _| jump(&scroll, &bounds[i], w)));
                        }
                        e.child(menu.dropdown(
                            Button::new("settings.jump", self.sections[self.active].title).variant(Variant::Outline).icon(self.sections[self.active].icon).icon_end(Icon::ChevronDown),
                            window,
                            cx,
                        ))
                    }),
            );
        for (i, s) in self.sections.iter().enumerate() {
            let probe = self.bounds.clone();
            content = content.child(
                div()
                    .id(s.id)
                    .relative()
                    .child(canvas(move |b, _, _| probe[i].set(b), |_, _, _, _| {}).absolute().size_full())
                    .child(section(s.id)),
            );
        }

        let rail = railed.then(|| {
            let scroll = self.scroll.clone();
            let wheel = self.scroll.clone();
            let mut nav = div().flex().flex_col().gap(sp.xs / 2.);
            for (i, s) in self.sections.iter().enumerate() {
                let (scroll, bounds) = (scroll.clone(), self.bounds.clone());
                nav = nav.child(ListRow::new(format!("settings.rail.{}", s.id), s.title).icon(s.icon).selected(i == self.active).on_click(move |_, w, _| jump(&scroll, &bounds[i], w)));
            }
            div()
                .id("settings.rail")
                .w(px(RAIL_WIDTH))
                .flex_none()
                .pt(sp.xl * 2.)
                .child(th.text(div(), &th.recipes.text.eyebrow).mb(sp.lg).child("Settings"))
                .child(nav)
                // The rail sits outside the scroll area, so wheel events over it are forwarded.
                .on_scroll_wheel(move |e, w, _| {
                    let dy = e.delta.pixel_delta(px(20.)).y;
                    let y = (wheel.offset().y + dy).clamp(-wheel.max_offset().y, Pixels::ZERO);
                    wheel.set_offset(point(Pixels::ZERO, y));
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
