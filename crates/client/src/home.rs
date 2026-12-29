use std::{sync::Arc, time::Duration};

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, EventEmitter, FocusHandle,
    FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, ObjectFit, Pixels, Point, Render,
    RenderImage, Role, SharedString, Stateful, Task, Window, div, img, point, prelude::*, px,
    relative,
};
use gpui_elements::editable_text::actions::{Enter, Escape};
use myelin_core::repository::{library::Library, remote::oauth::now_ms};
use ui::{Theme, icon, icons, theme::Shadow};

use crate::{
    panes::PaneId,
    repository::{refresh_interval, time_ago_short},
    sidebar::{
        Act, Dialogs, Entry, NOTE_TYPE, Renaming, Then, focus_menu, glyph, item_entries, popup,
        template_entries, templates,
    },
    store::{LibraryState, LibraryStore, SharedRepositoryId},
    sync,
    thumbnails::{self, Thumbnails},
    workspace::{OpenError, OpenState, Workspace},
};

const RECENT_LIMIT: usize = 6;
const CARD_MIN: f32 = 248.;
const GAP: f32 = 18.;
const STAGGER: Duration = Duration::from_millis(60);
const MENU: &str = "home-menu";
const NEW: &str = "home-new";
const TEMPLATE_MENU_WIDTH: f32 = 220.;
const BACK: &str = "home-back";
const SETTINGS: &str = "home-open-settings";

pub enum HomeEvent {
    RepositorySettings,
}

pub(crate) struct Card {
    pub(crate) id: Arc<str>,
    pub(crate) name: Arc<str>,
    element: SharedString,
    pub(crate) kind: SharedString,
    pub(crate) glyph: &'static str,
    /// A canvas, which can be saved as a template.
    note: bool,
    pub(crate) modified: u64,
    time: SharedString,
    pub(crate) tags: Vec<SharedString>,
}

/// A file that could not open.
struct Problem {
    id: String,
    name: Option<SharedString>,
    glyph: &'static str,
    error: OpenError,
}

enum Target {
    Card(Arc<str>),
    /// The empty state's button, when there are templates.
    Templates,
}

struct Menu {
    target: Target,
    /// `None` opens it under what it belongs to.
    at: Option<Point<Pixels>>,
}

pub struct Home {
    workspace: Entity<Workspace>,
    pane: PaneId,
    store: Entity<LibraryStore>,
    thumbnails: Entity<Thumbnails>,
    dialogs: Entity<Dialogs>,
    cards: Vec<Card>,
    templates: Vec<(Arc<str>, SharedString)>,
    problem: Option<Problem>,
    /// The library or the language changed since `cards` was read.
    stale: bool,
    locale: &'static str,
    menu: Option<Menu>,
    renaming: Option<Renaming>,
    creating: bool,
    focus: FocusHandle,
    /// Asked for the keys before the library was read; they move on once it is.
    awaiting_focus: bool,
    /// Refreshes the cards' times.
    clock: Option<Task<()>>,
    repository: SharedRepositoryId,
    /// How much of the window's width isn't this page's.
    pub(crate) covered: f32,
}

impl EventEmitter<HomeEvent> for Home {}

fn card_id(id: &str) -> ElementId {
    SharedString::from(format!("home-card-{id}")).into()
}

fn kind_label(file_type: Option<&str>, cx: &App) -> SharedString {
    match file_type {
        None | Some(NOTE_TYPE) => ui::t!(cx, library.fileTypes.mcanvas),
        Some(other) => other.to_uppercase().into(),
    }
}

pub(crate) fn read_cards(library: &Library, limit: usize, cx: &App) -> Vec<Card> {
    library
        .recents(limit)
        .into_iter()
        .filter_map(|slot| {
            let item = library.get(slot)?;
            let (id, name) = library.handles(slot)?;
            Some(Card {
                element: format!("home-card-{id}").into(),
                id: id.clone(),
                name: name.clone(),
                kind: kind_label(item.file_type, cx),
                glyph: glyph(item.file_type),
                note: item.file_type.is_none_or(|t| t == NOTE_TYPE),
                modified: item.modified_at,
                time: time_ago_short(cx, item.modified_at),
                tags: library.tags(slot).map(|t| format!("#{t}").into()).collect(),
            })
        })
        .collect()
}

