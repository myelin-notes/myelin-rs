use gpui::{App, Context, Entity, IntoElement, Render, Role, ScrollHandle, SharedString, Window, div, prelude::*, px};
use ui::{Layout, Theme, icon, icons, theme::ColorMode};

use crate::prefs::Prefs;

const RAIL_MIN_WIDTH: f32 = 1100.;
const SPY_LINE: f32 = 160.;

pub const THEME: &str = "theme";
pub const LANGUAGE: &str = "language";
pub const PEN_BARREL_IMMEDIATE: &str = "pen-barrel-button-immediate";

const THEMES: [(&str, ColorMode, &str); 3] = [("light", ColorMode::Light, icons::SUN), ("dark", ColorMode::Dark, icons::MOON), ("system", ColorMode::System, icons::MONITOR)];

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Appearance,
    Language,
    Input,
    #[cfg(not(target_family = "wasm"))]
    Sync,
    About,
}

// The legacy web app had no GitHub sync, so the wasm build has no Sync section either.
const SECTIONS: &[Section] = &[Section::Appearance, Section::Language, Section::Input, #[cfg(not(target_family = "wasm"))] Section::Sync, Section::About];

impl Section {
    fn id(self) -> &'static str {
        match self {
            Section::Appearance => "appearance",
            Section::Language => "language",
            Section::Input => "input",
            #[cfg(not(target_family = "wasm"))]
            Section::Sync => "sync",
            Section::About => "about",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Section::Appearance => icons::BRUSH,
            Section::Language => icons::LANGUAGES,
            Section::Input => icons::HAND,
            #[cfg(not(target_family = "wasm"))]
            Section::Sync => icons::CLOUD,
            Section::About => icons::INFO,
        }
    }

    fn title(self, cx: &App) -> SharedString {
        match self {
            Section::Appearance => ui::t!(cx, settings.theme.eyebrow),
            Section::Language => ui::t!(cx, settings.language.title),
            Section::Input => ui::t!(cx, settings.input.title),
            #[cfg(not(target_family = "wasm"))]
            Section::Sync => ui::t!(cx, settings.repository.title),
            Section::About => ui::t!(cx, settings.about.title),
        }
    }

    fn eyebrow(self, cx: &App) -> Option<SharedString> {
        match self {
            Section::Appearance => None,
            Section::Language => Some(ui::t!(cx, settings.language.eyebrow)),
            Section::Input => Some(ui::t!(cx, settings.input.eyebrow)),
            #[cfg(not(target_family = "wasm"))]
            Section::Sync => Some(ui::t!(cx, settings.repository.eyebrow)),
            Section::About => Some(ui::t!(cx, settings.about.eyebrow)),
        }
    }
}

pub fn color_mode(prefs: &Prefs) -> ColorMode {
    let name = prefs.get::<String>(THEME).unwrap_or_default();
    THEMES.iter().find(|t| t.0 == name).map_or(ColorMode::System, |t| t.1)
}

pub struct Settings {
    editor: Entity<editor::Editor>,
    scroll: ScrollHandle,
    #[cfg(not(target_family = "wasm"))]
    repository: Entity<crate::repository::RepositoryView>,
}

impl Settings {
    pub fn new(editor: Entity<editor::Editor>, cx: &mut Context<Self>) -> Self {
        Self {
            editor,
            scroll: ScrollHandle::new(),
            #[cfg(not(target_family = "wasm"))]
            repository: cx.new(crate::repository::RepositoryView::new),
        }
    }

    // Bounds are last frame's, so the section nearest the top line is read against the same snapshot as the scroll offset.
    fn active(&self) -> Section {
        let top = self.scroll.bounds().origin.y;
        let mut active = SECTIONS[0];
        for (i, s) in SECTIONS.iter().enumerate() {
            if self.scroll.bounds_for_item(i + 1).is_some_and(|b| f32::from(b.origin.y - top) < SPY_LINE) {
                active = *s;
            }
        }
        active
    }

