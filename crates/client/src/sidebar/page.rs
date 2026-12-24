use super::*;
use crate::home::{
    Card, card_body, card_frame, card_label, card_meta, card_tags, card_thumb, card_title,
    display, solid_button,
};
use crate::repository::time_ago_short;
use gpui::{ListAlignment, ListOffset, ListState, list, relative};
use myelin_core::repository::library::Slot;
use ui::FormFactor;

pub(super) const RECENT_LIMIT: usize = 3;
/// The title, the search field and the explorer's header come before the rows.
const HEAD: usize = 3;
const GRID_MIN: f32 = 198.;
const GAP_X: f32 = 16.;
const FOLDER_ROW: f32 = 44.;
const FILE_ROW: f32 = 36.;
const RECENT_THUMB: f32 = 112.;
/// Tauri's two columns: the tags and recent notes move beside the rows.
const WIDE: f32 = 1024.;
const COLUMN_GAP: f32 = 48.;
/// Room inside the side column for its cards' shadows, which it would otherwise clip.
const SHADOW: f32 = 16.;
const PAGE: &str = "library";

pub(super) struct Page {
    /// The last render was this page, so the rows are one folder's and not the tree's.
    pub(super) shown: bool,
    /// The folders from the root to the one on screen.
    pub(super) trail: Vec<Arc<str>>,
    pub(super) grid: bool,
    /// The rows changed, so the list has to measure them again.
    pub(super) dirty: bool,
    pub(super) recents: Vec<Card>,
    /// The language `recents` was read in.
    locale: &'static str,
    /// The rename field is in a recent card rather than a row.
    pub(super) renaming_recent: bool,
    list: ListState,
    columns: usize,
    side: f32,
    card: f32,
    wide: bool,
}

impl Page {
    pub(super) fn new() -> Self {
        Self {
            shown: false,
            trail: Vec::new(),
            grid: false,
            dirty: false,
            recents: Vec::new(),
            locale: "",
            renaming_recent: false,
            list: ListState::new(0, ListAlignment::Top, px(200.)),
            columns: 1,
            side: 24.,
            card: GRID_MIN,
            wide: false,
        }
    }

    /// Another repository's ids mean nothing here.
    pub(super) fn forget(&mut self) {
        self.trail.clear();
        self.recents.clear();
    }

    pub(super) fn folder(&self) -> Option<Arc<str>> {
        self.trail.last().filter(|_| self.shown).cloned()
    }

    /// The folder on screen, or its nearest ancestor if it has gone.
    pub(super) fn follow_folder(&mut self, library: &Library) -> Option<Slot> {
        while let Some(id) = self.trail.last() {
            if let Some(slot) = library.slot(id) {
                self.trail = library
                    .folder_chain(slot)
                    .into_iter()
                    .filter_map(|s| Some(library.handles(s)?.0.clone()))
                    .collect();
                return Some(slot);
            }
            self.trail.pop();
        }
        None
    }

    pub(super) fn reveal(&self, row: usize) {
        self.list.scroll_to_reveal_item(HEAD + row / self.columns);
    }

    pub(super) fn reveal_tags(&self) {
        if self.shown && !self.wide {
            // Tags, then the recent notes, end the list.
            let at = self.list.item_count().saturating_sub(2);
            self.list.scroll_to_reveal_item(at);
        }
    }

    /// Back up to the explorer's header, if scrolled past it.
    pub(super) fn to_top(&self) {
        if self.list.logical_scroll_top().item_ix >= HEAD {
            self.list.scroll_to(ListOffset {
                item_ix: HEAD - 1,
                offset_in_item: px(0.),
            });
        }
    }
}

fn insets(cx: &App) -> gpui::WindowInsets {
    cx.try_global::<editor::Insets>()
        .map(|i| i.0.clone())
        .unwrap_or_default()
}

impl Sidebar {
    pub fn grid(&self) -> bool {
        self.page.grid
    }