impl Home {
    pub fn new(
        workspace: Entity<Workspace>,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let store = workspace.read(cx).library_store().clone();
        let thumbnails = thumbnails::global(cx);
        let focus = cx.focus_handle();
        let dialogs = cx.new(|_| Dialogs::new(store.clone(), focus.clone()));
        cx.observe(&store, |this, _, cx| {
            this.stale = true;
            cx.notify();
        })
        .detach();
        cx.observe(&thumbnails, |_, _, cx| cx.notify()).detach();
        cx.observe_in(&workspace, window, |this, _, window, cx| {
            this.on_workspace(window, cx)
        })
        .detach();
        // For the unavailable state's reason.
        cx.observe(&sync::global(cx), |_, _, cx| cx.notify())
            .detach();
        let mut this = Self {
            workspace,
            pane,
            store,
            thumbnails,
            dialogs,
            cards: Vec::new(),
            templates: Vec::new(),
            problem: None,
            stale: true,
            locale: "",
            menu: None,
            renaming: None,
            creating: false,
            focus,
            awaiting_focus: false,
            clock: None,
            repository: SharedRepositoryId::default(),
            covered: 0.,
        };
        // A new pane's file may already have failed to open.
        this.on_workspace(window, cx);
        this
    }

    fn on_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.read(cx);
        let focused = workspace.focused() == self.pane;
        let Some(state) = workspace.state_of(self.pane).cloned() else {
            return;
        };
        if workspace.current_of(self.pane).is_some() {
            self.end_rename(true, cx);
            self.menu = None;
            self.problem = None;
            self.dialogs.update(cx, |d, cx| d.clear(cx));
            return;
        }
        match state {
            OpenState::Failed(id, error) => {
                let name = self
                    .problem
                    .take()
                    .filter(|p| p.id == id)
                    .and_then(|p| p.name);
                self.problem = Some(Problem {
                    id,
                    name,
                    glyph: icons::FILE_QUESTION,
                    error,
                });
                self.stale = true;
                // The page's button takes the keys a note or a card had.
                if focused
                    && (window.focused(cx).is_none() || self.focus.contains_focused(window, cx))
                {
                    ui::focus(&BACK.into(), window, cx);
                }
            }
            // What is on screen stays while the next note is read.
            OpenState::Loading(_) => {}
            OpenState::Open(_) | OpenState::Closed => self.problem = None,
        }
        cx.notify();
    }

    /// Reads what the page lists, if it has changed.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let locale = ui::i18n::locale(cx);
        if !std::mem::replace(&mut self.stale, false) && self.locale == locale {
            return;
        }
        self.locale = locale;
        let store = self.store.read(cx);
        // Another repository's ids mean nothing here.
        if self.repository.changed(store.repository()) {
            self.menu = None;
            self.renaming = None;
            self.dialogs.update(cx, |d, cx| d.clear(cx));
        }
        let library = self.store.read(cx).library();
        self.cards = library
            .map(|l| read_cards(l, RECENT_LIMIT, cx))
            .unwrap_or_default();
        self.templates = library.map(templates).unwrap_or_default();
        if let (Some(problem), Some(library)) = (&mut self.problem, library)
            && let Some(slot) = library.slot(&problem.id)
            && let Some((_, name)) = library.handles(slot)
        {
            problem.name = Some(name.clone().into());
            let item = library.get(slot);
            if !matches!(problem.error, OpenError::Unsupported(_)) {
                problem.glyph = glyph(item.and_then(|i| i.file_type));
            }
        }
        let listed = |id: &str| self.cards.iter().any(|c| &*c.id == id);
        if self.renaming.as_ref().is_some_and(|r| !listed(&r.id)) {
            self.renaming = None;
        }
        if matches!(&self.menu, Some(Menu { target: Target::Card(id), .. }) if !listed(id)) {
            self.menu = None;
        }
        self.schedule_clock(cx);
    }

    fn schedule_clock(&mut self, cx: &mut Context<Self>) {
        let now = now_ms();
        let wait = self
            .cards
            .iter()
            .map(|c| refresh_interval(c.modified, now))
            .min();
        self.clock = wait.map(|wait| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| {
                    let mut changed = false;
                    for card in &mut this.cards {
                        let time = time_ago_short(cx, card.modified);
                        changed |= time != card.time;
                        card.time = time;
                    }
                    if changed {
                        cx.notify();
                    }
                    this.schedule_clock(cx);
                })
                .ok();
            })
        });
    }

    /// Takes the keys, on whatever the page is most likely wanted for.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh(cx);
        let state = self.store.read(cx).state(cx);
        self.awaiting_focus = self.problem.is_none() && state == LibraryState::Loading;
        let id: Option<ElementId> = if self.problem.is_some() {
            Some(BACK.into())
        } else {
            match state {
                LibraryState::Loading => None,
                LibraryState::SetupRequired | LibraryState::Unavailable => {
                    Some(SETTINGS.into())
                }
                LibraryState::Ready => Some(
                    self.cards
                        .first()
                        .map_or_else(|| NEW.into(), |c| card_id(&c.id)),
                ),
            }
        };
        match id {
            Some(id) => ui::focus(&id, window, cx),
            None => window.focus(&self.focus, cx),
        }
    }

    fn open(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace
            .update(cx, |w, cx| w.open_note(id, window, cx));
    }

    /// Unlike the sidebar, which only names a new note, the home page opens it.
    fn create(
        &mut self,
        template: Option<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.creating {
            return;
        }
        let base = ui::t!(cx, library.createNew.untitledCanvas);
        let Some(library) = self.store.read(cx).library() else {
            return ui::toast_error(ui::t!(cx, library.notReady), cx);
        };
        let name = library.unique_name(&base, None);
        let created = self.store.update(cx, |s, cx| match &template {
            None => s.create_note(&name, None, cx),
            Some(template) => s.create_from_template(template, &name, None, cx),
        });
        self.creating = true;
        cx.spawn_in(window, async move |this, cx| {
            let id = created.await;
            this.update_in(cx, |this, window, cx| {
                this.creating = false;
                // Unless something else was opened meanwhile.
                if let Some(id) = id
                    && this.workspace.read(cx).state_of(this.pane) == Some(&OpenState::Closed)
                {
                    this.open(&id, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn open_menu(
        &mut self,
        target: Target,
        at: Option<Point<Pixels>>,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_rename(true, cx);
        self.menu = Some(Menu { target, at });
        let first = self.entries(cx).first().map(|e| e.id.clone());
        focus_menu(MENU, first.filter(|_| keyboard), window);
        cx.notify();
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.menu.take().map(|m| m.target) {
            Some(Target::Card(id)) => ui::focus(&card_id(&id), window, cx),
            Some(Target::Templates) => ui::focus(&NEW.into(), window, cx),
            None => return,
        }
        cx.notify();
    }

    fn entries(&self, cx: &App) -> Vec<Entry> {
        match self.menu.as_ref().map(|m| &m.target) {
            Some(Target::Card(id)) => {
                let note = self.cards.iter().any(|c| c.id == *id && c.note);
                item_entries(false, note, cx)
            }
            Some(Target::Templates) => template_entries(self.templates.clone(), cx),
            None => Vec::new(),
        }
    }

    fn perform(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let id = match self.menu.as_ref().map(|m| &m.target) {
            Some(Target::Card(id)) => Some(id.clone()),
            _ => None,
        };
        self.close_menu(window, cx);
        match (act, id) {
            (Act::NewNote, _) => self.create(None, window, cx),
            (Act::FromTemplate(template), _) => self.create(Some(template), window, cx),
            (Act::Rename, Some(id)) => self.start_rename(&id, window, cx),
            (Act::Remove, Some(id)) => self.delete(&id, window, cx),
            (act, Some(id)) => self
                .dialogs
                .update(cx, |d, cx| d.perform(act, id.clone(), vec![id], window, cx)),
            _ => {}
        }
    }

    fn delete(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // The card that will take its place gets the keys.
        let at = self.cards.iter().position(|c| &*c.id == id);
        let next = at.and_then(|at| {
            let next = self.cards.get(at + 1);
            next.or_else(|| self.cards.get(at.checked_sub(1)?))
        });
        match next {
            Some(card) => ui::focus(&card_id(&card.id), window, cx),
            None => window.focus(&self.focus, cx),
        }
        self.store
            .update(cx, |s, cx| s.delete(vec![id.to_owned()], cx));
    }

    fn start_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.cards.iter().find(|c| &*c.id == id) else {
            return;
        };
        let (id, name) = (card.id.clone(), card.name.clone());
        self.renaming = Some(Renaming::start(id, name, window, cx, |this, cx| {
            this.end_rename(true, cx)
        }));
        cx.notify();
    }

    fn end_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        if commit {
            renaming.commit(&self.store, cx);
        }
        cx.notify();
    }

    fn menu_layer(&self, th: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let menu = self.menu.as_ref()?;
        let label = match &menu.target {
            Target::Card(id) => self
                .cards
                .iter()
                .find(|c| c.id == *id)
                .map(|c| c.name.clone().into()),
            Target::Templates => None,
        }
        .unwrap_or_else(|| ui::t!(cx, library.createNew.button));
        let entries = self.entries(cx);
        let items = entries
            .iter()
            .map(|e| (ElementId::from(e.id.clone()), e.label.clone()))
            .collect();
        let mut body = ui::named(ui::menu(th), Role::Menu, MENU, label)
            .max_h(px(320.))
            .overflow_y_scroll()
            .when(matches!(menu.target, Target::Templates), |b| {
                b.w(px(TEMPLATE_MENU_WIDTH))
            });
        for e in entries {
            let item = e.item(th, cx);
            let Then::Do(act) = e.then.clone() else {
                continue;
            };
            body =
                body.children(e.separator(th))
                    .child(item.on_click(cx.listener(move |this, _, window, cx| {
                        this.perform(act.clone(), window, cx)
                    })));
        }
        let me = cx.entity();
        let body = ui::menu_nav(body, MENU.into(), items, cx, {
            let me = me.clone();
            move |window, cx| me.update(cx, |this, cx| this.close_menu(window, cx))
        });
        Some(popup(
            menu.at,
            body.into_any_element(),
            move |window, cx| me.update(cx, |this, cx| this.close_menu(window, cx)),
        ))
    }
}

/// The surface every library card shares.
pub(crate) fn card_frame(
    element: SharedString,
    label: SharedString,
    th: &Theme,
    cx: &App,
) -> Stateful<Div> {
    let p = &th.tokens.palette;
    let shadows = |s: &[Shadow]| s.iter().map(Shadow::to_gpui).collect::<Vec<_>>();
    let ring = Shadow::ring(2., th.recipes.focus.color).to_gpui();
    let mut focused = shadows(&th.tokens.shadows.card);
    focused.push(ring);
    let lifted = shadows(&th.tokens.shadows.elevated);
    Theme::fade(
        ui::named(div(), Role::Button, element.clone(), label),
        &th.tokens.motion.smooth,
    )
    .track_focus(&ui::focus_handle(&element.into(), cx))
    .tab_index(0)
    .flex_1()
    .flex()
    .flex_col()
    .min_w_0()
    .rounded(th.tokens.radius.xl)
    .bg(p.card)
    .shadow(shadows(&th.tokens.shadows.card))
    .cursor_pointer()
    .hover_style(move |s| s.shadow(lifted).translate(point(px(0.), px(-3.))))
    .active_style(|s| s.scale(0.99))
    .focus_visible_style(move |s| s.shadow(focused))
}

/// The picture on a card, or the file's glyph until there is one.
pub(crate) fn card_thumb(
    image: Option<Arc<RenderImage>>,
    glyph: &'static str,
    height: f32,
    th: &Theme,
) -> Div {
    let p = &th.tokens.palette;
    let radius = th.tokens.radius.xl;
    div()
        .flex_none()
        .w_full()
        .h(px(height))
        .flex()
        .items_center()
        .justify_center()
        .rounded_t(radius)
        .bg(p.surface)
        .map(|d| match image {
            Some(image) => d.child(
                img(image)
                    .size_full()
                    .rounded_t(radius)
                    .object_fit(ObjectFit::Cover),
            ),
            None => d.child(icon(glyph, px(28.), p.muted)),
        })
}

pub(crate) fn card_body() -> Div {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(4.))
        .px(px(16.))
        .pt(px(12.))
        .pb(px(16.))
}

pub(crate) fn card_meta(kind: SharedString, time: SharedString, th: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            th.text(div(), &th.recipes.text.eyebrow)
                .min_w_0()
                .truncate()
                .child(SharedString::from(kind.to_uppercase())),
        )
        .child(
            th.text(div(), &th.recipes.text.mono)
                .flex_none()
                .text_size(px(11.))
                .text_color(th.tokens.palette.muted)
                .child(time),
        )
}

pub(crate) fn card_title(content: Div, th: &Theme) -> Div {
    th.text(content, &th.recipes.text.heading)
        .text_size(px(18.))
        .line_height(relative(1.3))
}

pub(crate) fn card_tags(tags: &[SharedString], th: &Theme) -> Option<Div> {
    let p = &th.tokens.palette;
    (!tags.is_empty()).then(|| {
        div()
            .flex()
            .flex_wrap()
            .gap(px(5.))
            .mt(px(8.))
            .children(tags.iter().map(|tag| {
                div()
                    .max_w_full()
                    .truncate()
                    .px(px(7.))
                    .py(px(1.))
                    .rounded(px(5.))
                    .bg(p.tag)
                    .text_color(p.tag_text)
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(tag.clone())
            }))
    })
}

/// A card's accessibility label: its name, then its tags.
pub(crate) fn card_label(name: &str, tags: &[SharedString]) -> SharedString {
    match tags.is_empty() {
        true => SharedString::from(name.to_owned()),
        false => format!("{name}, {}", tags.join(" ")).into(),
    }
}

/// The mock's page title.
pub(crate) fn display(id: &'static str, text: SharedString, th: &Theme, width: f32) -> Div {
    // The mock's `clamp(2.4rem, 1.7rem + 2.4vw, 3.5rem)`.
    let size = (27.2 + 0.024 * width).clamp(38.4, 56.);
    div().child(heading(id, 1, text.clone(), text).map(|d| {
        th.text(d, &th.recipes.text.display)
            .text_size(px(size))
            .line_height(relative(1.08))
    }))
}

/// The mock's solid button.
pub(crate) fn solid_button(
    id: &'static str,
    label: SharedString,
    glyph: Option<&'static str>,
    th: &Theme,
    cx: &App,
) -> Stateful<Div> {
    let p = &th.tokens.palette;
    let hover = p.primary_hi;
    ui::focusable(ui::named(div(), Role::Button, id, label.clone()), th)
        .track_focus(&ui::focus_handle(&id.into(), cx))
        .focus_visible_style({
            let ring = Shadow::ring(2., th.recipes.focus.color).to_gpui();
            move |s| s.shadow(vec![ring])
        })
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(42.))
        .px(px(20.))
        .rounded(th.tokens.radius.lg)
        .bg(p.primary)
        .text_color(p.on_primary)
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover_style(move |s| s.bg(hover))
        .active_style(|s| s.scale(0.97))
        .children(glyph.map(|g| icon(g, px(16.), p.on_primary)))
        .child(label)
}

/// The centred column the empty, setup and can't-open pages share.
fn blank_page(glyph: &'static str, th: &Theme) -> Div {
    let p = &th.tokens.palette;
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .px(px(16.))
        .py(px(64.))
        .text_center()
        .text_color(p.muted)
        .child(
            div()
                .flex_none()
                .size(px(56.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(th.tokens.radius.xxl)
                .bg(p.surface)
                .child(icon(glyph, px(26.), p.muted)),
        )
}

fn paragraph(text: impl Into<SharedString>) -> Div {
    div().w_full().max_w(px(340.)).child(text.into())
}

pub(crate) fn heading(
    id: &'static str,
    level: usize,
    text: SharedString,
    shown: impl IntoElement,
) -> Stateful<Div> {
    ui::named(div(), Role::Heading, id, text)
        .aria_level(level)
        .child(shown)
}

impl Home {
    fn settings_button(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        div().mt(px(14.)).child(
            solid_button(SETTINGS, ui::t!(cx, sidebar.openSettings), None, th, cx)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(HomeEvent::RepositorySettings))),
        )
    }

    fn empty(&self, th: &Theme, width: f32, cx: &mut Context<Self>) -> Div {
        let open = matches!(
            self.menu,
            Some(Menu {
                target: Target::Templates,
                ..
            })
        );
        let button = solid_button(
            NEW,
            ui::t!(cx, library.emptyState.cta),
            Some(icons::PLUS),
            th,
            cx,
        )
        .when(!self.templates.is_empty(), |b| b.aria_expanded(open))
        .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
            if this.templates.is_empty() {
                this.create(None, window, cx)
            } else {
                this.open_menu(Target::Templates, None, e.is_keyboard(), window, cx)
            }
        }));
        let menu = open.then(|| self.menu_layer(th, cx)).flatten();
        blank_page(icons::CANVAS, th)
            .child(div().mt(px(12.)).child(display(
                "home-title",
                ui::t!(cx, library.emptyState.title),
                th,
                width,
            )))
            .child(paragraph(ui::t!(cx, library.emptyState.description)))
            .child(
                div()
                    .mt(px(14.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(button)
                    // As wide as the menu, so that it opens centred.
                    .children(menu.map(|m| m.w(px(TEMPLATE_MENU_WIDTH)))),
            )
    }

    fn problem_page(&self, problem: &Problem, th: &Theme, cx: &mut Context<Self>) -> Div {
        let p = &th.tokens.palette;
        let (title, text, reason) = match &problem.error {
            OpenError::Unsupported(kind) => (
                ui::t!(cx, library.problem.unsupportedTitle),
                ui::t!(cx, library.problem.unsupported, kind = kind.to_uppercase()),
                None,
            ),
            OpenError::Missing => (
                ui::t!(cx, library.problem.missingTitle),
                ui::t!(cx, library.problem.missing),
                None,
            ),
            OpenError::Corrupt(reason) => (
                ui::t!(cx, library.problem.damagedTitle),
                ui::t!(cx, library.problem.damaged),
                Some(SharedString::from(reason.clone())),
            ),
            OpenError::NotReady => (
                ui::t!(cx, library.problem.notReadyTitle),
                ui::t!(cx, library.problem.notReady),
                None,
            ),
        };
        let name = problem.name.clone().map(|name| {
            div().mt(px(12.)).w_full().max_w(px(560.)).child(
                heading("home-problem-name", 1, name.clone(), name).map(|d| {
                    th.text(d, &th.recipes.text.display_compact)
                        .line_height(relative(1.2))
                }),
            )
        });
        let status = format!("{title}. {text}");
        blank_page(problem.glyph, th)
            .children(name)
            .child(
                ui::named(div(), Role::Status, "home-problem", status)
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_color(p.fg)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(paragraph(text))
                    .children(reason.map(|r| paragraph(r).text_size(px(11.)))),
            )
            .child(
                div().mt(px(14.)).child(
                    solid_button(
                        BACK,
                        ui::t!(cx, library.problem.back),
                        Some(icons::HOUSE),
                        th,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        let pane = this.pane;
                        this.workspace
                            .update(cx, |w, cx| w.show_home(pane, window, cx));
                        // Once the page is gone, onto what replaced it.
                        cx.defer_in(window, |this, window, cx| this.focus(window, cx));
                    })),
                ),
            )
    }

    fn card(
        &mut self,
        at: usize,
        width: f32,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pixels = (width * window.scale_factor()).round() as u32;
        let card = &self.cards[at];
        let id = card.id.clone();
        let image = self.thumbnails.update(cx, |t, cx| t.image(&id, pixels, cx));
        let thumb = card_thumb(image, card.glyph, (width * 10. / 16.).round(), th);
        let renaming = self.renaming.as_ref().filter(|r| r.id == id);
        let title = match renaming {
            Some(renaming) => renaming
                .field(
                    "home-rename",
                    "home-rename-text",
                    card.name.clone().into(),
                    th,
                )
                .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                    cx.stop_propagation();
                    this.end_rename_from_keys(true, window, cx);
                }))
                .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                    cx.stop_propagation();
                    this.end_rename_from_keys(false, window, cx);
                }))
                // A click in the field is not a click on the card.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            None => div()
                .truncate()
                .child(SharedString::from(card.name.clone())),
        };
        let title = card_title(title, th);
        let meta = card_meta(card.kind.clone(), card.time.clone(), th);
        let tags = card_tags(&card.tags, th);
        let label = card_label(&card.name, &card.tags);
        let element = card.element.clone();
        let (click, right, keys) = (id.clone(), id.clone(), id.clone());
        let body = card_frame(element, label, th, cx)
            .child(thumb)
            .child(card_body().child(meta).child(title).children(tags))
            // A pointer press must neither take focus nor, during a rename, open the card.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.prevent_default();
                    this.end_rename(true, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    let target = Target::Card(right.clone());
                    this.open_menu(target, Some(e.position), false, window, cx);
                }),
            )
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                let k = &e.keystroke;
                if (k.key == "f10" && k.modifiers.shift) || k.key == "menu" {
                    cx.stop_propagation();
                    this.open_menu(Target::Card(keys.clone()), None, true, window, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.renaming.is_none() {
                    this.open(&click, window, cx);
                }
            }));
        let menu = matches!(
            &self.menu,
            Some(Menu { target: Target::Card(at), at: None }) if *at == id
        )
        .then(|| self.menu_layer(th, cx))
        .flatten();
        let item = ui::named(
            div(),
            Role::ListItem,
            SharedString::from(format!("home-item-{id}")),
            self.cards[at].name.clone(),
        )
        .flex()
        .flex_col()
        .flex_none()
        .w(px(width))
        .child(body)
        .children(menu);
        let enter = SharedString::from(format!("home-enter-{id}"));
        ui::enter_after(item, enter, STAGGER * at as u32, th, window, cx).into_any_element()
    }

    fn end_rename_from_keys(
        &mut self,
        commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.renaming.as_ref().map(|r| card_id(&r.id));
        self.end_rename(commit, cx);
        if let Some(id) = id {
            ui::focus(&id, window, cx);
        }
    }

    fn recent(
        &mut self,
        width: f32,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        // The mock's page padding, `clamp(.., 4vw, 52px)`.
        let window_width = window.viewport_size().width.as_f32();
        let side = (0.04 * window_width).clamp(18., 52.);
        let top = (0.04 * window_width).clamp(28., 52.);
        let room = (width - 2. * side).max(0.);
        let columns = ((room + GAP) / (CARD_MIN + GAP)).floor().max(1.);
        let card = ((room - GAP * (columns - 1.)) / columns).floor();
        let label = ui::t!(cx, library.recentlyOpened);
        let cards: Vec<AnyElement> = (0..self.cards.len())
            .map(|at| self.card(at, card, th, window, cx))
            .collect();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .px(px(side))
            .pt(px(top))
            .pb(px(64.))
            .child(display(
                "home-title",
                ui::t!(cx, library.title),
                th,
                window_width,
            ))
            .child(
                div().mt(px(44.)).mb(px(16.)).child(
                    heading(
                        "home-recent-title",
                        2,
                        label.clone(),
                        SharedString::from(label.to_uppercase()),
                    )
                    .map(|d| th.text(d, &th.recipes.text.eyebrow)),
                ),
            )
            .child(
                ui::named(div(), Role::List, "home-recent", label)
                    .flex()
                    .flex_wrap()
                    .gap(px(GAP))
                    .children(cards),
            )
    }
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(cx);
        let th = Theme::get(cx);
        let p = &th.tokens.palette;
        let width = window.viewport_size().width.as_f32() - self.covered;
        let state = self.store.read(cx).state(cx);
        if self.awaiting_focus && state != LibraryState::Loading {
            cx.defer_in(window, |this, window, cx| {
                if std::mem::take(&mut this.awaiting_focus) && this.focus.is_focused(window) {
                    this.focus(window, cx);
                }
            });
        }
        let content: Option<AnyElement> =
            if let Some(problem) = &self.problem {
                Some(self.problem_page(problem, &th, cx).into_any_element())
            } else {
                match state {
                    // Nothing, so nothing flashes before the library is known.
                    LibraryState::Loading => None,
                    LibraryState::SetupRequired => Some(
                        blank_page(icons::CANVAS, &th)
                            .child(div().mt(px(12.)).child(paragraph(ui::t!(
                                cx,
                                library.explorerTree.repositorySetupRequired
                            ))))
                            .child(self.settings_button(&th, cx))
                            .into_any_element(),
                    ),
                    LibraryState::Unavailable => {
                        let error = sync::global(cx).read(cx).status().last_error.clone();
                        Some(
                            blank_page(icons::CIRCLE_ALERT, &th)
                                .child(div().mt(px(12.)).text_color(p.fg).child(paragraph(
                                    ui::t!(cx, library.explorerTree.unavailable),
                                )))
                                .children(error.map(paragraph))
                                .child(self.settings_button(&th, cx))
                                .into_any_element(),
                        )
                    }
                    LibraryState::Ready if self.cards.is_empty() => {
                        Some(self.empty(&th, width, cx).into_any_element())
                    }
                    LibraryState::Ready => {
                        Some(self.recent(width, &th, window, cx).into_any_element())
                    }
                }
            };
        // A card's own menu is drawn under it; the others open where the pointer was.
        let menu = matches!(&self.menu, Some(Menu { at: Some(_), .. }))
            .then(|| self.menu_layer(&th, cx))
            .flatten();
        ui::named(div(), Role::Main, "home", ui::t!(cx, tabBar.library))
            .track_focus(&self.focus)
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .bg(p.page)
            .font_family(th.tokens.fonts.ui.clone())
            .text_size(px(13.))
            .text_color(p.fg)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_rename(true, cx)),
            )
            .children(content)
            .children(menu)
            .child(self.dialogs.clone())
    }
}
