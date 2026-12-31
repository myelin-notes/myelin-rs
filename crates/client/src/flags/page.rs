mod menu;
mod rows;
mod types;

use std::{collections::HashSet, ops::Range};

use editor::blocks::flag::{self, Edited, TypeEditor};
use gpui::{
    Anchor, AnyElement, App, ClickEvent, ColorExt as _, Context, Div, ElementId, Entity,
    FocusHandle, FontWeight, KeyDownEvent, ListAlignment, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Render, Role, SharedString, Stateful, Task,
    Toggled, Window, anchored, div, list, point, prelude::*, px,
};
use gpui_elements::editable_text::{
    EditableTextState, StringStorage, TextChanged,
    actions::{Enter, Escape},
};
use myelin_core::{
    doc::FlagEdit,
    repository::{FlagRef, library::Slot},
};
use ui::{Layout, Theme, icon, icons};

use super::tree::{FlagList, FlagsFilter, Row};
use crate::{
    home::{display, solid_button},
    sidebar::{
        Renaming, flyout, focus_menu, menu_separator, next_sort, opens_submenu, popup,
        popup_at, search_box, sort_name,
    },
    store::{LibraryState, LibraryStore, SharedRepositoryId},
    sync::{self, RepoEvent},
    workspace::Workspace,
};

use menu::Menu;
use rows::row_id;
use types::{chip, type_chip_id};

const MAX_WIDTH: f32 = 860.;

/// Notes whose flags have to be read again.
enum Notes {
    All,
    Some(HashSet<String>),
}

/// Flags to delete once the user agrees.
struct Deletion {
    flags: Vec<FlagRef>,
    /// Cleared to close; the rest stays while the dialog fades.
    open: bool,
}

