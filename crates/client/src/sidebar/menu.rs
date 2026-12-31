//! The context menus, which the header's New button shares.

use super::*;
use myelin_core::repository::{NodeKind, library::Item};

const MENU: &str = "sidebar-menu";
/// Tauri's folder colours. The first is the default, stored as no colour.
const FOLDER_COLORS: [&str; 8] = [
    "#fbbf24", "#ef4444", "#f97316", "#22c55e", "#14b8a6", "#3b82f6", "#8b5cf6", "#ec4899",
];

#[derive(Clone)]
pub(super) enum Target {
    /// The explorer's empty space.
    Empty,
    /// The header's New button.
    Header,
    Row(Arc<str>),
    /// A card among the page's recent notes, which may not be in the rows.
    Recent(Arc<str>),
}

pub(super) struct Menu {
    pub(super) target: Target,
    /// `None` opens it where it is drawn.
    at: Option<Point<Pixels>>,
    /// Submenus, outermost first.
    open: Vec<Level>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Level {
    New,
    FromTemplate,
    Color,
}

#[derive(Clone)]
pub(crate) enum Act {
    NewNote(Source),
    NewFolder,
    NewTemplate,
    ImportTemplates,
    Rename,
    Move,
    Tags,
    SaveTemplate,
    ExportTemplate,
    Remove,
    Color(Option<&'static str>, Option<Arc<str>>),
}

#[derive(Clone)]
pub(crate) enum Then {
    Do(Act),
    Open(Level),
}

pub(crate) struct Entry {
    pub(crate) id: SharedString,
    glyph: &'static str,
    pub(crate) label: SharedString,
    pub(crate) then: Then,
    /// A destructive action, set apart from the rest.
    danger: bool,
    separated: bool,
}

impl Entry {
    pub(crate) fn item(&self, th: &Theme, cx: &App) -> gpui::Stateful<Div> {
        let (id, label) = (self.id.clone(), self.label.clone());
        match self.danger {
            true => ui::menu_item_danger(id, self.glyph, label, th, cx),
            false => ui::menu_item(id, self.glyph, label, th, cx),
        }
    }

