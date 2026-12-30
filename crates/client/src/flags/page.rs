use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Arc,
};

use editor::{Used, blocks::flag};
use gpui::{
    Anchor, AnyElement, App, ClickEvent, ColorExt as _, Context, Div, ElementId, Entity,
    FocusHandle, Focusable as _, FontWeight, KeyDownEvent, ListAlignment, ListState,
    MouseButton, MouseDownEvent, Pixels, Point, Render, Role, SharedString, Stateful, Task,
    Toggled, Window, anchored, deferred, div, list, point, prelude::*, px,
};
use gpui_elements::editable_text::{
    EditableTextState, StringStorage, TextChanged,
    actions::{Enter, Escape},
    text_input,
};
use myelin_core::{
    block::BlockId,
    doc::FlagEdit,
    repository::{NoteFlag, library::Slot},
};
use ui::{Layout, Theme, icon, icons};

use super::tree::{FlagTree, FlagsFilter, Row};
use crate::{
    home::{display, solid_button},
    sidebar::{Renaming, focus_menu, next_sort, popup, popup_at, sort_name},
    store::{LibraryState, LibraryStore, SharedRepositoryId},
    sync::{self, RepoEvent},
    workspace::Workspace,
};

const MAX_WIDTH: f32 = 860.;
/// The checkbox and the gap after it, so a row's checkbox starts under its group's chevron.
const INDENT: f32 = 26.;
const MENU: &str = "flags-menu";
const TYPES_MENU: &str = "flags-menu-types";
const RENAME: &str = "flags-menu-rename";
const CHANGE_TYPE: &str = "flags-menu-type";
const DELETE: &str = "flags-menu-delete";
const BULK_TYPE: &str = "flags-bulk-type";

/// The note and the flag in it, since copies of a note repeat its flags' ids.
type Key = (String, BlockId);

/// Notes whose flags have to be read again.
enum Notes {
    All,
    Some(HashSet<String>),
}

enum Target {
    Flag(Key),
    Selected,
}

struct Menu {
    target: Target,
    /// `None` opens it at what it belongs to.
    at: Option<Point<Pixels>>,
    /// Whether the submenu of types is open.
    types: bool,
}

struct Removal {
    id: String,
    name: String,
    used: Used,
}

pub struct FlagsPage {
    workspace: Entity<Workspace>,
    store: Entity<LibraryStore>,
    repository: SharedRepositoryId,
    flags: Vec<NoteFlag>,
    unread: Vec<String>,
    loaded: bool,
    failed: bool,
    pending: Option<Notes>,
    loading: Option<Task<()>>,
    types: Vec<flag::FlagType>,
    tree: FlagTree,
    /// Something `tree` is made from changed.
    stale: bool,
    closed: HashSet<Arc<str>>,
    selected: HashMap<String, HashSet<BlockId>>,
    search: Entity<EditableTextState>,
    menu: Option<Menu>,
    renaming: Option<(BlockId, Renaming)>,
    /// The type just added, and the field for its name.
    naming: Option<(String, Entity<EditableTextState>)>,
    /// Kept while its dialog fades, as is `removal`.
    deleting: Vec<Key>,
    deleting_open: bool,
    removal: Option<Removal>,
    removal_open: bool,
    focus: FocusHandle,
    list: ListState,
}

fn row_id((canvas, id): &Key) -> ElementId {
    SharedString::from(format!("flags-row-{canvas}/{id}")).into()
}

fn type_chip_id(id: &str) -> SharedString {
    format!("flags-type-{id}").into()
}

fn key(flag: &NoteFlag) -> Key {
    (flag.canvas.clone(), flag.id)
}

fn tint(kind: &flag::FlagType) -> gpui::Hsla {
    ui::color_picker::srgb(flag::color(std::slice::from_ref(kind), &kind.id))
}

fn toggled(selected: usize, of: usize) -> Toggled {
    match selected {
        0 => Toggled::False,
        n if n == of => Toggled::True,
        _ => Toggled::Mixed,
    }
}

impl FlagsPage {
    pub fn new(
        workspace: Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let store = workspace.read(cx).library_store().clone();
        let query = cx.default_global::<FlagsFilter>().query.clone();
        let search =
            cx.new(|cx| EditableTextState::new(StringStorage::from(query.as_str()), cx));
        cx.subscribe(&search, |this, search, _: &TextChanged, cx| {
            let typed = search.read(cx).as_str().to_owned();
            this.filter(cx, |f| f.query = typed);
        })
        .detach();
        // Another pane may show the same page.
        cx.observe_global_in::<FlagsFilter>(window, |this, _, cx| {
            let query = cx.global::<FlagsFilter>().query.clone();
            if this.search.read(cx).as_str() != query {
                this.search.update(cx, |s, cx| s.emplace(&query, cx));
            }
            this.stale = true;
            cx.notify();
        })
        .detach();
        cx.observe(&store, |this, _, cx| {
            this.stale = true;
            cx.notify();
        })
        .detach();
        cx.subscribe(&sync::global(cx), |this, _, event: &RepoEvent, cx| {
            let RepoEvent::Changed(delta) = event else {
                return;
            };
            if delta.full {
                return this.request(Notes::All, cx);
            }
            let touched = delta.upserted.iter().map(|n| &n.id);
            let touched: HashSet<String> = touched
                .chain(&delta.removed)
                .chain(&delta.content)
                .cloned()
                .collect();
            if !touched.is_empty() {
                this.request(Notes::Some(touched), cx);
            }
        })
        .detach();
        flag::observe(cx);
        cx.observe_global::<editor::Insets>(|_, cx| cx.notify())
            .detach();
        Self {
            workspace,
            store,
            repository: SharedRepositoryId::default(),
            flags: Vec::new(),
            unread: Vec::new(),
            loaded: false,
            failed: false,
            pending: None,
            loading: None,
            types: Vec::new(),
            tree: FlagTree::default(),
            stale: true,
            closed: HashSet::new(),
            selected: HashMap::new(),
            search,
            menu: None,
            renaming: None,
            naming: None,
            deleting: Vec::new(),
            deleting_open: false,
            removal: None,
            removal_open: false,
            focus: cx.focus_handle(),
            list: ListState::new(1, ListAlignment::Top, px(200.)),
        }
    }