    fn rail(&self, active: Section, th: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &th.tokens.palette;
        let items = SECTIONS.iter().enumerate().map(|(i, &s)| {
            let current = s == active;
            let title = s.title(cx);
            let (muted, fg) = (p.muted, p.fg);
            let item = ui::focusable(ui::named(div(), Role::Link, format!("settings-rail-{}", s.id()), title.clone()), th)
                .aria_selected(current)
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(8.))
                .cursor_pointer()
                .text_color(if current { fg } else { muted })
                .child(icon(s.icon(), px(14.), if current { fg } else { muted }))
                .child(th.text(div(), &th.recipes.text.caption).font_weight(gpui::FontWeight::MEDIUM).text_size(px(13.)).text_color(if current { fg } else { muted }).child(title))
                // Mint node on the current item.
                .children(current.then(|| div().ml_auto().size(px(6.)).rounded_full().bg(p.accent).border_1().border_color(p.signal_ink)));
            let item = if current { Theme::paint(item, &th.recipes.card) } else { item.hover_style(|s| s.bg(p.hover)) };
            // ponytail: jumps instantly (what reduce motion asks for); gpui has no animated scroll to upgrade to.
            item.on_click(cx.listener(move |this, _, _, cx| {
                this.scroll.scroll_to_top_of_item(i + 1);
                cx.notify();
            }))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .w(px(184.))
            .flex_none()
            .pt(px(32.))
            .child(th.text(div().px(px(10.)).pb(px(10.)), &th.recipes.text.eyebrow).child(ui::t!(cx, tabBar.settings)))
            .children(items)
    }

    fn section(&self, s: Section, th: &Theme, layout: Layout, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        #[cfg(not(target_family = "wasm"))]
        if s == Section::Sync {
            return self.titled(s, th, self.repository.clone().into_any_element(), cx);
        }
        let rows = match s {
            Section::Appearance => vec![self.theme_row(th, layout, cx)],
            Section::Language => self.language_rows(th, layout, cx),
            Section::Input => vec![self.pen_row(th, layout, cx)],
            #[cfg(not(target_family = "wasm"))]
            Section::Sync => unreachable!(),
            Section::About => vec![ui::controls::setting_row(
                th,
                layout,
                ui::t!(cx, settings.about.version.label),
                Some(ui::t!(cx, settings.about.version.description)),
                th.text(div(), &th.recipes.text.mono).child(env!("CARGO_PKG_VERSION")),
            )
            .into_any_element()],
        };
        self.titled(s, th, ui::controls::setting_group(th, rows).into_any_element(), cx)
    }

    fn titled(&self, s: Section, th: &Theme, body: gpui::AnyElement, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id(format!("settings-{}", s.id()))
            .child(th.text(div().mb(px(4.)), &th.recipes.text.title).child(s.title(cx)))
            .children(s.eyebrow(cx).map(|e| th.text(div(), &th.recipes.text.muted).child(e)))
            .child(div().h(px(16.)))
            .child(body)
    }

    fn theme_row(&self, th: &Theme, layout: Layout, cx: &mut Context<Self>) -> gpui::AnyElement {
        let current = color_mode(cx.global::<Prefs>());
        let labels = [ui::t!(cx, settings.theme.options.light), ui::t!(cx, settings.theme.options.dark), ui::t!(cx, settings.theme.options.system)];
        let ids = ["settings-theme-light", "settings-theme-dark", "settings-theme-system"];
        let items: Vec<_> = THEMES.iter().zip(labels).zip(ids).map(|(((_, _, glyph), label), id)| (id, Some(*glyph), label)).collect();
        let selected = THEMES.iter().position(|t| t.1 == current).unwrap_or(2);
        let seg = ui::controls::segmented(th, &items, selected, cx, move |i, window, cx| {
            let (name, mode, _) = THEMES[i];
            cx.global_mut::<Prefs>().set(THEME, name);
            Theme::set_color_mode(mode, window, cx);
        });
        ui::controls::setting_row(th, layout, ui::t!(cx, settings.theme.title), None, seg).into_any_element()
    }

    fn language_rows(&self, th: &Theme, layout: Layout, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let p = &th.tokens.palette;
        let current = ui::i18n::locale(cx);
        let ids: std::rc::Rc<[gpui::ElementId]> = ui::i18n::LOCALES.iter().map(|code| SharedString::from(format!("settings-language-{code}")).into()).collect();
        let selected = ui::i18n::LOCALES.iter().position(|&code| code == current).unwrap_or(0);
        let on_select: ui::OnSelect = std::rc::Rc::new(|i, _, cx| {
            let code = ui::i18n::LOCALES[i];
            cx.global_mut::<Prefs>().set(LANGUAGE, code);
            ui::i18n::set_locale(cx, code);
        });
        ui::i18n::LOCALES
            .iter()
            .enumerate()
            .map(|(i, &code)| {
                let name = language_name(code);
                let node = (i == selected).then(|| div().size(px(6.)).rounded_full().bg(p.accent).border_1().border_color(p.signal_ink));
                let hover = p.hover;
                let on = on_select.clone();
                let row = ui::named(ui::controls::setting_row(th, layout, name, None, div().children(node)), Role::RadioButton, format!("settings-language-{code}"), name);
                ui::radio(row, &ids, i, selected, th, cx, on_select.clone())
                    .aria_selected(i == selected)
                    .cursor_pointer()
                    .hover_style(move |s| s.bg(hover))
                    .on_click(move |_, window, cx| on(i, window, cx))
                    .into_any_element()
            })
            .collect()
    }

    fn pen_row(&self, th: &Theme, layout: Layout, cx: &mut Context<Self>) -> gpui::AnyElement {
        let on = cx.global::<Prefs>().get::<bool>(PEN_BARREL_IMMEDIATE).unwrap_or(false);
        let label = ui::t!(cx, settings.input.penBarrelButtonImmediate.label);
        let editor = self.editor.clone();
        let switch = ui::controls::switch("settings-pen-barrel", label.clone(), on, th).on_click(move |_, _, cx| {
            cx.global_mut::<Prefs>().set(PEN_BARREL_IMMEDIATE, !on);
            editor.update(cx, |e, cx| e.set_pen_barrel_immediate(!on, cx));
            cx.refresh_windows();
        });
        ui::controls::setting_row(th, layout, label, Some(ui::t!(cx, settings.input.penBarrelButtonImmediate.description)), switch).into_any_element()
    }
}

// Each language names itself, as in Tauri's `localeLabels`.
fn language_name(code: &str) -> &'static str {
    match code {
        "es" => "Español",
        "fr" => "Français",
        "tr" => "Türkçe",
        "zh-hans" => "简体中文",
        _ => "English",
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (th, layout) = (Theme::get(cx), Layout::get(cx));
        let p = &th.tokens.palette;
        let wide = f32::from(window.viewport_size().width) >= RAIL_MIN_WIDTH;
        let active = self.active();
        let gutter = if layout.phone() { px(16.) } else { px(32.) };
        let heading = if layout.phone() { &th.recipes.text.display_compact } else { &th.recipes.text.display };
        let sections: Vec<_> = SECTIONS.iter().map(|&s| self.section(s, &th, layout, cx).into_any_element()).collect();
        let entity = cx.entity();
        let column = div()
            .id("settings-scroll")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .on_scroll_wheel(move |_, window, cx| {
                // The bounds the spy reads are painted a frame late, so repaint once more.
                entity.update(cx, |_, cx| cx.notify());
                let entity = entity.clone();
                window.on_next_frame(move |_, cx| entity.update(cx, |_, cx| cx.notify()));
            })
            .flex_1()
            .min_w_0()
            .max_w(px(740.))
            .h_full()
            .flex()
            .flex_col()
            .gap(px(56.))
            .pt(px(32.))
            .pb(px(48.))
            .child(th.text(div(), heading).child(ui::t!(cx, tabBar.settings)))
            .children(sections);
        div()
            .id("settings")
            .size_full()
            .bg(p.page)
            .pt(px(crate::tab_bar::HEIGHT))
            .px(gutter)
            .flex()
            .justify_center()
            .child(div().flex().w_full().max_w(px(1008.)).gap(px(56.)).children(wide.then(|| self.rail(active, &th, cx))).child(column))
    }
}