pub struct FlagsPage {
    workspace: Entity<Workspace>,
    store: Entity<LibraryStore>,
    repository: SharedRepositoryId,
    flags: FlagList,
    unread: Vec<String>,
    loaded: bool,
    failed: bool,
    pending: Option<Notes>,
    loading: Option<Task<()>>,
    search: Entity<EditableTextState>,
    menu: Option<Menu>,
    renaming: Option<(FlagRef, Renaming)>,
    type_editor: Entity<TypeEditor>,
    deletion: Option<Deletion>,
    focus: FocusHandle,
    list: ListState,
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
            this.flags.invalidate();
            cx.notify();
        })
        .detach();
        cx.observe(&store, |this, _, cx| {
            this.flags.invalidate();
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
        let type_editor = cx.new(|_| TypeEditor::new());
        cx.observe(&type_editor, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&type_editor, window, |_, _, Edited(id), window, cx| {
            ui::focus(&type_chip_id(id).into(), window, cx)
        })
        .detach();
        cx.observe_global::<editor::Insets>(|_, cx| cx.notify())
            .detach();
        Self {
            workspace,
            store,
            repository: SharedRepositoryId::default(),
            flags: FlagList::default(),
            unread: Vec::new(),
            loaded: false,
            failed: false,
            pending: None,
            loading: None,
            search,
            menu: None,
            renaming: None,
            type_editor,
            deletion: None,
            focus: cx.focus_handle(),
            list: ListState::new(1, ListAlignment::Top, px(200.)),
        }
    }

    /// Keeps what was being typed when the page goes.
    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        self.end_rename(true, cx);
        self.type_editor.update(cx, |t, cx| t.settle(cx));
    }

    /// Closes the innermost thing open on the page, if any.
    pub(crate) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.is_some() {
            self.close_menu(window, cx);
        } else if self.deletion.as_ref().is_some_and(|d| d.open) {
            self.dismiss_delete(cx);
        } else if self.renaming.is_some() {
            self.end_rename(false, cx);
            window.focus(&self.focus, cx);
        } else {
            return self.type_editor.update(cx, |t, cx| t.back(cx));
        }
        true
    }

    fn filter(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut FlagsFilter)) {
        change(cx.global_mut::<FlagsFilter>());
        self.flags.invalidate();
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
                    let reread = |id: &str| match &notes {
                        Notes::All => true,
                        Notes::Some(ids) => ids.contains(id),
                    };
                    this.unread.retain(|id| !reread(id));
                    this.flags.replace(reread, listing.flags);
                    this.unread.extend(listing.unread);
                    this.loaded = true;
                }
                this.load(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Brings the rows up to date with what they are made from.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.repository.changed(self.store.read(cx).repository()) {
            // Another repository's ids mean nothing here.
            self.flags = FlagList::default();
            self.flags.invalidate();
            self.unread.clear();
            (self.menu, self.renaming, self.deletion) = (None, None, None);
            self.type_editor.update(cx, |t, cx| t.clear(cx));
            (self.loading, self.loaded) = (None, false);
            self.request(Notes::All, cx);
        }
        self.flags.set_types(flag::types(cx));
        let library = self.store.read(cx).library();
        if !self.flags.refresh(library, cx.global::<FlagsFilter>()) {
            return;
        }
        if matches!(&self.renaming, Some((at, _)) if self.flags.get(at).is_none()) {
            self.renaming = None;
        }
        if matches!(&self.menu, Some(Menu::Flag { flag, .. }) if self.flags.get(flag).is_none())
        {
            self.menu = None;
        }
        // The header, then the rows.
        let len = self.flags.tree().rows.len() + 1;
        if self.list.item_count() != len {
            let top = self.list.logical_scroll_top();
            self.list.reset(len);
            self.list.scroll_to(top);
        }
    }

    fn toggle_all(&mut self, group: Option<Slot>, cx: &mut Context<Self>) {
        self.refresh(cx);
        self.flags.toggle_all(group);
        cx.notify();
    }

    fn edit(&mut self, targets: Vec<FlagRef>, edit: FlagEdit, cx: &mut Context<Self>) {
        if let FlagEdit::Rename(label) = &edit {
            // Shown at once rather than when the note has been written and read again.
            self.flags.rename(&targets, label);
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
                    Ok(()) => this.flags.select(targets, false),
                    Err(_) => {
                        let notes = targets.into_iter().map(|f| f.canvas).collect();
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

    fn open(&mut self, flag: &FlagRef, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace
            .update(cx, |w, cx| w.open_flag(flag, window, cx));
    }

    fn ask_delete(&mut self, flags: Vec<FlagRef>, cx: &mut Context<Self>) {
        if !flags.is_empty() {
            self.deletion = Some(Deletion { flags, open: true });
            cx.notify();
        }
    }

    fn dismiss_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.deletion {
            d.open = false;
            cx.notify();
        }
    }

    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.deletion.as_mut().filter(|d| d.open) {
            d.open = false;
            let flags = d.flags.clone();
            self.edit(flags, FlagEdit::Remove, cx);
        }
    }

    fn search_field(
        &self,
        th: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let label = ui::t!(cx, flagsPage.searchPlaceholder);
        let search = self.search.clone();
        let clear = move |_: &mut Window, cx: &mut App| {
            search.update(cx, |s, cx| s.emplace("", cx));
        };
        search_box("flags-search", &self.search, label, clear, th, window, cx)
            .flex_1()
            .min_w(px(200.))
            .max_w(px(340.))
            .when(Layout::get(cx).comfortable(), |d| d.h(px(44.)))
            .bg(th.tokens.palette.card)
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                if this.search.read(cx).as_str().is_empty() {
                    return window.focus(&this.focus, cx);
                }
                this.search.update(cx, |s, cx| s.emplace("", cx));
            }))
    }

    /// The title, the filter, and what there is to say about the list under it.
    fn header(
        &mut self,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &th.tokens.palette;
        let (sort, glyph) = sort_name(cx.global::<FlagsFilter>().sort, cx);
        let sort_label = ui::t!(cx, library.sortLabel, label = sort);
        let sort = chip("flags-sort", sort_label.clone(), false, th, cx)
            .tooltip(ui::tip(sort_label, None))
            .on_click(cx.listener(|this, _, _, cx| {
                this.filter(cx, |f| f.sort = next_sort(f.sort));
            }))
            .child(icon(glyph, px(14.), p.fg_soft))
            .child(sort);
        let total = self.flags.tree().visible.len();
        let select_all = (total > 0).then(|| {
            let label = ui::t!(cx, flagsPage.selectAll);
            let selected = self.flags.selected_in(self.flags.all());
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
            .child(self.type_filter(th, window, cx))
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
        let nothing = self.flags.tree().visible.is_empty().then(|| {
            let flags = self.flags.flags();
            let any = flags.iter().any(|f| library.slot(&f.at.canvas).is_some());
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

    fn item(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let th = Theme::get(cx);
        // The mock's page padding, `clamp(.., 4vw, 52px)`.
        let vw = 0.04 * window.viewport_size().width.as_f32();
        let (side, top) = (vw.clamp(18., 52.), vw.clamp(28., 52.));
        let content = match ix.checked_sub(1) {
            None => Some(self.header(&th, window, cx)),
            Some(row) => match self.flags.tree().rows.get(row).cloned() {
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
            .when(ix == self.flags.tree().rows.len(), |d| d.pb(px(96.)))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .max_w(px(MAX_WIDTH))
                    .children(content),
            )
            .into_any_element()
    }

    fn dialogs(
        &self,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let layout = Layout::get(cx);
        let delete = self.deletion.as_ref().and_then(|d| {
            let (me, by) = (cx.entity(), cx.entity());
            ui::controls::confirm_modal(
                th,
                layout,
                "flags-delete",
                d.open,
                ui::t!(cx, flagsPage.deleteTitle, count = d.flags.len()),
                ui::t!(cx, flagsPage.delete),
                ui::t!(cx, flagsPage.deleteDescription),
                move |_, cx| me.update(cx, |this, cx| this.dismiss_delete(cx)),
                move |_, cx| by.update(cx, |this, cx| this.confirm_delete(cx)),
                window,
                cx,
            )
        });
        let removal = flag::removal_modal(&self.type_editor, th, layout, window, cx);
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
        let selected = self.flags.selected_in(self.flags.all());
        let bulk = (selected > 0).then(|| self.bulk_bar(selected, &th, window, cx));
        // One opened by the pointer goes where that was.
        let menu = matches!(&self.menu, Some(Menu::Flag { at: Some(_), .. }))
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