    /// Keeps what was being typed when the page goes.
    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        self.end_rename(true, cx);
        self.end_naming(cx);
    }

    /// Closes the innermost thing open on the page, if any.
    pub(crate) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.is_some() {
            self.close_menu(window, cx);
        } else if self.deleting_open || self.removal_open {
            (self.deleting_open, self.removal_open) = (false, false);
        } else if self.naming.is_some() {
            self.close_naming(window, cx);
        } else if self.renaming.is_some() {
            self.end_rename(false, cx);
            window.focus(&self.focus, cx);
        } else {
            return false;
        }
        cx.notify();
        true
    }

    fn filter(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut FlagsFilter)) {
        change(cx.global_mut::<FlagsFilter>());
        self.stale = true;
        cx.notify();
    }

    fn request(&mut self, notes: Notes, cx: &mut Context<Self>) {
        self.pending = Some(match (self.pending.take(), notes) {
            (None, notes) => notes,
            (Some(Notes::Some(mut ids)), Notes::Some(more)) => {
                ids.extend(more);
                Notes::Some(ids)
            }
            _ => Notes::All,
        });
        self.load(cx);
    }

    /// Reads the notes asked for, one batch at a time so that a later one is never overwritten by an earlier.
    fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            return;
        }
        let Some(repository) = self.store.read(cx).repository().cloned() else {
            return;
        };
        let Some(notes) = self.pending.take() else {
            return;
        };
        let read = sync::global(cx).read(cx).run(cx, move || {
            let repo = repository.lock().unwrap();
            let listing = match &notes {
                Notes::All => repo.list_flags(),
                Notes::Some(ids) => repo.flags_in(ids.iter().map(String::as_str)),
            };
            (notes, listing)
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                this.loading = None;
                this.failed = read.is_err();
                if let Ok((notes, listing)) = read {
                    let kept = |id: &String| match &notes {
                        Notes::All => false,
                        Notes::Some(ids) => !ids.contains(id),
                    };
                    this.flags.retain(|f| kept(&f.canvas));
                    this.unread.retain(kept);
                    this.flags.extend(listing.flags);
                    this.unread.extend(listing.unread);
                    this.loaded = true;
                }
                this.stale = true;
                this.load(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Brings `tree` up to date with what it is made from.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.repository.changed(self.store.read(cx).repository()) {
            // Another repository's ids mean nothing here.
            self.flags.clear();
            self.unread.clear();
            self.closed.clear();
            self.selected.clear();
            (self.menu, self.renaming, self.naming) = (None, None, None);
            (self.deleting_open, self.removal_open) = (false, false);
            (self.loading, self.loaded, self.stale) = (None, false, true);
            self.request(Notes::All, cx);
        }
        let types = flag::types(cx);
        if types != self.types {
            self.types = types;
            self.stale = true;
        }
        if !std::mem::take(&mut self.stale) {
            return;
        }
        self.tree = match self.store.read(cx).library() {
            Some(library) => FlagTree::new(
                &self.flags,
                &self.types,
                library,
                cx.global::<FlagsFilter>(),
                &self.closed,
            ),
            None => FlagTree::default(),
        };
        let listed =
            |canvas: &str, id| self.flags.iter().any(|f| f.id == id && f.canvas == canvas);
        if matches!(&self.renaming, Some((id, r)) if !listed(&r.id, *id)) {
            self.renaming = None;
        }
        if matches!(&self.menu, Some(Menu { target: Target::Flag((canvas, id)), .. }) if !listed(canvas, *id))
        {
            self.menu = None;
        }
        // The header, then the rows.
        let len = self.tree.rows.len() + 1;
        if self.list.item_count() != len {
            let top = self.list.logical_scroll_top();
            self.list.reset(len);
            self.list.scroll_to(top);
        }
    }

    fn is_selected(&self, flag: &NoteFlag) -> bool {
        let in_note = self.selected.get(&flag.canvas);
        in_note.is_some_and(|ids| ids.contains(&flag.id))
    }

    fn shown(&self, range: Range<usize>) -> impl Iterator<Item = &NoteFlag> {
        self.tree.visible[range].iter().map(|&i| &self.flags[i])
    }

    fn count_selected(&self, range: Range<usize>) -> usize {
        self.shown(range).filter(|f| self.is_selected(f)).count()
    }

    /// Only what the filter shows, so a flag it hides is never edited.
    fn selection(&self) -> Vec<Key> {
        let shown = self.shown(0..self.tree.visible.len());
        shown.filter(|f| self.is_selected(f)).map(key).collect()
    }

    fn select(&mut self, keys: Vec<Key>, on: bool) {
        for (canvas, id) in keys {
            if on {
                self.selected.entry(canvas).or_default().insert(id);
            } else if let Some(ids) = self.selected.get_mut(&canvas) {
                ids.remove(&id);
            }
        }
    }

    /// Selects all of a group, or of the page without one, or none if all of it already is.
    fn toggle_all(&mut self, group: Option<Slot>, cx: &mut Context<Self>) {
        self.refresh(cx);
        let range = match group {
            None => Some(0..self.tree.visible.len()),
            Some(wanted) => self.tree.rows.iter().find_map(|r| match r {
                Row::Group { slot, flags, .. } if *slot == wanted => Some(flags.clone()),
                _ => None,
            }),
        };
        let Some(range) = range else { return };
        let on = self.count_selected(range.clone()) < range.len();
        let keys = self.shown(range).map(key).collect();
        self.select(keys, on);
        cx.notify();
    }

    fn toggle_closed(&mut self, id: &Arc<str>, cx: &mut Context<Self>) {
        if !self.closed.remove(id) {
            self.closed.insert(id.clone());
        }
        self.stale = true;
        cx.notify();
    }

    fn toggle_type(&mut self, id: &str, cx: &mut Context<Self>) {
        let types = self.types.clone();
        self.filter(cx, |f| {
            let mut active: Vec<String> = f.active(&types).map(str::to_owned).collect();
            match active.iter().position(|a| a == id) {
                Some(at) => drop(active.remove(at)),
                None => active.push(id.to_owned()),
            }
            f.types = active;
        });
    }

    fn edit(&mut self, targets: Vec<Key>, edit: FlagEdit, cx: &mut Context<Self>) {
        if let FlagEdit::Rename(label) = &edit {
            // Shown at once rather than when the note has been written and read again.
            for flag in &mut self.flags {
                if targets.contains(&key(flag)) {
                    flag.label = label.clone();
                }
            }
            self.stale = true;
        }
        let edited = super::edit(targets.clone(), edit, cx);
        cx.spawn(async move |this, cx| {
            let done = edited.await;
            // The page may have closed by now.
            if let Err(e) = &done {
                cx.update(|cx| e.show(cx));
            }
            this.update(cx, |this, cx| {
                match done {
                    // The write reports the notes it changed, which reads them again.
                    Ok(()) => this.select(targets, false),
                    Err(_) => {
                        let notes = targets.into_iter().map(|(canvas, _)| canvas).collect();
                        this.request(Notes::Some(notes), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn open(&mut self, (canvas, id): &Key, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace
            .update(cx, |w, cx| w.open_flag(canvas, *id, window, cx));
    }

    fn start_rename(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        self.end_rename(true, cx);
        let (canvas, id) = key;
        let found = self
            .flags
            .iter()
            .find(|f| f.id == *id && f.canvas == *canvas);
        let Some(flag) = found else { return };
        let (canvas, label) = (flag.canvas.as_str().into(), flag.label.as_str().into());
        let field = Renaming::start(canvas, label, window, cx, |this: &mut Self, cx| {
            this.end_rename(true, cx)
        });
        self.renaming = Some((*id, field));
        cx.notify();
    }

    /// Unlike a note's name, a label may be blank.
    fn end_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some((id, field)) = self.renaming.take() else {
            return;
        };
        let typed = field.input.read(cx).as_str().trim().to_owned();
        if commit && typed != *field.name {
            let key = (field.id.to_string(), id);
            self.edit(vec![key], FlagEdit::Rename(typed), cx);
        }
        cx.notify();
    }

    fn end_rename_from_keys(
        &mut self,
        commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = self
            .renaming
            .as_ref()
            .map(|(id, r)| (r.id.to_string(), *id));
        self.end_rename(commit, cx);
        if let Some(key) = key {
            ui::focus(&row_id(&key), window, cx);
        }
    }

    fn ask_delete(&mut self, targets: Vec<Key>, cx: &mut Context<Self>) {
        if !targets.is_empty() {
            (self.deleting, self.deleting_open) = (targets, true);
            cx.notify();
        }
    }

    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.deleting_open) {
            self.edit(self.deleting.clone(), FlagEdit::Remove, cx);
        }
    }

    fn add_type(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_naming(cx);
        let added = match flag::add_type(cx) {
            Ok(added) => added,
            Err(notice) => return ui::toast(notice, icons::FLAG, cx),
        };
        let name =
            cx.new(|cx| EditableTextState::new(StringStorage::from(added.name.as_str()), cx));
        name.update(cx, |s, cx| s.select_document(cx));
        window.focus(&name.focus_handle(cx), cx);
        self.naming = Some((added.id, name));
        cx.notify();
    }

    fn end_naming(&mut self, cx: &mut Context<Self>) {
        if let Some((id, name)) = self.naming.take() {
            let name = name.read(cx).as_str().to_owned();
            flag::rename_type(&id, &name, cx);
            cx.notify();
        }
    }

    fn close_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, _)) = &self.naming {
            ui::focus(&type_chip_id(id).into(), window, cx);
            self.end_naming(cx);
        }
    }

    /// Asks first if any flags would go with the type.
    fn remove_type(&mut self, id: String, cx: &mut Context<Self>) {
        if self
            .naming
            .as_ref()
            .is_some_and(|(naming, _)| *naming == id)
        {
            self.end_naming(cx);
        }
        let used = flag::users_of(&id, cx);
        cx.spawn(async move |this, cx| {
            let Some(used) = used.await else { return };
            this.update(cx, |this, cx| {
                if used.is_empty() {
                    return flag::drop_type(&id, cx);
                }
                let types = flag::types(cx);
                let Some(kind) = types.into_iter().find(|t| t.id == id) else {
                    return;
                };
                this.removal = Some(Removal {
                    id,
                    name: kind.name,
                    used,
                });
                this.removal_open = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn confirm_removal(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.removal_open) {
            return;
        }
        let Some(removal) = &self.removal else { return };
        let id = removal.id.clone();
        let removed = flag::remove_flags(removal.used.clone(), cx);
        // Goes on without the page, or the type would outlive its flags.
        cx.spawn(async move |_, cx| {
            if removed.await {
                cx.update(|cx| flag::drop_type(&id, cx));
            }
        })
        .detach();
        cx.notify();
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
        let (menu, first) = match target {
            Target::Flag(_) => (MENU, Some(RENAME.into())),
            Target::Selected => (TYPES_MENU, self.pickable(None).next().map(|i| i.1)),
        };
        self.menu = Some(Menu {
            target,
            at,
            types: false,
        });
        focus_menu(menu, first.filter(|_| keyboard), window);
        cx.notify();
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.menu.take().map(|m| m.target) {
            Some(Target::Flag(key)) => ui::focus(&row_id(&key), window, cx),
            Some(Target::Selected) => ui::focus(&BULK_TYPE.into(), window, cx),
            None => return,
        }
        cx.notify();
    }

    fn set_submenu(
        &mut self,
        open: bool,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.menu_type();
        let Some(menu) = &mut self.menu else { return };
        if std::mem::replace(&mut menu.types, open) == open {
            return;
        }
        if keyboard {
            match open {
                true => {
                    let first = self.pickable(current.as_deref()).next().map(|i| i.1);
                    focus_menu(TYPES_MENU, first, window);
                }
                false => ui::focus(&CHANGE_TYPE.into(), window, cx),
            }
        }
        cx.notify();
    }

    /// The type of the flag the menu is for.
    fn menu_type(&self) -> Option<String> {
        let Target::Flag((canvas, id)) = &self.menu.as_ref()?.target else {
            return None;
        };
        let mut flags = self.flags.iter();
        let flag = flags.find(|f| f.id == *id && f.canvas == *canvas)?;
        flag::resolve(&self.types, &flag.type_id).map(|t| t.id.clone())
    }

    /// The types a flag of type `current` can change to, with their menu items' ids.
    fn pickable(
        &self,
        current: Option<&str>,
    ) -> impl Iterator<Item = (&flag::FlagType, SharedString)> {
        let others = self.types.iter().filter(move |t| Some(&*t.id) != current);
        others.map(|t| (t, format!("flags-pick-{}", t.id).into()))
    }

    fn pick_type(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let targets = match self.menu.as_ref().map(|m| &m.target) {
            Some(Target::Flag(key)) => vec![key.clone()],
            Some(Target::Selected) => self.selection(),
            None => return,
        };
        self.close_menu(window, cx);
        self.edit(targets, FlagEdit::SetType(id), cx);
    }

    fn types_menu(&self, th: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let current = self.menu_type();
        let choices = self.pickable(current.as_deref());
        let items = choices
            .map(|(t, id)| (id.into(), t.name.clone().into()))
            .collect();
        let rows: Vec<_> = self
            .types
            .iter()
            .map(|t| {
                let glyph = icon(icons::FLAG_FILLED, th.tokens.space.icon_sm, tint(t));
                let item = ui::menu_item_with(
                    SharedString::from(format!("flags-pick-{}", t.id)),
                    glyph,
                    t.name.clone(),
                    th,
                    cx,
                );
                if current.as_ref() == Some(&t.id) {
                    return item.aria_disabled(true).opacity(0.5).cursor_default();
                }
                let id = t.id.clone();
                item.on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_type(id.clone(), window, cx)
                }))
            })
            .collect();
        let me = cx.entity();
        let submenu = matches!(&self.menu, Some(m) if m.types);
        let label = ui::t!(cx, flagsPage.changeType);
        let menu = ui::named(ui::menu(th), Role::Menu, TYPES_MENU, label)
            .max_w(px(260.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .children(rows);
        ui::menu_nav(menu, TYPES_MENU.into(), items, cx, move |window, cx| {
            me.update(cx, |this, cx| match submenu {
                true => this.set_submenu(false, true, window, cx),
                false => this.close_menu(window, cx),
            })
        })
        .when(submenu, |d| {
            d.on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "left" {
                    cx.stop_propagation();
                    this.set_submenu(false, true, window, cx);
                }
            }))
        })
        .into_any_element()
    }

    fn flag_menu(&self, th: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let submenu = matches!(&self.menu, Some(m) if m.types);
        let rename = ui::t!(cx, library.itemMenu.rename);
        let change = ui::t!(cx, flagsPage.changeType);
        let delete = ui::t!(cx, flagsPage.delete);
        let items = vec![
            (RENAME.into(), rename.clone()),
            (CHANGE_TYPE.into(), change.clone()),
            (DELETE.into(), delete.clone()),
        ];
        // Moving to another item closes the submenu.
        let elsewhere = cx.listener(|this, _: &gpui::MouseMoveEvent, window, cx| {
            this.set_submenu(false, false, window, cx)
        });
        let rename = ui::menu_item(RENAME, icons::PENCIL, rename, th, cx)
            .on_mouse_move(elsewhere)
            .on_click(cx.listener(|this, _, window, cx| {
                let target = this.menu.as_ref().map(|m| &m.target);
                let Some(Target::Flag(key)) = target else {
                    return;
                };
                let key = key.clone();
                this.close_menu(window, cx);
                this.start_rename(&key, window, cx);
            }));
        let change = ui::menu_item(CHANGE_TYPE, icons::FLAG, change, th, cx)
            .aria_expanded(submenu)
            .child(div().flex_1())
            .child(icon(icons::CHEVRON_RIGHT, px(13.), th.tokens.palette.muted))
            .on_mouse_move(
                cx.listener(|this, _, window, cx| this.set_submenu(true, false, window, cx)),
            )
            .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                this.set_submenu(true, e.is_keyboard(), window, cx)
            }));
        let flyout = submenu.then(|| {
            div().absolute().top(px(-6.)).left_full().child(
                deferred(
                    anchored()
                        .snap_to_window_with_margin(px(8.))
                        .child(self.types_menu(th, cx)),
                )
                .priority(2),
            )
        });
        let delete = ui::menu_item_danger(DELETE, icons::TRASH, delete, th, cx)
            .on_mouse_move(cx.listener(|this, _: &gpui::MouseMoveEvent, window, cx| {
                this.set_submenu(false, false, window, cx)
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                let target = this.menu.as_ref().map(|m| &m.target);
                let Some(Target::Flag(key)) = target else {
                    return;
                };
                let key = key.clone();
                this.close_menu(window, cx);
                this.ask_delete(vec![key], cx);
            }));
        let menu = ui::named(
            ui::menu(th),
            Role::Menu,
            MENU,
            ui::t!(cx, canvas.flags.title),
        )
        .child(rename)
        .child(
            div()
                .flex()
                .flex_col()
                .relative()
                .child(change)
                .children(flyout),
        )
        .child(
            div()
                .flex_none()
                .h(px(1.))
                .mx(px(4.))
                .my(px(4.))
                .bg(th.tokens.palette.border),
        )
        .child(delete);
        let me = cx.entity();
        ui::menu_nav(menu, MENU.into(), items, cx, move |window, cx| {
            me.update(cx, |this, cx| this.close_menu(window, cx))
        })
        .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
            let on_type = ui::focus_handle(&CHANGE_TYPE.into(), cx).is_focused(window);
            if e.keystroke.key == "right" && on_type {
                cx.stop_propagation();
                this.set_submenu(true, true, window, cx);
            }
        }))
        .into_any_element()
    }

    fn flag_popup(&self, th: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let at = self.menu.as_ref()?.at;
        let me = cx.entity();
        Some(popup(at, self.flag_menu(th, cx), move |window, cx| {
            me.update(cx, |this, cx| this.close_menu(window, cx))
        }))
    }

    fn search_field(
        &self,
        th: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &th.tokens.palette;
        let layout = Layout::get(cx);
        let focused = self.search.focus_handle(cx).is_focused(window);
        let label = ui::t!(cx, flagsPage.searchPlaceholder);
        let clear = (!self.search.read(cx).as_str().is_empty()).then(|| {
            let label = ui::t!(cx, common.clear);
            ui::mini_button(
                "flags-search-clear",
                label.clone(),
                icons::CLOSE,
                false,
                th,
                layout,
            )
            .size(px(24.))
            .tooltip(ui::tip(label, None))
            .on_click(cx.listener(|this, _, _, cx| {
                this.search.update(cx, |s, cx| s.emplace("", cx));
            }))
        });
        ui::named(div(), Role::SearchInput, "flags-search", label.clone())
            .flex_1()
            .min_w(px(200.))
            .max_w(px(340.))
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(if layout.comfortable() { 44. } else { 34. }))
            .px(px(10.))
            .rounded(px(10.))
            .border_1()
            .bg(p.card)
            .border_color(if focused { p.signal_ink } else { p.border })
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                if this.search.read(cx).as_str().is_empty() {
                    return window.focus(&this.focus, cx);
                }
                this.search.update(cx, |s, cx| s.emplace("", cx));
            }))
            .child(icon(
                icons::SEARCH,
                px(14.),
                if focused { p.signal_ink } else { p.muted },
            ))
            .child(
                div().flex_1().min_w_0().child(
                    text_input("flags-search-text")
                        .state(self.search.downgrade())
                        .placeholder(label)
                        .placeholder_color(p.muted)
                        .caret_color(th.recipes.field.caret)
                        .selection_color(th.recipes.field.selection)
                        .whitespace_nowrap()
                        .w_full(),
                ),
            )
            .children(clear)
    }

    fn chip(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        pressed: bool,
        th: &Theme,
        cx: &App,
    ) -> Stateful<Div> {
        let p = &th.tokens.palette;
        let id: ElementId = id.into();
        let hover = p.hover;
        Theme::fade(
            ui::focusable(ui::named(div(), Role::Button, id.clone(), label), th),
            &th.tokens.motion.snappy,
        )
        .track_focus(&ui::focus_handle(&id, cx))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(if Layout::get(cx).comfortable() {
            36.
        } else {
            30.
        }))
        .px(px(12.))
        .rounded_full()
        .border_1()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .map(|d| match pressed {
            true => d.bg(p.deep).border_color(p.deep).text_color(p.on_deep),
            false => d
                .border_color(p.border)
                .text_color(p.fg_soft)
                .hover_style(move |s| s.bg(hover)),
        })
    }

    fn type_chip(
        &self,
        at: usize,
        pressed: bool,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &th.tokens.palette;
        let kind = &self.types[at];
        let count = self.tree.counts.get(at).copied().unwrap_or(0);
        let (id, removed) = (kind.id.clone(), kind.id.clone());
        let group = SharedString::from(format!("flags-type-group-{id}"));
        let chip = self
            .chip(type_chip_id(&id), kind.name.clone(), pressed, th, cx)
            .aria_toggled(if pressed {
                Toggled::True
            } else {
                Toggled::False
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_type(&id, cx)))
            .child(icon(icons::FLAG_FILLED, px(13.), tint(kind)))
            .child(div().max_w(px(160.)).truncate().child(kind.name.clone()))
            .child(div().opacity(0.7).child(count.to_string()));
        let remove = (self.types.len() > 1).then(|| {
            let touch = Layout::get(cx).comfortable();
            let label = ui::t!(cx, canvas.flagTypes.remove);
            let badge = Theme::surface(
                ui::focusable(
                    ui::named(
                        div(),
                        Role::Button,
                        SharedString::from(format!("flags-type-remove-{removed}")),
                        format!("{label} {}", kind.name),
                    ),
                    th,
                ),
                &th.recipes.card,
            )
            .absolute()
            .top(px(-6.))
            .right(px(-6.))
            .size(px(if touch { 20. } else { 16. }))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tooltip(ui::tip(label, None))
            .on_click(cx.listener(move |this, _, _, cx| this.remove_type(removed.clone(), cx)))
            .child(icon(icons::CLOSE, px(10.), p.fg_soft));
            // Without a pointer there is no hover to reveal it.
            match touch {
                true => badge,
                false => badge
                    .opacity(0.)
                    .group_hover_style(group.clone(), |s| s.opacity(1.))
                    .focus_visible_style(|s| s.opacity(1.)),
            }
        });
        let naming = self.naming.as_ref().filter(|(id, _)| *id == kind.id);
        let popover = naming.map(|(_, name)| self.type_popover(kind, name, th, window, cx));
        div()
            .group(group)
            .relative()
            .flex()
            .flex_col()
            .child(chip)
            .children(remove)
            .children(popover)
            .into_any_element()
    }

    fn type_popover(
        &self,
        kind: &flag::FlagType,
        name: &Entity<EditableTextState>,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = &th.tokens.palette;
        let layout = Layout::get(cx);
        let label = ui::t!(cx, canvas.flagTypes.name);
        let field = ui::named(div(), Role::TextInput, "flags-type-name", label.clone())
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(36.))
            .px(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.border)
            .bg(p.card)
            .child(icon(icons::FLAG_FILLED, px(14.), tint(kind)))
            .child(
                div().flex_1().min_w_0().child(
                    text_input("flags-type-name-text")
                        .state(name.downgrade())
                        .placeholder(label)
                        .placeholder_color(p.muted)
                        .caret_color(th.recipes.field.caret)
                        .selection_color(th.recipes.field.selection)
                        .whitespace_nowrap()
                        .w_full(),
                ),
            );
        let swatches = flag::COLORS.into_iter().enumerate().map(|(i, hex)| {
            let rgb = ui::color_picker::parse_hex(hex).unwrap_or_default();
            let id = kind.id.clone();
            ui::controls::swatch(
                ("flags-color", i),
                hex,
                ui::color_picker::srgb(rgb),
                kind.color == hex,
                th,
                layout,
            )
            .on_click(move |_, _, cx| flag::recolor_type(&id, hex, cx))
        });
        let done = solid_button("flags-type-done", ui::t!(cx, common.done), None, th, cx)
            .h(px(32.))
            .justify_center()
            .text_size(px(12.))
            .on_click(cx.listener(|this, _, window, cx| this.close_naming(window, cx)));
        let body = ui::controls::panel(th)
            .id("flags-type-popover")
            .role(Role::Dialog)
            .aria_label(ui::t!(cx, canvas.flagTypes.edit))
            // Seven swatches, larger for a finger.
            .w(px(if layout.comfortable() { 320. } else { 256. }))
            .tab_group()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                cx.stop_propagation();
                this.close_naming(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                this.close_naming(window, cx);
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_naming(window, cx);
                }
            }))
            .child(field)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .children(swatches),
            )
            .child(done);
        let pop = ui::EnterAnimation::Pop;
        let body = ui::enter(body, "flags-type-popover-enter", pop, th, window, cx);
        let me = cx.entity();
        popup(None, body.into_any_element(), move |window, cx| {
            me.update(cx, |this, cx| this.close_naming(window, cx))
        })
    }

    /// The title, the filter, and what there is to say about the list under it.
    fn header(
        &mut self,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &th.tokens.palette;
        let filter = cx.global::<FlagsFilter>().clone();
        let active: HashSet<&str> = filter.active(&self.types).collect();
        let (sort, glyph) = sort_name(filter.sort, cx);
        let sort_label = ui::t!(cx, library.sortLabel, label = sort);
        let sort = self
            .chip("flags-sort", sort_label.clone(), false, th, cx)
            .tooltip(ui::tip(sort_label, None))
            .on_click(cx.listener(|this, _, _, cx| {
                this.filter(cx, |f| f.sort = next_sort(f.sort));
            }))
            .child(icon(glyph, px(14.), p.fg_soft))
            .child(sort);
        let all_label = ui::t!(cx, flagsPage.allTypes);
        let every = active.is_empty();
        let all = self
            .chip("flags-type-all", all_label.clone(), every, th, cx)
            .aria_toggled(if every { Toggled::True } else { Toggled::False })
            .on_click(cx.listener(|this, _, _, cx| this.filter(cx, |f| f.types.clear())))
            .child(all_label)
            .child(div().opacity(0.7).child(self.tree.matched().to_string()));
        let chips: Vec<_> = (0..self.types.len())
            .map(|at| {
                let pressed = active.contains(&*self.types[at].id);
                self.type_chip(at, pressed, th, window, cx)
            })
            .collect();
        let add = (self.types.len() < flag::MAX_TYPES).then(|| {
            let label = ui::t!(cx, canvas.flagTypes.addType);
            self.chip("flags-type-add", label.clone(), false, th, cx)
                .border_dashed()
                .on_click(cx.listener(|this, _, window, cx| this.add_type(window, cx)))
                .child(icon(icons::PLUS, px(14.), p.fg_soft))
                .child(label)
        });
        let total = self.tree.visible.len();
        let select_all = (total > 0).then(|| {
            let label = ui::t!(cx, flagsPage.selectAll);
            let selected = self.count_selected(0..total);
            let text = match selected {
                0 => label.clone(),
                n => ui::t!(cx, flagsPage.selected, count = n),
            };
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .mt(px(18.))
                .px(px(4.))
                .pb(px(6.))
                .border_b_1()
                .border_color(p.border)
                .child(
                    ui::controls::checkbox(
                        "flags-select-all",
                        label,
                        toggled(selected, total),
                        th,
                        Layout::get(cx),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_all(None, cx))),
                )
                .child(div().text_size(px(12.5)).text_color(p.muted).child(text))
        });
        div()
            .pb(px(8.))
            .child(display(
                "flags-title",
                ui::t!(cx, flagsPage.title),
                th,
                window.viewport_size().width.as_f32(),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .mt(px(28.))
                    .child(self.search_field(th, window, cx))
                    .child(sort),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .mt(px(10.))
                    .child(all)
                    .children(chips)
                    .children(add),
            )
            .children(select_all)
            .children(self.notice(th, cx))
            .into_any_element()
    }

    fn notice(&self, th: &Theme, cx: &App) -> Option<AnyElement> {
        let p = &th.tokens.palette;
        let store = self.store.read(cx);
        let line = |text: SharedString, color| {
            ui::named(div(), Role::Status, "flags-notice", text.clone())
                .mt(px(16.))
                .px(px(8.))
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        let unavailable = matches!(
            store.state(cx),
            LibraryState::Unavailable | LibraryState::SetupRequired
        );
        if self.failed || unavailable {
            let text = ui::t!(cx, flagsPage.loadFailed);
            return Some(line(text, p.destructive_text));
        }
        let library = store.library()?;
        if !self.loaded {
            return None;
        }
        let name = |id: &String| Some(library.get(library.slot(id)?)?.name.to_owned());
        let mut unread: Vec<String> = self.unread.iter().filter_map(name).collect();
        unread.sort_unstable();
        let unread = (!unread.is_empty()).then(|| {
            let names = unread.join(", ");
            line(
                ui::t!(cx, flagsPage.unreadNotes, names = names),
                p.destructive_text,
            )
        });
        let nothing = self.tree.visible.is_empty().then(|| {
            let any = self.flags.iter().any(|f| library.slot(&f.canvas).is_some());
            let text = match any {
                true => ui::t!(cx, flagsPage.noMatches),
                false => ui::t!(cx, flagsPage.empty),
            };
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(12.))
                .py(px(64.))
                .text_color(p.muted)
                .child(
                    div()
                        .size(px(56.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(th.tokens.radius.xxl)
                        .bg(p.surface)
                        .child(icon(icons::FLAG, px(24.), p.muted)),
                )
                .child(ui::named(div(), Role::Status, "flags-empty", text.clone()).child(text))
        });
        Some(div().children(unread).children(nothing).into_any_element())
    }

    fn row_frame(&self, depth: u16, selected: bool, th: &Theme, cx: &App) -> Div {
        let p = &th.tokens.palette;
        let hover = p.hover;
        div()
            .relative()
            .flex()
            .items_center()
            .gap(px(2.))
            .min_h(px(if Layout::get(cx).comfortable() {
                44.
            } else {
                32.
            }))
            .ml(px(INDENT * f32::from(depth)))
            .px(px(4.))
            .mb(px(1.))
            .rounded(px(8.))
            .when(selected, |d| d.bg(p.surface))
            .hover_style(move |s| s.bg(hover))
    }

    /// A row's own button, after its checkbox.
    fn row_button(
        &self,
        id: ElementId,
        label: SharedString,
        th: &Theme,
        cx: &App,
    ) -> Stateful<Div> {
        ui::focusable(ui::named(div(), Role::Button, id.clone(), label), th)
            .track_focus(&ui::focus_handle(&id, cx))
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h(px(if Layout::get(cx).comfortable() {
                44.
            } else {
                32.
            }))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
    }

    fn group_row(
        &self,
        slot: Slot,
        depth: u16,
        open: bool,
        flags: Range<usize>,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = &th.tokens.palette;
        let library = self.store.read(cx).library()?;
        let (item, (id, name)) = (library.get(slot)?, library.handles(slot)?);
        let name: SharedString = match item.is_templates_root {
            true => ui::t!(cx, library.templates.title),
            false => name.clone().into(),
        };
        let color = item.color.and_then(ui::color_picker::parse_hex);
        let (glyph, color) = match item.kind {
            _ if item.is_templates_root => (icons::TEMPLATE, p.signal_ink),
            myelin_core::repository::NodeKind::Folder => (
                icons::FOLDER,
                color.map_or(p.folder[0], ui::color_picker::srgb),
            ),
            myelin_core::repository::NodeKind::File => (icons::PAGE, p.muted),
        };
        let (count, id) = (flags.len(), id.clone());
        let check = ui::controls::checkbox(
            SharedString::from(format!("flags-group-check-{id}")),
            name.clone(),
            toggled(self.count_selected(flags), count),
            th,
            Layout::get(cx),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_all(Some(slot), cx)));
        let chevron = if open {
            icons::DOWN
        } else {
            icons::CHEVRON_RIGHT
        };
        let button = self
            .row_button(
                SharedString::from(format!("flags-group-{id}")).into(),
                name.clone(),
                th,
                cx,
            )
            .aria_expanded(open)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_closed(&id, cx)))
            .child(icon(chevron, px(13.), p.muted))
            .child(icon(glyph, px(15.), color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.fg)
                    .child(name),
            )
            .child(
                th.text(div(), &th.recipes.text.mono)
                    .flex_none()
                    .px(px(6.))
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(count.to_string()),
            );
        let row = self.row_frame(depth, false, th, cx);
        Some(row.child(check).child(button).into_any_element())
    }

    fn flag_row(
        &self,
        at: usize,
        depth: u16,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = &th.tokens.palette;
        let flag = &self.flags[self.tree.visible[at]];
        let kind = flag::resolve(&self.types, &flag.type_id)?;
        let (key, untitled) = (key(flag), ui::t!(cx, canvas.flags.untitled));
        let label: SharedString = match flag.label.is_empty() {
            true => untitled.clone(),
            false => flag.label.clone().into(),
        };
        let selected = self.is_selected(flag);
        let toggle = key.clone();
        let check = ui::controls::checkbox(
            SharedString::from(format!("flags-check-{}/{}", key.0, key.1)),
            label.clone(),
            if selected {
                Toggled::True
            } else {
                Toggled::False
            },
            th,
            Layout::get(cx),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.select(vec![toggle.clone()], !selected);
            cx.notify();
        }));
        let glyph = icon(icons::FLAG_FILLED, px(14.), tint(kind));
        let renaming = self.renaming.as_ref();
        let renaming = renaming.filter(|(id, r)| *id == key.1 && *r.id == *key.0);
        let body = match renaming {
            Some((_, field)) => ui::named(
                div(),
                Role::TextInput,
                "flags-rename",
                ui::t!(cx, library.itemMenu.rename),
            )
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                cx.stop_propagation();
                this.end_rename_from_keys(true, window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                this.end_rename_from_keys(false, window, cx);
            }))
            // A press in the field doesn't end the rename.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(glyph)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .border_b_1()
                    .border_color(p.signal_ink)
                    .child(
                        text_input("flags-rename-text")
                            .state(field.input.downgrade())
                            .placeholder(untitled)
                            .placeholder_color(p.muted)
                            .caret_color(th.recipes.field.caret)
                            .selection_color(th.recipes.field.selection)
                            .whitespace_nowrap()
                            .w_full(),
                    ),
            ),
            None => {
                let (open, menu) = (key.clone(), key.clone());
                self.row_button(row_id(&key), label.clone(), th, cx)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open(&open, window, cx)),
                    )
                    .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                        let k = &e.keystroke;
                        if (k.key == "f10" && k.modifiers.shift) || k.key == "menu" {
                            cx.stop_propagation();
                            let target = Target::Flag(menu.clone());
                            this.open_menu(target, None, true, window, cx);
                        }
                    }))
                    .child(glyph)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.fg_soft)
                            .child(label),
                    )
            }
        };
        let tag = div()
            .flex_none()
            .max_w(px(140.))
            .truncate()
            .px(px(8.))
            .py(px(2.))
            .rounded(px(6.))
            .bg(tint(kind).opacity(0.12))
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.fg_soft)
            .child(kind.name.clone());
        let (right, held) = (key.clone(), key.clone());
        let me = cx.entity();
        let row = self
            .row_frame(depth, selected, th, cx)
            .id(SharedString::from(format!(
                "flags-item-{}/{}",
                key.0, key.1
            )))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    let target = Target::Flag(right.clone());
                    this.open_menu(target, Some(e.position), false, window, cx);
                }),
            )
            .child(check)
            .child(body)
            .child(tag);
        let row = ui::controls::long_press(row, move |at, window, cx| {
            me.update(cx, |this, cx| {
                this.open_menu(Target::Flag(held.clone()), Some(at), false, window, cx);
            });
        });
        // Opened by the keyboard, it goes under its row.
        let below = matches!(
            &self.menu,
            Some(Menu { target: Target::Flag(of), at: None, .. }) if *of == key
        )
        .then(|| self.flag_popup(th, cx))
        .flatten();
        let item = div().flex().flex_col().child(row).children(below);
        Some(item.into_any_element())
    }

    fn item(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let th = Theme::get(cx);
        // The mock's page padding, `clamp(.., 4vw, 52px)`.
        let vw = 0.04 * window.viewport_size().width.as_f32();
        let (side, top) = (vw.clamp(18., 52.), vw.clamp(28., 52.));
        let content = match ix.checked_sub(1) {
            None => Some(self.header(&th, window, cx)),
            Some(row) => match self.tree.rows.get(row).cloned() {
                Some(Row::Group {
                    slot,
                    depth,
                    open,
                    flags,
                }) => self.group_row(slot, depth, open, flags, &th, cx),
                Some(Row::Flag { at, depth }) => self.flag_row(at, depth, &th, cx),
                None => None,
            },
        };
        div()
            .w_full()
            .flex()
            .justify_center()
            .px(px(side))
            .when(ix == 0, |d| d.pt(px(top)))
            // Past the bar for the selection.
            .when(ix == self.tree.rows.len(), |d| d.pb(px(96.)))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .max_w(px(MAX_WIDTH))
                    .children(content),
            )
            .into_any_element()
    }

    /// What can be done with the selected flags.
    fn bulk_bar(
        &self,
        count: usize,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = &th.tokens.palette;
        let hover = p.on_deep.opacity(0.12);
        let height = px(if Layout::get(cx).comfortable() {
            40.
        } else {
            32.
        });
        let button = |id: &'static str, label: SharedString, glyph, text: bool| {
            ui::focusable(ui::named(div(), Role::Button, id, label.clone()), th)
                .track_focus(&ui::focus_handle(&id.into(), cx))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(7.))
                .h(height)
                .rounded(px(8.))
                .cursor_pointer()
                .hover_style(move |s| s.bg(hover))
                .child(icon(glyph, px(14.), p.on_deep))
                .map(|d| match text {
                    true => d.px(px(10.)).child(label),
                    false => d.w(height),
                })
        };
        let picking = matches!(
            &self.menu,
            Some(Menu {
                target: Target::Selected,
                ..
            })
        );
        let change = button(
            BULK_TYPE,
            ui::t!(cx, flagsPage.changeType),
            icons::FLAG,
            true,
        )
        .aria_expanded(picking)
        .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
            this.open_menu(Target::Selected, None, e.is_keyboard(), window, cx)
        }));
        let delete = button(
            "flags-bulk-delete",
            ui::t!(cx, flagsPage.delete),
            icons::TRASH,
            true,
        )
        .on_click(cx.listener(|this, _, _, cx| this.ask_delete(this.selection(), cx)));
        let clear_label = ui::t!(cx, common.clear);
        let clear = button("flags-bulk-clear", clear_label.clone(), icons::CLOSE, false)
            .tooltip(ui::tip(clear_label, None))
            .on_click(cx.listener(|this, _, _, cx| {
                this.selected.clear();
                cx.notify();
            }));
        let menu = picking.then(|| {
            let me = cx.entity();
            let placed = anchored()
                .anchor(Anchor::BottomLeft)
                .offset(point(px(0.), px(-8.)));
            popup_at(placed, self.types_menu(th, cx), move |window, cx| {
                me.update(cx, |this, cx| this.close_menu(window, cx))
            })
        });
        let label = ui::t!(cx, flagsPage.selected, count = count);
        let bar = ui::named(div(), Role::Toolbar, "flags-bulk", label.clone())
            .occlude()
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(4.))
            .pl(px(16.))
            .pr(px(6.))
            .py(px(6.))
            .rounded(px(12.))
            .bg(p.deep)
            .text_color(p.on_deep)
            .shadow(
                th.tokens
                    .shadows
                    .elevated
                    .iter()
                    .map(ui::theme::Shadow::to_gpui)
                    .collect(),
            )
            .child(
                div()
                    .mr(px(6.))
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label),
            )
            .child(div().flex().flex_col().children(menu).child(change))
            .child(delete)
            .child(clear);
        let rise = ui::EnterAnimation::Rise;
        div()
            .absolute()
            .bottom(px(20.))
            .left_0()
            .right_0()
            .px(px(12.))
            .flex()
            .justify_center()
            .child(ui::enter(bar, "flags-bulk-enter", rise, th, window, cx))
    }

    fn dialogs(
        &self,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let layout = Layout::get(cx);
        let (me, by) = (cx.entity(), cx.entity());
        let delete = ui::controls::confirm_modal(
            th,
            layout,
            "flags-delete",
            self.deleting_open,
            ui::t!(cx, flagsPage.deleteTitle, count = self.deleting.len()),
            ui::t!(cx, flagsPage.delete),
            ui::t!(cx, flagsPage.deleteDescription),
            move |_, cx| {
                me.update(cx, |this, cx| {
                    this.deleting_open = false;
                    cx.notify();
                })
            },
            move |_, cx| by.update(cx, |this, cx| this.confirm_delete(cx)),
            window,
            cx,
        );
        let removal = self.removal.as_ref().and_then(|r| {
            let (me, by) = (cx.entity(), cx.entity());
            ui::controls::confirm_modal(
                th,
                layout,
                "flags-type-removal",
                self.removal_open,
                ui::t!(cx, canvas.flagTypes.removeTitle, name = r.name),
                ui::t!(cx, canvas.flagTypes.removeConfirm),
                ui::t!(cx, canvas.flagTypes.removeDescription, count = r.used.len()),
                move |_, cx| {
                    me.update(cx, |this, cx| {
                        this.removal_open = false;
                        cx.notify();
                    })
                },
                move |_, cx| by.update(cx, |this, cx| this.confirm_removal(cx)),
                window,
                cx,
            )
        });
        let layer = delete.or(removal)?;
        let layer = div()
            .size_full()
            .font_family(th.tokens.fonts.ui.clone())
            .text_size(px(13.))
            .text_color(th.tokens.palette.fg)
            .child(layer);
        Some(editor::over_window(layer, window, cx).priority(8))
    }
}