    pub(crate) fn separator(&self, th: &Theme) -> Option<Div> {
        self.separated.then(|| menu_separator(th))
    }
}

pub(crate) fn menu_separator(th: &Theme) -> Div {
    div()
        .flex_none()
        .h(px(1.))
        .mx(px(4.))
        .my(px(4.))
        .bg(th.tokens.palette.border)
}

/// Marks `item` as one with a submenu, which shows while `open`.
pub(crate) fn opens_submenu(
    item: gpui::Stateful<Div>,
    open: bool,
    th: &Theme,
) -> gpui::Stateful<Div> {
    let chevron = icon(icons::CHEVRON_RIGHT, px(13.), th.tokens.palette.muted);
    item.aria_expanded(open)
        .child(div().flex_1())
        .child(chevron)
}

/// Puts a submenu beside its item, which must be in a positioned box with it. `depth` is 0 for the first.
pub(crate) fn flyout(body: AnyElement, depth: usize) -> Div {
    let placed = anchored().snap_to_window_with_margin(px(8.)).child(body);
    div()
        .absolute()
        .top(px(-6.))
        .left_full()
        .child(deferred(placed).priority(2 + depth))
}

fn entry(
    id: impl Into<SharedString>,
    glyph: &'static str,
    label: SharedString,
    then: Then,
) -> Entry {
    Entry {
        id: id.into(),
        glyph,
        label,
        then,
        danger: false,
        separated: false,
    }
}

fn level_id(level: Option<Level>) -> &'static str {
    match level {
        None => MENU,
        Some(Level::New) => "sidebar-menu-new-items",
        Some(Level::FromTemplate) => "sidebar-menu-templates",
        Some(Level::Color) => "sidebar-menu-colors",
    }
}

/// The templates a new note can start from.
pub(crate) fn templates(library: &Library) -> Vec<(Arc<str>, SharedString)> {
    library
        .templates()
        .into_iter()
        .filter(|&s| {
            library
                .get(s)
                .is_some_and(|i| i.file_type == Some(NOTE_TYPE))
        })
        .filter_map(|s| library.handles(s))
        .map(|(id, name)| (id.clone(), name.clone().into()))
        .collect()
}

/// A blank canvas, then one from each template.
pub(crate) fn template_entries(
    templates: Vec<(Arc<str>, SharedString)>,
    cx: &App,
) -> Vec<Entry> {
    let mut out = vec![entry(
        "sidebar-new-blank",
        icons::CANVAS,
        ui::t!(cx, library.templates.blankCanvas),
        Then::Do(Act::NewNote(Source::Blank)),
    )];
    for (i, (id, name)) in templates.into_iter().enumerate() {
        out.push(Entry {
            separated: i == 0,
            ..entry(
                format!("sidebar-new-template-{id}"),
                icons::PAGE,
                name,
                Then::Do(Act::NewNote(Source::Template(id))),
            )
        });
    }
    out
}

/// What the templates folder offers in place of a folder's menu.
fn templates_folder_entries(cx: &App) -> Vec<Entry> {
    vec![
        entry(
            "sidebar-menu-new-template",
            icons::PLUS,
            ui::t!(cx, library.templates.newTemplate),
            Then::Do(Act::NewTemplate),
        ),
        entry(
            "sidebar-menu-import-template",
            icons::IMPORT,
            ui::t!(cx, library.templates.importTemplate),
            Then::Do(Act::ImportTemplates),
        ),
    ]
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ItemKind {
    Folder,
    Note,
    Template,
    /// A file that isn't a canvas.
    Other,
}

/// The menu of a folder or file, wherever it is listed.
pub(crate) fn item_entries(kind: ItemKind, cx: &App) -> Vec<Entry> {
    let mut out = Vec::new();
    if kind == ItemKind::Folder {
        out.push(entry(
            "sidebar-menu-new",
            icons::PLUS,
            ui::t!(cx, library.createNew.button),
            Then::Open(Level::New),
        ));
    }
    out.extend([
        entry(
            "sidebar-menu-rename",
            icons::PENCIL,
            ui::t!(cx, library.itemMenu.rename),
            Then::Do(Act::Rename),
        ),
        entry(
            "sidebar-menu-move",
            icons::FOLDER_INPUT,
            ui::t!(cx, library.itemMenu.moveTo),
            Then::Do(Act::Move),
        ),
        entry(
            "sidebar-menu-tags",
            icons::TAG,
            ui::t!(cx, library.itemMenu.manageTags),
            Then::Do(Act::Tags),
        ),
    ]);
    out.extend(match kind {
        ItemKind::Folder => Some(entry(
            "sidebar-menu-color",
            icons::PALETTE,
            ui::t!(cx, library.itemMenu.color),
            Then::Open(Level::Color),
        )),
        ItemKind::Note => Some(entry(
            "sidebar-menu-save-template",
            icons::TEMPLATE,
            ui::t!(cx, library.templates.saveAsTemplate),
            Then::Do(Act::SaveTemplate),
        )),
        ItemKind::Template => Some(entry(
            "sidebar-menu-export-template",
            icons::DOWNLOAD,
            ui::t!(cx, library.templates.exportTemplate),
            Then::Do(Act::ExportTemplate),
        )),
        ItemKind::Other => None,
    });
    out.push(Entry {
        danger: true,
        separated: true,
        ..entry(
            "sidebar-menu-remove",
            icons::TRASH,
            ui::t!(cx, library.itemMenu.remove),
            Then::Do(Act::Remove),
        )
    });
    out
}

/// Focuses the menu `menu`, or its first entry when the keyboard opened it.
pub(crate) fn focus_menu(menu: &'static str, first: Option<SharedString>, window: &mut Window) {
    let focus = first.map_or_else(|| ElementId::from(menu), ElementId::from);
    // The menu has to be drawn before it can take focus.
    window.on_next_frame(move |window, cx| ui::focus(&focus, window, cx));
}

/// A menu over a backdrop that takes the click closing it. `None` puts it under whatever holds it.
pub(crate) fn popup(
    at: Option<Point<Pixels>>,
    body: AnyElement,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let placed = match at {
        Some(at) => anchored().position(at),
        None => anchored().offset(point(px(0.), px(4.))),
    };
    popup_at(placed, body, close)
}

/// `popup` with its place given.
pub(crate) fn popup_at(
    placed: gpui::Anchored,
    body: AnyElement,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let close = Rc::new(close);
    let close_right = close.clone();
    let backdrop = div()
        .size(px(10_000.))
        .occlude()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            close(window, cx);
        })
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            cx.stop_propagation();
            close_right(window, cx);
        });
    let placed = placed.snap_to_window_with_margin(px(8.));
    div()
        .child(deferred(
            anchored().position(point(px(0.), px(0.))).child(backdrop),
        ))
        .child(deferred(placed.child(body)).priority(1))
}