    pub fn folder(&self) -> Option<&str> {
        self.page.trail.last().map(|id| &**id)
    }

    pub fn page_scroll(&self) -> ListState {
        self.page.list.clone()
    }

    pub(super) fn enter(&mut self, folder: Option<Arc<str>>, cx: &mut Context<Self>) {
        self.page.trail = folder.into_iter().collect();
        self.page.to_top();
        self.rebuild(cx);
    }

    fn searching(&self, cx: &App) -> bool {
        !self.search.read(cx).as_str().is_empty()
    }

    /// Whether the system's back has something to undo here.
    pub fn can_back(&self, cx: &App) -> bool {
        self.menu.is_some()
            || self.dialogs.read(cx).is_open()
            || self.adding_tag()
            || self.renaming.is_some()
            || self.searching(cx)
            || !self.page.trail.is_empty()
    }

    /// Closes a menu or dialog, else leaves the search, else goes up a folder.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            self.close_menu(window, cx);
        } else if self.dialogs.update(cx, |d, cx| d.back(window, cx)) {
        } else if self.adding_tag() {
            self.end_add_tag(false, cx);
            window.focus(&self.focus, cx);
        } else if self.renaming.is_some() {
            self.end_rename(false, cx);
            window.focus(&self.focus, cx);
        } else if self.searching(cx) {
            self.clear_search(cx);
            self.apply_query(String::new(), cx);
            // Off the field, so the keyboard goes.
            window.focus(&self.focus, cx);
        } else if self.page.trail.pop().is_some() {
            self.page.to_top();
            self.rebuild(cx);
        }
        cx.notify();
    }

    /// Keeps a name being typed clear of the keyboard, which the page's padding has just made room for.
    pub(super) fn insets_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if !self.page.shown {
            return;
        }
        let me = cx.weak_entity();
        // Two frames: the list takes its new height in the first.
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, cx| {
                me.update(cx, |this, cx| {
                    if this.adding_tag() {
                        this.page.reveal_tags();
                    } else if let Some(at) = this
                        .renaming
                        .as_ref()
                        .and_then(|r| this.tree.index_of(&r.id))
                        && !this.page.renaming_recent
                    {
                        this.page.reveal(at);
                    }
                    cx.notify();
                })
                .ok();
            });
        });
    }

    fn page_len(&self, cx: &App) -> usize {
        let ready = self.store.read(cx).state(cx) == LibraryState::Ready;
        let rows = self.tree.rows().len();
        let body = match self.page.grid {
            _ if !ready || rows == 0 => 1,
            true => rows.div_ceil(self.page.columns),
            false => rows,
        };
        let tail = if ready && !self.page.wide { 2 } else { 0 };
        HEAD + body + tail
    }

    pub(super) fn render_page(
        &mut self,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = ui::i18n::locale(cx);
        if std::mem::replace(&mut self.page.locale, locale) != locale
            && let Some(library) = self.store.read(cx).library()
        {
            self.page.recents = read_cards(library, RECENT_LIMIT, cx);
        }
        let p = &th.tokens.palette;
        let insets = insets(cx);
        let safe = insets.safe_area;
        let width = (window.viewport_size().width - safe.left - safe.right).as_f32();
        let side = match width {
            w if w >= WIDE => 48.,
            w if w >= 768. => 40.,
            w if w >= 640. => 32.,
            _ => 24.,
        };
        let wide = width >= WIDE;
        let inner = width - 2. * side;
        let content = if wide {
            (inner - COLUMN_GAP) * 8. / 12.
        } else {
            inner
        };
        let columns = ((content + GAP_X) / (GRID_MIN + GAP_X)).floor().max(1.);
        let card = ((content - GAP_X * (columns - 1.)) / columns).floor();
        let columns = columns as usize;
        let page = &mut self.page;
        page.dirty |= page.columns != columns || page.card != card || page.wide != wide;
        (page.columns, page.card, page.side, page.wide) = (columns, card, side, wide);
        let len = self.page_len(cx);
        let list_state = &self.page.list;
        if std::mem::take(&mut self.page.dirty) || list_state.item_count() != len {
            let top = list_state.logical_scroll_top();
            list_state.reset(len);
            list_state.scroll_to(top);
        }
        let rows = list(self.page.list.clone(), cx.processor(Self::page_item)).size_full();
        let body = if wide {
            let ready = self.store.read(cx).state(cx) == LibraryState::Ready;
            let tags = ready.then(|| self.page_tags(th, window, cx));
            let recents = self.page_recents(inner - content - COLUMN_GAP, th, window, cx);
            let beside = div()
                .id("library-side")
                .flex_none()
                .h_full()
                .overflow_y_scroll()
                .w(px(width - content - side - COLUMN_GAP + SHADOW))
                .pl(px(SHADOW))
                .pr(px(side))
                .pt(px(132.))
                .pb(px(48.))
                .flex()
                .flex_col()
                .gap(px(32.))
                .children(tags)
                .children(recents);
            div()
                .size_full()
                .flex()
                .child(
                    div()
                        .h_full()
                        .flex_none()
                        .w(px(content + side + COLUMN_GAP - SHADOW))
                        .child(rows),
                )
                .child(beside)
        } else {
            div().size_full().child(rows)
        };
        // The New button draws its own menu under it.
        let menu = self
            .menu
            .as_ref()
            .is_some_and(|m| !matches!(m.target, menu::Target::Header))
            .then(|| self.menu_layer(th, cx))
            .flatten();
        ui::named(div(), Role::Main, PAGE, ui::t!(cx, tabBar.library))
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .pl(safe.left)
            .pr(safe.right)
            .pb(safe.bottom.max(insets.ime.bottom))
            .bg(p.page)
            .font_family(th.tokens.fonts.ui.clone())
            .text_size(px(14.))
            .text_color(p.fg)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_rename(true, cx)),
            )
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                // Fields and buttons on the page keep their own keys.
                if this.focus.is_focused(window) {
                    this.key_down(e, window, cx);
                }
            }))
            .child(body)
            .children(menu)
            .child(self.dialogs.clone())
            .into_any_element()
    }

    fn page_item(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let th = Theme::get(cx);
        let len = self.page_len(cx);
        let side = self.page.side;
        let wide = self.page.wide;
        let ready = self.store.read(cx).state(cx) == LibraryState::Ready;
        let tail = if ready && !wide { 2 } else { 0 };
        let body = len - HEAD - tail;
        let content: AnyElement = match ix {
            0 => self.page_title(&th, window, cx).into_any_element(),
            1 => self.search_field(&th, window, cx).into_any_element(),
            2 => self.page_header(&th, cx).into_any_element(),
            _ if ix < HEAD + body => self.page_body(ix - HEAD, &th, window, cx),
            _ if ix == HEAD + body => div()
                .pt(px(32.))
                .child(self.page_tags(&th, window, cx))
                .into_any_element(),
            _ => {
                let width = self.page.card * self.page.columns as f32;
                div()
                    .pt(px(32.))
                    .children(self.page_recents(width, &th, window, cx))
                    .into_any_element()
            }
        };
        div()
            .w_full()
            .pl(px(side))
            // Beside a second column, the gap takes the right padding's place.
            .pr(px(if wide { COLUMN_GAP - SHADOW } else { side }))
            .when(ix + 1 == len, |d| d.pb(px(48.)))
            .child(content)
            .into_any_element()
    }

    fn page_title(&self, th: &Theme, window: &Window, cx: &mut Context<Self>) -> Div {
        let width = window.viewport_size().width.as_f32();
        // A tablet has the top bar's button; a phone has only this one.
        let settings = (Layout::get(cx).form_factor == FormFactor::Phone).then(|| {
            header_button(
                "library-settings",
                ui::t!(cx, tabBar.settings),
                icons::SETTINGS,
                th,
                cx,
            )
            .size(px(36.))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Settings)))
        });
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .pt(px(if width >= 768. { 48. } else { 32. }))
            .pb(px(32.))
            .child(display(
                "library-title",
                ui::t!(cx, library.title),
                th,
                width,
            ))
            .children(settings)
    }

    fn page_header(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let p = &th.tokens.palette;
        let library = self.store.read(cx).library();
        let crumb = |id: SharedString, label: SharedString, cx: &App| {
            ui::focusable(
                ui::named(div(), Role::Button, id.clone(), label.clone()),
                th,
            )
            .track_focus(&ui::focus_handle(&id.into(), cx))
            .min_w_0()
            .truncate()
            .rounded(px(6.))
            .px(px(4.))
            .py(px(4.))
            .cursor_pointer()
            .child(label)
        };
        let root = ui::t!(cx, library.explorer);
        let mut crumbs = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(2.))
            .overflow_hidden()
            .child(
                th.text(
                    crumb("library-crumb-root".into(), root, cx),
                    &th.recipes.text.display_compact,
                )
                .flex_none()
                .ml(px(-4.))
                .text_size(px(24.))
                .on_click(cx.listener(|this, _, _, cx| this.enter(None, cx))),
            );
        for (i, id) in self.page.trail.iter().enumerate() {
            let Some((name, templates)) = library.and_then(|l| {
                let slot = l.slot(id)?;
                Some((l.handles(slot)?.1.clone(), l.get(slot)?.is_templates_root))
            }) else {
                continue;
            };
            let name: SharedString = if templates {
                ui::t!(cx, library.templates.title)
            } else {
                name.into()
            };
            let last = i + 1 == self.page.trail.len();
            let to = id.clone();
            crumbs = crumbs
                .child(icon(icons::CHEVRON_RIGHT, px(13.), p.muted))
                .child(
                    crumb(format!("library-crumb-{id}").into(), name, cx)
                        .text_color(if last { p.fg_soft } else { p.muted })
                        .when(last, |d| d.font_weight(FontWeight::MEDIUM))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.enter(Some(to.clone()), cx)),
                        ),
                );
        }
        let refresh = self.refresh_button(32., th, cx);
        let sort = self.sort_button(th, cx).size(px(32.));
        let mode = if self.page.grid {
            ui::t!(cx, library.viewModes.grid)
        } else {
            ui::t!(cx, library.viewModes.tree)
        };
        let view = header_button(
            "library-view",
            ui::t!(cx, library.viewModeLabel, label = mode),
            if self.page.grid {
                icons::CANVAS
            } else {
                icons::LIST
            },
            th,
            cx,
        )
        .size(px(32.))
        .on_click(cx.listener(|this, _, _, cx| {
            this.page.grid = !this.page.grid;
            this.page.dirty = true;
            cx.notify();
        }));
        let open = matches!(
            self.menu.as_ref().map(|m| &m.target),
            Some(menu::Target::Header)
        );
        let label = ui::t!(cx, library.createNew.button);
        let new = ui::focusable(ui::named(div(), Role::Button, NEW, label.clone()), th)
            .track_focus(&ui::focus_handle(&NEW.into(), cx))
            .aria_expanded(open)
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(36.))
            .px(px(12.))
            .rounded(px(12.))
            .bg(p.primary)
            .text_color(p.on_primary)
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .child(icon(icons::PLUS, px(16.), p.on_primary))
            .child(label)
            .child(icon(icons::DOWN, px(14.), p.on_primary))
            .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                this.open_menu(menu::Target::Header, None, e.is_keyboard(), window, cx)
            }));
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .pt(px(32.))
            .pb(px(12.))
            .child(crumbs)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .children(refresh)
                    .child(sort)
                    .child(view)
                    .child(
                        div()
                            .child(new)
                            .children(open.then(|| self.menu_layer(th, cx)).flatten()),
                    ),
            )
    }

    /// Row or grid line `at`, or what stands in for an empty folder.
    fn page_body(
        &mut self,
        at: usize,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(state) = self.not_ready(th, cx) {
            return state;
        }
        if self.tree.rows().is_empty() {
            return self.page_empty(th, cx).into_any_element();
        }
        if !self.page.grid {
            return match at < self.tree.rows().len() {
                true => div()
                    .pb(px(4.))
                    .child(self.page_row(at, th, window, cx))
                    .into_any_element(),
                false => Empty.into_any_element(),
            };
        }
        let columns = self.page.columns;
        let from = (at * columns).min(self.tree.rows().len());
        let to = (from + columns).min(self.tree.rows().len());
        let cards: Vec<AnyElement> = (from..to)
            .map(|i| self.page_card(i, th, window, cx))
            .collect();
        div()
            .flex()
            .gap(px(GAP_X))
            .pt(px(3.))
            .pb(px(13.))
            .children(cards)
            .into_any_element()
    }

    fn page_empty(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let filter = self.filter();
        let browsing = !filter.active();
        let library = self.store.read(cx).library();
        let in_templates = library.is_some_and(|l| {
            let folder = self.page.trail.last().and_then(|id| l.slot(id));
            folder
                .and_then(|s| l.get(s))
                .is_some_and(|i| i.is_templates_root)
        });
        let text = if !filter.query.is_empty() {
            ui::t!(cx, library.explorerTree.emptySearch)
        } else if !filter.tags.is_empty() {
            ui::t!(cx, library.explorerTree.emptyFilter)
        } else if in_templates {
            ui::t!(cx, library.templates.emptyFolder)
        } else {
            ui::t!(cx, library.explorerTree.emptyDefault)
        };
        let action = browsing.then(|| {
            if in_templates {
                solid_button(
                    "library-new-template",
                    ui::t!(cx, library.templates.newTemplate),
                    Some(icons::PLUS),
                    th,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| this.new_template(window, cx)))
            } else {
                solid_button(
                    "library-new-canvas",
                    ui::t!(cx, library.createNew.canvas),
                    Some(icons::PLUS),
                    th,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    let folder = this.page.folder();
                    this.new_note(folder, window, cx);
                }))
            }
        });
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(16.))
            .py(px(32.))
            .px(px(16.))
            .text_center()
            .child(
                ui::named(div(), Role::Status, "sidebar-empty", text.clone())
                    .w_full()
                    .text_color(th.tokens.palette.muted)
                    .child(text),
            )
            .children(action)
    }

    fn row_tags(&self, id: &str, cx: &App) -> Vec<SharedString> {
        let library = self.store.read(cx).library();
        let tags = library.and_then(|l| Some(l.tags(l.slot(id)?).map(|t| format!("#{t}"))));
        tags.into_iter().flatten().map(Into::into).collect()
    }

    /// A row's name, with what the search found marked, or the field renaming it.
    fn row_name(
        &self,
        row: &TreeRow,
        name: SharedString,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let renaming = self
            .renaming
            .as_ref()
            .filter(|r| r.id == row.id && !self.page.renaming_recent);
        if let Some(renaming) = renaming {
            return self
                .page_field(renaming, name, th, cx)
                .flex_1()
                .min_w_0()
                .into_any_element();
        }
        let terms: Vec<String> = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let found = match_ranges(&name, &terms);
        let mark = HighlightStyle {
            color: Some(th.tokens.palette.fg),
            background_color: Some(th.tokens.palette.accent.opacity(0.35)),
            font_weight: Some(FontWeight::MEDIUM),
            ..Default::default()
        };
        div()
            .min_w_0()
            .truncate()
            .child(StyledText::new(name).with_highlights(found.into_iter().map(|r| (r, mark))))
            .into_any_element()
    }

    fn page_field(
        &self,
        renaming: &Renaming,
        name: SharedString,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        renaming
            .field("sidebar-rename", "sidebar-rename-text", name, th)
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                cx.stop_propagation();
                this.end_rename(true, cx);
                window.focus(&this.focus, cx);
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                this.end_rename(false, cx);
                window.focus(&this.focus, cx);
            }))
            // A press in the field is not a press elsewhere.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    /// Tap, long press and right click, which rows and grid cards share.
    fn row_events(
        &self,
        el: gpui::Stateful<Div>,
        id: Arc<str>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let (click, right, held) = (id.clone(), id.clone(), id);
        let me = cx.entity();
        let el = el
            .relative()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    // A press that ends a rename opens nothing.
                    this.swallow_click = this.renaming.is_some();
                    window.prevent_default();
                    cx.stop_propagation();
                    this.end_rename(true, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    let target = menu::Target::Row(right.clone());
                    this.open_menu(target, Some(e.position), false, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                if std::mem::take(&mut this.swallow_click) || this.renaming.is_some() {
                    return;
                }
                if let Some(at) = this.tree.index_of(&click) {
                    this.tree.focus_row(at);
                    this.activate(at, e.is_keyboard(), window, cx);
                }
            }));
        ui::controls::long_press(el, move |at, window, cx| {
            me.update(cx, |this, cx| {
                let target = menu::Target::Row(held.clone());
                this.open_menu(target, Some(at), false, window, cx);
            });
        })
    }

    fn row_label(&self, row: &TreeRow, cx: &App) -> SharedString {
        match row.templates_root {
            true => ui::t!(cx, library.templates.title),
            false => row.name.clone().into(),
        }
    }

    fn glyph_color(row: &TreeRow, th: &Theme) -> gpui::Hsla {
        let p = &th.tokens.palette;
        match (row.templates_root, row.folder) {
            (true, _) => p.signal_ink,
            (false, true) => row.color.map_or(p.folder[0], |[r, g, b]| {
                let [r, g, b] = [r, g, b].map(|c| f32::from(c) / 255.0);
                gpui::rgb_to_hsla(gpui::Rgba::new(r, g, b, 1.0))
            }),
            (false, false) => p.muted,
        }
    }

    fn page_row(
        &self,
        at: usize,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &th.tokens.palette;
        let row = &self.tree.rows()[at];
        let id = row.id.clone();
        let name = self.row_label(row, cx);
        let tags = self.row_tags(&id, cx);
        let cursor = self.tree.cursor() == Some(&*id)
            && self.focus.is_focused(window)
            && window.last_input_was_keyboard();
        let (height, glyph_size) = if row.folder {
            (FOLDER_ROW, 16.)
        } else {
            (FILE_ROW, 14.)
        };
        let glyph = icon(row.glyph, px(glyph_size), Self::glyph_color(row, th));
        let element = ui::named(
            div(),
            Role::ListItem,
            SharedString::from(format!("library-row-{id}")),
            card_label(&name, &tags),
        )
        .flex()
        .items_center()
        .gap(px(12.))
        .w_full()
        .h(px(height))
        .px(px(16.))
        .rounded(px(8.))
        .border_1()
        .border_color(if cursor {
            th.recipes.focus.color
        } else {
            gpui::transparent_black()
        })
        .text_color(if row.folder { p.fg } else { p.fg_soft })
        .when(row.folder, |d| d.font_weight(FontWeight::MEDIUM))
        .active_style({
            let press = p.press;
            move |s| s.bg(press)
        })
        .child(glyph)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(self.row_name(row, name, th, cx))
                .children(tags.into_iter().take(3).map(|tag| {
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(5.))
                        .bg(p.tag)
                        .text_color(p.tag_text)
                        .text_size(px(10.))
                        .child(tag)
                })),
        );
        self.row_events(element, id, cx).into_any_element()
    }

    fn page_card(
        &mut self,
        at: usize,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &th.tokens.palette;
        let width = self.page.card;
        let height = (width * 10. / 16.).round();
        let row = &self.tree.rows()[at];
        let (id, folder, glyph) = (row.id.clone(), row.folder, row.glyph);
        let color = Self::glyph_color(row, th);
        let name = self.row_label(row, cx);
        let tags = self.row_tags(&id, cx);
        let title = self.row_name(&self.tree.rows()[at], name.clone(), th, cx);
        let media = if folder {
            card_thumb(None, glyph, height, th)
                .child(
                    // Over the placeholder, so folders read apart from notes without a thumbnail.
                    div()
                        .absolute()
                        .size(px(76.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(th.tokens.radius.xxl)
                        .bg(p.card)
                        .child(icon(glyph, px(40.), color)),
                )
                .relative()
        } else {
            let pixels = (width * window.scale_factor()).round() as u32;
            let image = thumbnails::global(cx).update(cx, |t, cx| t.image(&id, pixels, cx));
            card_thumb(image, glyph, height, th)
        };
        let element = card_frame(
            format!("library-row-{id}").into(),
            card_label(&name, &tags),
            th,
            cx,
        )
        .child(media)
        .child(
            card_body()
                .child(card_title(
                    div().line_height(relative(1.3)).child(title),
                    th,
                ))
                .children(card_tags(&tags, th)),
        );
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .child(self.row_events(element, id, cx))
            .into_any_element()
    }

    fn page_tags(&self, th: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = &th.tokens.palette;
        div()
            .flex_none()
            .rounded(th.tokens.radius.xl)
            .border_1()
            .border_color(p.border)
            .bg(p.card.opacity(0.5))
            .text_size(px(13.))
            .child(self.tags_panel(th, window, cx))
    }

    fn page_recents(
        &mut self,
        width: f32,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if self.page.recents.is_empty() {
            return None;
        }
        let p = &th.tokens.palette;
        let pixels = (width * window.scale_factor()).round() as u32;
        let label = ui::t!(cx, library.recentlyOpened);
        let mut cards = Vec::new();
        for card in &self.page.recents {
            let id = card.id.clone();
            let image = thumbnails::global(cx).update(cx, |t, cx| t.image(&id, pixels, cx));
            let renaming = self
                .renaming
                .as_ref()
                .filter(|r| r.id == id && self.page.renaming_recent);
            let title = match renaming {
                Some(renaming) => self.page_field(renaming, card.name.clone().into(), th, cx),
                None => div()
                    .truncate()
                    .child(SharedString::from(card.name.clone())),
            };
            let me = cx.entity();
            let (click, right, held) = (id.clone(), id.clone(), id.clone());
            let element = card_frame(
                format!("library-recent-{id}").into(),
                card_label(&card.name, &card.tags),
                th,
                cx,
            )
            .relative()
            .flex_none()
            .child(card_thumb(image, card.glyph, RECENT_THUMB, th))
            .child(
                card_body()
                    .child(card_meta(
                        card.kind.clone(),
                        // Read as it is drawn: the app may have been in the background for hours.
                        time_ago_short(cx, card.modified),
                        th,
                    ))
                    .child(card_title(title, th))
                    .children(card_tags(&card.tags, th)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.swallow_click = this.renaming.is_some();
                    window.prevent_default();
                    cx.stop_propagation();
                    this.end_rename(true, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    let target = menu::Target::Recent(right.clone());
                    this.open_menu(target, Some(e.position), false, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                if !std::mem::take(&mut this.swallow_click) && this.renaming.is_none() {
                    this.open(click.clone(), e.is_keyboard(), window, cx);
                }
            }));
            cards.push(ui::controls::long_press(element, move |at, window, cx| {
                me.update(cx, |this, cx| {
                    let target = menu::Target::Recent(held.clone());
                    this.open_menu(target, Some(at), false, window, cx);
                });
            }));
        }
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(
                    th.text(
                        ui::named(div(), Role::Heading, "library-recent-title", label.clone()),
                        &th.recipes.text.display_compact,
                    )
                    .aria_level(2)
                    .text_size(px(24.))
                    .text_color(p.fg)
                    .child(label),
                )
                .children(cards),
        )
    }
}
