use std::time::Instant;

use gpui::{
    App, Context, Entity, IntoElement, Pixels, Render, Role, ScrollHandle, SharedString,
    Window, div, point, prelude::*, px,
};
use ui::{Layout, Theme, controls::Lead, icon, icons, theme::ColorMode};

use crate::prefs::Prefs;

const RAIL_MIN_WIDTH: f32 = 1100.;
const PAGE_MAX: f32 = 1008.;
// The rail plus its gap to the column.
const RAIL_SPAN: f32 = 184. + 56.;
// Tauri's IntersectionObserver band: rootMargin -20% top, -70% bottom.
const SPY_BAND: (f32, f32) = (0.2, 0.3);

pub const THEME: &str = "theme";
pub const LANGUAGE: &str = "language";
pub const PEN_BARREL_IMMEDIATE: &str = "pen-barrel-button-immediate";

const THEMES: [(&str, ColorMode, &str); 3] = [
    ("light", ColorMode::Light, icons::SUN),
    ("dark", ColorMode::Dark, icons::MOON),
    ("system", ColorMode::System, icons::MONITOR),
];

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Appearance,
    Language,
    Input,
    #[cfg(not(target_family = "wasm"))]
    Transcription,
    #[cfg(not(target_family = "wasm"))]
    Sync,
    #[cfg_attr(
        any(target_os = "ios", target_os = "android"),
        expect(dead_code, reason = "not listed there")
    )]
    Keybinds,
    About,
}

// The legacy web app had no GitHub sync, so the wasm build has no Sync section either, and the legacy mobile apps had no Keybinds.
const SECTIONS: &[Section] = &[
    Section::Appearance,
    Section::Language,
    Section::Input,
    #[cfg(not(target_family = "wasm"))]
    Section::Transcription,
    #[cfg(not(target_family = "wasm"))]
    Section::Sync,
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    Section::Keybinds,
    Section::About,
];

impl Section {
    fn id(self) -> &'static str {
        match self {
            Section::Appearance => "appearance",
            Section::Language => "language",
            Section::Input => "input",
            #[cfg(not(target_family = "wasm"))]
            Section::Transcription => "transcription",
            #[cfg(not(target_family = "wasm"))]
            Section::Sync => "sync",
            Section::Keybinds => "keybinds",
            Section::About => "about",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Section::Appearance => icons::BRUSH,
            Section::Language => icons::LANGUAGES,
            Section::Input => icons::HAND,
            #[cfg(not(target_family = "wasm"))]
            Section::Transcription => icons::MIC,
            #[cfg(not(target_family = "wasm"))]
            Section::Sync => icons::CLOUD,
            Section::Keybinds => icons::KEYBOARD,
            Section::About => icons::INFO,
        }
    }

    fn title(self, cx: &App) -> SharedString {
        match self {
            Section::Appearance => ui::t!(cx, settings.theme.eyebrow),
            Section::Language => ui::t!(cx, settings.language.title),
            Section::Input => ui::t!(cx, settings.input.title),
            #[cfg(not(target_family = "wasm"))]
            Section::Transcription => ui::t!(cx, settings.transcription.title),
            #[cfg(not(target_family = "wasm"))]
            Section::Sync => ui::t!(cx, settings.repository.title),
            Section::Keybinds => ui::t!(cx, settings.keybinds.title),
            Section::About => ui::t!(cx, settings.about.title),
        }
    }

    fn eyebrow(self, cx: &App) -> Option<SharedString> {
        match self {
            Section::Appearance => None,
            Section::Keybinds => None,
            Section::Language => Some(ui::t!(cx, settings.language.eyebrow)),
            Section::Input => Some(ui::t!(cx, settings.input.eyebrow)),
            #[cfg(not(target_family = "wasm"))]
            Section::Transcription => Some(ui::t!(cx, settings.transcription.eyebrow)),
            #[cfg(not(target_family = "wasm"))]
            Section::Sync => Some(ui::t!(cx, settings.repository.eyebrow)),
            Section::About => Some(ui::t!(cx, settings.about.eyebrow)),
        }
    }
}