impl Sidebar {
    fn row(&self, id: &str) -> Option<&TreeRow> {
        self.tree.rows().get(self.tree.index_of(id)?)
    }

    fn item<'a>(&self, id: &str, cx: &'a App) -> Option<Item<'a>> {
        let library = self.store.read(cx).library()?;
        library.get(library.slot(id)?)
    }

    fn create_entries(&self, cx: &App) -> Vec<Entry> {
        let mut out = vec![entry(
            "sidebar-new-note",
            icons::CANVAS,
            ui::t!(cx, library.createNew.canvas),
            Then::Do(Act::NewNote(Source::FolderDefault)),
        )];
        let library = self.store.read(cx).library();
        if library.is_some_and(|l| !templates(l).is_empty()) {
            out.push(entry(
                "sidebar-new-from-template",
                icons::TEMPLATE,
                ui::t!(cx, library.templates.fromTemplate),
                Then::Open(Level::FromTemplate),
            ));
        }
        out.push(entry(
            "sidebar-new-folder",
            icons::FOLDER_PLUS,
            ui::t!(cx, library.createNew.folder),
            Then::Do(Act::NewFolder),
        ));
        out
    }

    fn row_entries(&self, id: &str, cx: &App) -> Vec<Entry> {
        let item = self.item(id, cx);
        if id == TEMPLATES_PLACEHOLDER || item.as_ref().is_some_and(|i| i.is_templates_root) {
            return templates_folder_entries(cx);
        }
        let Some(item) = item else {
            return Vec::new();
        };
        let canvas = item.file_type == Some(NOTE_TYPE);
        let kind = match item.kind {
            NodeKind::Folder => ItemKind::Folder,
            NodeKind::File if canvas && item.is_template => ItemKind::Template,
            NodeKind::File if canvas => ItemKind::Note,
            NodeKind::File => ItemKind::Other,
        };
        item_entries(kind, cx)
    }

    fn entries(&self, level: Option<Level>, cx: &App) -> Vec<Entry> {
        let Some(menu) = &self.menu else {
            return Vec::new();
        };
        match level {
            None => match &menu.target {
                Target::Empty | Target::Header if self.in_templates(cx) => {
                    templates_folder_entries(cx)
                }
                Target::Empty | Target::Header => self.create_entries(cx),
                Target::Row(id) | Target::Recent(id) => self.row_entries(id, cx),
            },
            Some(Level::New) => self.create_entries(cx),
            Some(Level::FromTemplate) => {
                let library = self.store.read(cx).library();
                template_entries(library.map(templates).unwrap_or_default(), cx)
            }
            Some(Level::Color) => Vec::new(),
        }
    }

    pub(super) fn open_menu(
        &mut self,
        target: Target,
        at: Option<Point<Pixels>>,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_rename(true, cx);
        if let Target::Row(id) = &target
            && let Some(at) = self.tree.index_of(id)
        {
            self.tree.focus_row(at);
        }
        self.menu = Some(Menu {
            target,
            at,
            open: Vec::new(),
        });
        let first = self.entries(None, cx).first().map(|e| e.id.clone());
        focus_menu(MENU, first.filter(|_| keyboard), window);
        cx.notify();
    }

    /// Opens the menu for the keyboard's row, beneath it.
    pub(super) fn open_cursor_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.scroll.0.borrow().base_handle.clone();
        let (list, offset) = (handle.bounds(), handle.offset().y);
        let cursor = self.tree.cursor_index().and_then(|at| {
            let row = self.tree.rows().get(at)?;
            Some((at, row.id.clone(), row.depth))
        });
        let (target, at) = match cursor {
            Some((index, id, depth)) => {
                self.reveal_cursor();
                let below = list.top() + offset + px(ROW_HEIGHT * (index + 1) as f32);
                let at = point(
                    list.left() + px(PADDING + f32::from(depth) * INDENT),
                    below.max(list.top() + px(ROW_HEIGHT)).min(list.bottom()),
                );
                (Target::Row(id), at)
            }
            None => (Target::Empty, list.origin),
        };
        self.open_menu(target, Some(at), true, window, cx);
    }

    pub(super) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.take() else {
            return;
        };
        match menu.target {
            Target::Header => ui::focus(&NEW.into(), window, cx),
            _ => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    fn open_level(
        &mut self,
        depth: usize,
        level: Level,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = &mut self.menu else { return };
        menu.open.truncate(depth);
        menu.open.push(level);
        if keyboard {
            let first: Option<ElementId> = match level {
                Level::Color => Some(color_id(FOLDER_COLORS[0]).into()),
                _ => self
                    .entries(Some(level), cx)
                    .first()
                    .map(|e| e.id.clone().into()),
            };
            if let Some(first) = first {
                window.on_next_frame(move |window, cx| ui::focus(&first, window, cx));
            }
        }
        cx.notify();
    }

    /// Closes the submenu at `depth` and returns focus to the item that opened it.
    fn close_level(&mut self, depth: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(level) = self
            .menu
            .as_ref()
            .and_then(|m| m.open.get(depth - 1))
            .copied()
        else {
            return;
        };
        if let Some(menu) = &mut self.menu {
            menu.open.truncate(depth - 1);
        }
        let outer = depth
            .checked_sub(2)
            .and_then(|i| self.menu.as_ref()?.open.get(i).copied());
        let trigger = self
            .entries(outer, cx)
            .into_iter()
            .find(|e| matches!(e.then, Then::Open(l) if l == level));
        if let Some(trigger) = trigger {
            ui::focus(&trigger.id.into(), window, cx);
        }
        cx.notify();
    }

    fn perform(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &self.menu else { return };
        let id = match &menu.target {
            Target::Row(id) | Target::Recent(id) => Some(id.clone()),
            _ => None,
        };
        let recent = matches!(menu.target, Target::Recent(_));
        self.close_menu(window, cx);
        let parent = match &id {
            Some(id) => self
                .item(id, cx)
                .is_some_and(|i| i.kind == NodeKind::Folder)
                .then(|| id.clone()),
            // The page's New button makes things in the folder on screen.
            None => self.page.folder(),
        };
        match (act, id) {
            (Act::NewNote(source), _) => self.create(New::Note(source), parent, window, cx),
            (Act::NewFolder, _) => self.create(New::Folder, parent, window, cx),
            (Act::NewTemplate, _) => self.new_template(window, cx),
            (Act::ImportTemplates, _) => self.import_templates(cx),
            (Act::Rename, Some(id)) if recent => {
                if let Some(card) = self.page.recents.iter().find(|c| c.id == id) {
                    let name = card.name.clone();
                    self.begin_rename(id, name, true, window, cx);
                }
            }
            (Act::Rename, Some(id)) => self.start_rename(&id, window, cx),
            (Act::Remove, Some(id)) => {
                let ids = self.tree.targets(&id);
                self.delete_ids(ids, window, cx);
            }
            (Act::Color(color, custom), Some(id)) => {
                let color = custom.as_deref().or(color);
                self.store
                    .update(cx, |s, cx| s.set_folder_color(&id, color, cx));
            }
            (act, Some(id)) => {
                let ids = self.tree.targets(&id);
                self.dialogs
                    .update(cx, |d, cx| d.perform(act, id, ids, window, cx));
            }
            _ => {}
        }
    }

    pub(super) fn menu_layer(
        &self,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let at = self.menu.as_ref()?.at;
        let body = self.menu_level(0, th, cx);
        let me = cx.entity();
        Some(popup(at, body, move |window, cx| {
            me.update(cx, |this, cx| this.close_menu(window, cx))
        }))
    }

    fn menu_level(&self, depth: usize, th: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let level = depth
            .checked_sub(1)
            .and_then(|i| self.menu.as_ref()?.open.get(i).copied());
        if level == Some(Level::Color) {
            return self.color_menu(depth, th, cx);
        }
        let id = level_id(level);
        let entries = self.entries(level, cx);
        let label = match self.menu.as_ref().map(|m| &m.target) {
            Some(Target::Row(id) | Target::Recent(id)) => {
                let library = self.store.read(cx).library();
                library.and_then(|l| {
                    let slot = l.slot(id)?;
                    Some(match l.get(slot)?.is_templates_root {
                        true => ui::t!(cx, library.templates.title),
                        false => l.handles(slot)?.1.clone().into(),
                    })
                })
            }
            _ => None,
        }
        .unwrap_or_else(|| ui::t!(cx, library.createNew.button));
        let items = entries
            .iter()
            .map(|e| (ElementId::from(e.id.clone()), e.label.clone()))
            .collect();
        let subs: Vec<(SharedString, Level)> = entries
            .iter()
            .filter_map(|e| match e.then {
                Then::Open(level) => Some((e.id.clone(), level)),
                Then::Do(_) => None,
            })
            .collect();
        let mut menu = ui::menu(th).id(id).role(Role::Menu).aria_label(label);
        for e in entries {
            menu = menu.children(e.separator(th));
            let item = e.item(th, cx);
            let sub = match e.then {
                Then::Open(level) => Some(level),
                Then::Do(_) => None,
            };
            let open = sub.is_some()
                && self
                    .menu
                    .as_ref()
                    .is_some_and(|m| m.open.get(depth).copied() == sub);
            let then = e.then.clone();
            let item = item
                .when(sub.is_some(), |d| opens_submenu(d, open, th))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    match then.clone() {
                        Then::Do(act) => this.perform(act, window, cx),
                        Then::Open(level) => {
                            this.open_level(depth, level, event.is_keyboard(), window, cx)
                        }
                    }
                }));
            let flyout = open.then(|| flyout(self.menu_level(depth + 1, th, cx), depth));
            menu = menu.child(
                div()
                    .flex()
                    .flex_col()
                    .relative()
                    .on_mouse_move(cx.listener(move |this, _, window, cx| {
                        let Some(open) = this.menu.as_ref().map(|m| &m.open) else {
                            return;
                        };
                        match sub {
                            Some(level) if open.get(depth) != Some(&level) => {
                                this.open_level(depth, level, false, window, cx)
                            }
                            None if open.len() > depth => {
                                if let Some(menu) = &mut this.menu {
                                    menu.open.truncate(depth);
                                }
                                cx.notify();
                            }
                            _ => {}
                        }
                    }))
                    .child(item)
                    .children(flyout),
            );
        }
        let me = cx.entity();
        let menu = menu.when(level == Some(Level::FromTemplate), |d| {
            d.max_h(px(320.)).overflow_y_scroll()
        });
        ui::menu_nav(menu, id.into(), items, cx, move |window, cx| {
            me.update(cx, |this, cx| match depth {
                0 => this.close_menu(window, cx),
                _ => this.close_level(depth, window, cx),
            })
        })
        .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
            match e.keystroke.key.as_str() {
                "right" => {
                    let focused = subs.iter().find(|(id, _)| {
                        ui::focus_handle(&id.clone().into(), cx).is_focused(window)
                    });
                    if let Some(&(_, level)) = focused {
                        cx.stop_propagation();
                        this.open_level(depth, level, true, window, cx);
                    }
                }
                "left" if depth > 0 => {
                    cx.stop_propagation();
                    this.close_level(depth, window, cx);
                }
                _ => {}
            }
        }))
        .into_any_element()
    }

    fn color_menu(&self, depth: usize, th: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let current = match self.menu.as_ref().map(|m| &m.target) {
            Some(Target::Row(id)) => self.row(id).and_then(|r| r.color),
            _ => None,
        }
        .or_else(|| ui::color_picker::parse_hex(FOLDER_COLORS[0]));
        // Colours added in the old app; adding and removing them isn't ported.
        let custom: Vec<Arc<str>> = sync::global(cx)
            .read(cx)
            .settings()
            .and_then(|s| s.colors.get("folder")?.as_array())
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .filter(|c| !FOLDER_COLORS.contains(c))
            .filter(|c| ui::color_picker::parse_hex(c).is_some())
            .map(Into::into)
            .collect();
        let swatches: Vec<(SharedString, Act, [u8; 3])> = FOLDER_COLORS
            .iter()
            .enumerate()
            .filter_map(|(i, &hex)| {
                let act = Act::Color((i > 0).then_some(hex), None);
                Some((color_id(hex), act, ui::color_picker::parse_hex(hex)?))
            })
            .chain(custom.into_iter().filter_map(|hex| {
                let rgb = ui::color_picker::parse_hex(&hex)?;
                Some((color_id(&hex), Act::Color(None, Some(hex)), rgb))
            }))
            .collect();
        let id = level_id(Some(Level::Color));
        let label = ui::t!(cx, library.itemMenu.color);
        let ids: Vec<ElementId> = swatches.iter().map(|s| s.0.clone().into()).collect();
        let items = swatches
            .iter()
            .map(|(id, ..)| (ElementId::from(id.clone()), label.clone()))
            .collect();
        let layout = Layout::get(cx);
        let mut menu = ui::menu(th)
            .id(id)
            .role(Role::Menu)
            .aria_label(label.clone())
            .flex_row()
            .flex_wrap()
            .gap(px(6.))
            .p(px(10.))
            .min_w_0()
            .w(px(142.));
        for (id, act, rgb) in swatches {
            let hex = ui::color_picker::to_hex(rgb);
            menu =
                menu.child(
                    ui::controls::swatch(
                        id.clone(),
                        hex,
                        ui::color_picker::srgb(rgb),
                        current == Some(rgb),
                        th,
                        layout,
                    )
                    .role(Role::MenuItemRadio)
                    .track_focus(&ui::focus_handle(&id.into(), cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.perform(act.clone(), window, cx)
                    })),
                );
        }
        let me = cx.entity();
        ui::menu_nav(menu, id.into(), items, cx, move |window, cx| {
            me.update(cx, |this, cx| this.close_level(depth, window, cx))
        })
        .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
            let at = ids
                .iter()
                .position(|id| ui::focus_handle(id, cx).is_focused(window));
            match (e.keystroke.key.as_str(), at) {
                ("left", Some(0) | None) => this.close_level(depth, window, cx),
                ("left", Some(at)) => ui::focus(&ids[at - 1], window, cx),
                ("right", Some(at)) => ui::focus(&ids[(at + 1) % ids.len()], window, cx),
                _ => return,
            }
            cx.stop_propagation();
        }))
        .into_any_element()
    }
}

fn color_id(hex: &str) -> SharedString {
    format!("sidebar-color-{}", hex.trim_start_matches('#')).into()
}