impl Render for FlagsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(cx);
        let th = Theme::get(cx);
        let p = &th.tokens.palette;
        let insets = cx
            .try_global::<editor::Insets>()
            .map(|i| i.0.clone())
            .unwrap_or_default();
        let safe = insets.safe_area;
        let selected = self.count_selected(0..self.tree.visible.len());
        let bulk = (selected > 0).then(|| self.bulk_bar(selected, &th, window, cx));
        // One opened by the pointer goes where that was.
        let menu = matches!(&self.menu, Some(Menu { at: Some(_), .. }))
            .then(|| self.flag_popup(&th, cx))
            .flatten();
        let dialogs = self.dialogs(&th, window, cx);
        let rows = list(self.list.clone(), cx.processor(Self::item)).size_full();
        ui::named(div(), Role::Main, "flags", ui::t!(cx, flagsPage.title))
            .track_focus(&self.focus)
            .size_full()
            .pl(safe.left)
            .pr(safe.right)
            .pb(safe.bottom.max(insets.ime.bottom))
            .bg(p.page)
            .font_family(th.tokens.fonts.ui.clone())
            .text_size(px(13.5))
            .text_color(p.fg)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_rename(true, cx)),
            )
            .child(div().relative().size_full().child(rows).children(bulk))
            .children(menu)
            .children(dialogs)
    }
}