pub fn color_mode(prefs: &Prefs) -> ColorMode {
    let name = prefs.get::<String>(THEME).unwrap_or_default();
    THEMES
        .iter()
        .find(|t| t.0 == name)
        .map_or(ColorMode::System, |t| t.1)
}

// A rail jump in flight; `last` is what it wrote to the offset, so any other change is the user scrolling.
struct Fly {
    from: Pixels,
    to: Pixels,
    start: Instant,
    last: Pixels,
}

pub struct Settings {
    editor: Entity<editor::Editor>,
    scroll: ScrollHandle,
    fly: Option<Fly>,
    // A clicked section stays highlighted at its offset, even when the page ends before it reaches the spy line.
    pinned: Option<(Section, Pixels)>,
    canvas_style: Entity<editor::CanvasStyleEditor>,
    /// The page's width, set by the shell.
    pub(crate) width: f32,
    // Kept while no section crosses the band, like Tauri's spy.
    spied: Section,
    #[cfg(not(target_family = "wasm"))]
    repository: Entity<crate::repository::RepositoryView>,
    #[cfg(not(target_family = "wasm"))]
    transcription: Entity<crate::transcription::TranscriptionView>,
    keybinds: Entity<crate::keybinds::KeybindsView>,
}

impl Settings {
    pub fn new(editor: Entity<editor::Editor>, cx: &mut Context<Self>) -> Self {
        let device = crate::prefs::canvas_style(cx.global::<Prefs>());
        cx.set_global(device);
        cx.observe_global::<editor::DeviceCanvasStyle>(|_, cx| {
            let device = cx.global::<editor::DeviceCanvasStyle>().clone();
            crate::prefs::set_canvas_style(cx.global_mut::<Prefs>(), &device);
        })
        .detach();
        Self {
            canvas_style: cx.new(editor::CanvasStyleEditor::device),
            editor,
            width: 0.,
            scroll: ScrollHandle::new(),
            fly: None,
            pinned: None,
            spied: SECTIONS[0],
            #[cfg(not(target_family = "wasm"))]
            repository: cx.new(crate::repository::RepositoryView::new),
            #[cfg(not(target_family = "wasm"))]
            transcription: cx.new(crate::transcription::TranscriptionView::new),
            keybinds: cx.new(|_| crate::keybinds::KeybindsView::default()),
        }
    }

    pub fn closed(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        self.repository.update(cx, |r, cx| r.sign_in_abandoned(cx));
        self.keybinds.update(cx, |k, cx| k.cancel(cx));
        (self.fly, self.pinned) = (None, None);
    }

    /// Scrolls to the repository settings once the page has been laid out.
    #[cfg(not(target_family = "wasm"))]
    pub fn reveal_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_next_frame(window, |this, _, cx| {
            if let Some(i) = SECTIONS.iter().position(|s| matches!(s, Section::Sync)) {
                this.jump(i, cx);
            }
        });
    }

    pub fn scroll(&self) -> &ScrollHandle {
        &self.scroll
    }

    fn jump(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(b) = self.scroll.bounds_for_item(i + 1) else {
            return;
        };
        let offset = self.scroll.offset();
        let to = -(b.origin.y - self.scroll.bounds().origin.y)
            .clamp(px(0.), self.scroll.max_offset().y);
        self.pinned = Some((SECTIONS[i], to));
        if cx.reduce_motion() {
            self.fly = None;
            self.scroll.set_offset(point(offset.x, to));
        } else {
            self.fly = Some(Fly {
                from: offset.y,
                to,
                start: Instant::now(),
                last: offset.y,
            });
        }
        cx.notify();
    }

    // Runs in render, which every scroll and animation frame triggers, so it sees the offset of the frame about to paint.
    fn follow(&mut self, th: &Theme, window: &mut Window) {
        let offset = self.scroll.offset();
        if let Some(f) = &mut self.fly {
            if offset.y != f.last {
                (self.fly, self.pinned) = (None, None);
            } else {
                let s = th.tokens.motion.rise.sample(f.start.elapsed());
                let y = if s.is_complete() {
                    f.to
                } else {
                    f.from + (f.to - f.from) * s.progress.get()
                };
                f.last = y;
                self.scroll.set_offset(point(offset.x, y));
                if s.is_complete() {
                    self.fly = None;
                } else {
                    window.request_animation_frame();
                }
            }
        } else if self.pinned.is_some_and(|(_, y)| y != offset.y) {
            self.pinned = None;
        }
    }

    // Bounds are laid out without the scroll offset, so a section's place on screen is its bounds plus the current offset.
    fn active(&mut self) -> Section {
        if let Some((s, _)) = self.pinned {
            return s;
        }
        let (view, offset) = (self.scroll.bounds(), self.scroll.offset().y);
        let (top, bottom) = (
            view.top() + view.size.height * SPY_BAND.0,
            view.top() + view.size.height * SPY_BAND.1,
        );
        let crossing = SECTIONS.iter().enumerate().find(|(i, _)| {
            self.scroll
                .bounds_for_item(i + 1)
                .is_some_and(|b| b.top() + offset < bottom && b.bottom() + offset > top)
        });
        if let Some((_, &s)) = crossing {
            self.spied = s;
        }
        self.spied
    }

    fn rail(&self, active: Section, th: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &th.tokens.palette;
        let items = SECTIONS.iter().enumerate().map(|(i, &s)| {
            let current = s == active;
            let title = s.title(cx);
            let (color, hover) = (if current { p.fg } else { p.muted }, p.hover);
            let (snappy, knob) = (
                th.tokens.motion.snappy.clone(),
                th.tokens.motion.knob.clone(),
            );
            let card_fade = snappy.clone();
            // The card fades as one opaque layer so its shadow never shows through a half-faded fill.
            let card = Theme::paint(
                div().id(format!("settings-rail-{}-card", s.id())),
                &th.recipes.card,
            )
            .absolute()
            .inset_0()
            .rounded(px(8.))
            .opacity(if current { 1. } else { 0. })
            .transitions(move |t| t.opacity(card_fade));
            let dot = ui::controls::node(th)
                .id(format!("settings-rail-{}-node", s.id()))
                .ml_auto()
                .scale(if current { 1. } else { 0. })
                .transitions(move |t| t.transform(knob));
            let item = ui::focusable(
                ui::named(
                    div(),
                    Role::Link,
                    format!("settings-rail-{}", s.id()),
                    title.clone(),
                ),
                th,
            )
            .aria_selected(current)
            .relative()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .py(px(7.))
            .rounded(px(8.))
            .cursor_pointer()
            .text_color(color)
            .hover_style(move |st| st.bg(hover))
            .transitions(move |t| t.bg(snappy))
            .child(card)
            .child(icon(s.icon(), px(14.), color))
            .child(
                th.text(div(), &th.recipes.text.caption)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_size(px(13.))
                    .text_color(color)
                    .child(title),
            )
            .child(dot);
            item.on_click(cx.listener(move |this, _, _, cx| this.jump(i, cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .w(px(184.))
            .flex_none()
            .pt(px(32.))
            .child(
                th.text(div().px(px(10.)).pb(px(10.)), &th.recipes.text.eyebrow)
                    .child(ui::t!(cx, tabBar.settings)),
            )
            .children(items)
    }

    fn section(
        &self,
        s: Section,
        th: &Theme,
        layout: Layout,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let rows = match s {
            Section::Appearance => vec![self.theme_row(th, layout, cx)],
            Section::Language => self.language_rows(th, layout, cx),
            Section::Input => vec![self.pen_row(th, layout, cx)],
            #[cfg(not(target_family = "wasm"))]
            Section::Transcription => {
                return self.titled(
                    s,
                    th,
                    None,
                    self.transcription.clone().into_any_element(),
                    cx,
                );
            }
            #[cfg(not(target_family = "wasm"))]
            Section::Sync => {
                return self.titled(
                    s,
                    th,
                    None,
                    self.repository.clone().into_any_element(),
                    cx,
                );
            }
            Section::Keybinds => {
                let reset = crate::keybinds::reset_all(th, cx).into_any_element();
                let body = self.keybinds.clone().into_any_element();
                return self.titled(s, th, Some(reset), body, cx);
            }
            Section::About => vec![
                ui::controls::setting_row(
                    th,
                    layout,
                    ui::t!(cx, settings.about.version.label),
                    Some(ui::t!(cx, settings.about.version.description)),
                    th.text(div(), &th.recipes.text.mono)
                        .child(env!("CARGO_PKG_VERSION")),
                )
                .into_any_element(),
            ],
        };
        let mut body = ui::controls::setting_group(th, rows).into_any_element();
        if s == Section::Appearance {
            body = div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(body)
                .child(
                    th.text(div(), &th.recipes.text.eyebrow)
                        .child(ui::t!(cx, settings.canvasStyle.title)),
                )
                .child(self.canvas_style.clone())
                .into_any_element();
        }
        self.titled(s, th, None, body, cx)
    }

    fn titled(
        &self,
        s: Section,
        th: &Theme,
        control: Option<gpui::AnyElement>,
        body: gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(format!("settings-{}", s.id()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mb(px(4.))
                    .child(th.text(div(), &th.recipes.text.title).child(s.title(cx)))
                    .children(control),
            )
            .children(
                s.eyebrow(cx)
                    .map(|e| th.text(div(), &th.recipes.text.muted).child(e)),
            )
            .child(div().h(px(16.)))
            .child(body)
    }

    fn theme_row(
        &self,
        th: &Theme,
        layout: Layout,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let current = color_mode(cx.global::<Prefs>());
        let labels = [
            ui::t!(cx, settings.theme.options.light),
            ui::t!(cx, settings.theme.options.dark),
            ui::t!(cx, settings.theme.options.system),
        ];
        let ids = [
            "settings-theme-light",
            "settings-theme-dark",
            "settings-theme-system",
        ];
        let items: Vec<_> = THEMES
            .iter()
            .zip(labels)
            .zip(ids)
            .map(|(((_, _, glyph), label), id)| (id, Some(Lead::Icon(glyph)), label))
            .collect();
        let selected = THEMES.iter().position(|t| t.1 == current).unwrap_or(2);
        let seg = ui::controls::segmented(th, &items, selected, cx, move |i, window, cx| {
            let (name, mode, _) = THEMES[i];
            cx.global_mut::<Prefs>().set(THEME, name);
            Theme::set_color_mode(mode, window, cx);
        });
        ui::controls::setting_row(th, layout, ui::t!(cx, settings.theme.title), None, seg)
            .into_any_element()
    }

    fn language_rows(
        &self,
        th: &Theme,
        layout: Layout,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let p = &th.tokens.palette;
        let current = ui::i18n::locale(cx);
        let ids: std::rc::Rc<[gpui::ElementId]> = ui::i18n::LOCALES
            .iter()
            .map(|code| SharedString::from(format!("settings-language-{code}")).into())
            .collect();
        let selected = ui::i18n::LOCALES
            .iter()
            .position(|&code| code == current)
            .unwrap_or(0);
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
                let node = (i == selected).then(|| ui::controls::node(th));
                let (hover, snappy) = (p.hover, th.tokens.motion.snappy.clone());
                let on = on_select.clone();
                let row = ui::controls::group_ends(
                    ui::controls::setting_row(th, layout, name, None, div().children(node)),
                    th,
                    i == 0,
                    i == ui::i18n::LOCALES.len() - 1,
                );
                let row = ui::named(
                    row,
                    Role::RadioButton,
                    format!("settings-language-{code}"),
                    name,
                );
                ui::radio(row, &ids, i, selected, th, cx, on_select.clone())
                    .aria_selected(i == selected)
                    .cursor_pointer()
                    .hover_style(move |s| s.bg(hover))
                    .transitions(move |t| t.bg(snappy))
                    .on_click(move |_, window, cx| on(i, window, cx))
                    .into_any_element()
            })
            .collect()
    }

    fn pen_row(&self, th: &Theme, layout: Layout, cx: &mut Context<Self>) -> gpui::AnyElement {
        let on = cx
            .global::<Prefs>()
            .get::<bool>(PEN_BARREL_IMMEDIATE)
            .unwrap_or(false);
        let label = ui::t!(cx, settings.input.penBarrelButtonImmediate.label);
        let editor = self.editor.clone();
        let toggle = std::rc::Rc::new(move |cx: &mut App| {
            cx.global_mut::<Prefs>().set(PEN_BARREL_IMMEDIATE, !on);
            // The workspaces don't have the editor of a window without a library.
            editor.update(cx, |e, cx| e.set_pen_barrel_immediate(!on, cx));
            #[cfg(not(target_family = "wasm"))]
            for editor in crate::workspace::editors(cx) {
                editor.update(cx, |e, cx| e.set_pen_barrel_immediate(!on, cx));
            }
            cx.refresh_windows();
        });
        let t = toggle.clone();
        // The row toggles too; stop the switch's click from bubbling into a second prefs write.
        let switch = ui::controls::switch("settings-pen-barrel", label.clone(), on, th)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                t(cx);
            });
        let (hover, snappy) = (th.tokens.palette.hover, th.tokens.motion.snappy.clone());
        ui::controls::group_ends(
            ui::controls::setting_row(
                th,
                layout,
                label,
                Some(ui::t!(
                    cx,
                    settings.input.penBarrelButtonImmediate.description
                )),
                switch,
            ),
            th,
            true,
            true,
        )
        .id("settings-pen-barrel-row")
        .cursor_pointer()
        .hover_style(move |s| s.bg(hover))
        .transitions(move |t| t.bg(snappy))
        .on_click(move |_, _, cx| toggle(cx))
        .into_any_element()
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
        let wide = self.width >= RAIL_MIN_WIDTH;
        self.follow(&th, window);
        let active = self.active();
        let gutter = if layout.phone() { px(16.) } else { px(32.) };
        let heading = if layout.phone() {
            &th.recipes.text.display_compact
        } else {
            &th.recipes.text.display
        };
        // gpui scrollers clip both axes, so the scroller spans the page (keeping card shadows whole) and each child is placed in the column beside the rail.
        let place = |el: gpui::AnyElement| {
            div()
                .flex()
                .w_full()
                .max_w(px(PAGE_MAX))
                .map(|d| {
                    if wide {
                        d.pl(px(RAIL_SPAN))
                    } else {
                        d.justify_center()
                    }
                })
                .child(div().flex_1().min_w_0().max_w(px(740.)).child(el))
        };
        let sections: Vec<_> = SECTIONS
            .iter()
            .map(|&s| place(self.section(s, &th, layout, cx).into_any_element()))
            .collect();
        let column = div()
            .id("settings-scroll")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .size_full()
            .px(gutter)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(56.))
            .pt(px(32.))
            .pb(px(48.))
            .child(place(
                th.text(div(), heading)
                    .child(ui::t!(cx, tabBar.settings))
                    .into_any_element(),
            ))
            .children(sections);
        let rail = wide.then(|| {
            div()
                .absolute()
                .top(px(crate::shell::HEIGHT))
                .left_0()
                .right_0()
                .px(gutter)
                .flex()
                .justify_center()
                .child(
                    div()
                        .w_full()
                        .max_w(px(PAGE_MAX))
                        .child(self.rail(active, &th, cx)),
                )
        });
        let bar = ui::scrollbar::scrollbar(
            "settings-scrollbar",
            ui::t!(cx, tabBar.settings),
            &self.scroll,
            &th,
            window,
            cx,
        );
        div()
            .id("settings")
            .relative()
            .size_full()
            .bg(p.page)
            .pt(px(crate::shell::HEIGHT))
            // Before the scroller so Tab reaches it first; the scroller has no fill and doesn't block its clicks.
            .children(rail)
            .child(column)
            .children(bar.map(|b| b.top(px(crate::shell::HEIGHT))))
    }
}
