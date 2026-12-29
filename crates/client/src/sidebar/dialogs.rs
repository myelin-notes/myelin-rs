//! The move and tag dialogs, and the confirmation for deleting a used tag.

use super::*;

const DIALOG: &str = "sidebar-dialog";

/// The dialogs an item's menu opens, which the sidebar and the home page each hold.
pub(crate) struct Dialogs {
    store: Entity<LibraryStore>,
    dialog: Option<Dialog>,
    /// Takes the keys back when a dialog is done with.
    focus: FocusHandle,
}

struct Dialog {
    kind: Kind,
    /// Cleared to close; the contents stay while it fades.
    open: bool,
}

enum Kind {
    Move(MoveDialog),
    Tags(TagDialog),
    DeleteTag { tag: String, count: u32 },
}

struct Destination {
    /// `None` is the root.
    id: Option<Arc<str>>,
    name: SharedString,
    lower: String,
}

struct MoveDialog {
    ids: Vec<String>,
    folders: Vec<Destination>,
    /// Indices into `folders` that match the search.
    shown: Vec<usize>,
    cursor: usize,
    input: Entity<EditableTextState>,
    scroll: UniformListScrollHandle,
    _search: Subscription,
}

struct TagDialog {
    id: Arc<str>,
    name: Arc<str>,
    /// Held here so quick toggles don't wait for each write to come back.
    tags: Vec<String>,
    /// Registered tags, and any made while the dialog is open.
    all: Vec<String>,
    adding: Option<(Entity<EditableTextState>, Subscription)>,
}

fn chip(
    id: String,
    label: String,
    selected: bool,
    th: &Theme,
    cx: &App,
) -> gpui::Stateful<Div> {
    let p = &th.tokens.palette;
    let (bg, fg) = match selected {
        true => (p.deep, p.on_deep),
        false => (p.tag, p.tag_text),
    };
    let id = SharedString::from(id);
    ui::focusable(
        ui::named(div(), Role::Button, id.clone(), label.clone()),
        th,
    )
    .track_focus(&ui::focus_handle(&id.into(), cx))
    .aria_selected(selected)
    .px(px(10.))
    .py(px(3.))
    .rounded(px(7.))
    .bg(bg)
    .text_color(fg)
    .text_size(px(12.))
    .cursor_pointer()
    .child(label)
}

impl Render for Dialogs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        div().children(self.dialog_layer(&th, window, cx))
    }
}

impl Dialogs {
    pub(crate) fn new(store: Entity<LibraryStore>, focus: FocusHandle) -> Self {
        Self {
            store,
            dialog: None,
            focus,
        }
    }

    /// The actions that do the same wherever an item is listed. `ids` is what moves with it.
    pub(crate) fn perform(
        &mut self,
        act: Act,
        id: Arc<str>,
        ids: Vec<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match act {
            Act::Move => self.open_move(ids, window, cx),
            Act::Tags => self.open_tags(id, cx),
            Act::SaveTemplate => self.store.update(cx, |s, cx| s.save_as_template(&id, cx)),
            Act::ExportTemplate => self.store.update(cx, |s, cx| s.export_template(&id, cx)),
            _ => {}
        }
    }

    /// Drops any dialog without a fade, for when what it was about is gone.
    pub(crate) fn clear(&mut self, cx: &mut Context<Self>) {
        if self.dialog.take().is_some() {
            cx.notify();
        }
    }

    fn show(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog { kind, open: true });
        cx.notify();
    }

    /// The folders in the move dialog that the search leaves, `None` being the root.
    pub(crate) fn move_destinations(&self) -> Vec<Option<&str>> {
        match self.dialog.as_ref().filter(|d| d.open).map(|d| &d.kind) {
            Some(Kind::Move(d)) => d
                .shown
                .iter()
                .map(|&i| d.folders[i].id.as_deref())
                .collect(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn open_move(
        &mut self,
        ids: Vec<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(library) = self.store.read(cx).library() else {
            return;
        };
        let ids: Vec<String> = ids.iter().map(|i| i.to_string()).collect();
        let moving: HashSet<&str> = ids.iter().map(String::as_str).collect();
        // The one folder they all sit in, where moving them would do nothing.
        let mut parents = ids.iter().map(|id| {
            let parent = library.slot(id).and_then(|s| library.get(s)?.parent);
            parent.and_then(|p| Some(library.get(p)?.id))
        });
        let here = parents.next().filter(|first| parents.all(|p| p == *first));
        let mut folders = Vec::new();
        if here != Some(None) {
            let name = ui::t!(cx, library.itemMenu.workspace);
            folders.push(Destination {
                id: None,
                lower: name.to_lowercase(),
                name,
            });
        }
        let mut rows = Vec::new();
        library.folder_rows(&mut rows);
        // Everything inside a moved folder or the templates folder is left out with it.
        let mut inside = u16::MAX;
        for row in rows {
            if row.depth > inside {
                continue;
            }
            inside = u16::MAX;
            let (Some(item), Some((id, name))) =
                (library.get(row.slot), library.handles(row.slot))
            else {
                continue;
            };
            if moving.contains(&**id) || item.is_templates_root {
                inside = row.depth;
            } else if here != Some(Some(item.id)) {
                folders.push(Destination {
                    id: Some(id.clone()),
                    name: name.clone().into(),
                    lower: name.to_lowercase(),
                });
            }
        }
        let input = cx.new(|cx| EditableTextState::new(StringStorage::from(""), cx));
        let search = cx.subscribe(&input, |this, input, _: &TextChanged, cx| {
            let query = input.read(cx).as_str().trim().to_lowercase();
            let Some(Kind::Move(d)) = this.dialog.as_mut().map(|d| &mut d.kind) else {
                return;
            };
            d.shown.clear();
            let found = d.folders.iter().enumerate();
            d.shown
                .extend(found.filter(|(_, f)| f.lower.contains(&query)).map(|f| f.0));
            d.cursor = 0;
            d.scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        });
        let handle = input.focus_handle(cx);
        // The modal notes what to return focus to as it first draws, so the field waits for that.
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| window.focus(&handle, cx));
        });
        let dialog = MoveDialog {
            ids,
            shown: (0..folders.len()).collect(),
            folders,
            cursor: 0,
            input,
            scroll: UniformListScrollHandle::new(),
            _search: search,
        };
        self.show(Kind::Move(dialog), cx);
    }

    pub(crate) fn open_tags(&mut self, id: Arc<str>, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let Some(library) = store.library() else {
            return;
        };
        let Some(slot) = library.slot(&id) else {
            return;
        };
        let Some((_, name)) = library.handles(slot) else {
            return;
        };
        let dialog = TagDialog {
            name: name.clone(),
            tags: library.tags(slot).map(Into::into).collect(),
            all: store.tag_registry().to_vec(),
            adding: None,
            id,
        };
        self.show(Kind::Tags(dialog), cx);
    }

    pub(super) fn confirm_tag_delete(
        &mut self,
        tag: String,
        count: u32,
        cx: &mut Context<Self>,
    ) {
        self.show(Kind::DeleteTag { tag, count }, cx);
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.dialog {
            dialog.open = false;
            if let Kind::Tags(tags) = &mut dialog.kind {
                tags.adding = None;
            }
        }
        cx.notify();
    }

    pub(crate) fn is_open(&self) -> bool {
        self.dialog.as_ref().is_some_and(|d| d.open)
    }

    /// The system's back: the new tag's field first, then the dialog. False with neither.
    pub(crate) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(dialog) = self.dialog.as_ref().filter(|d| d.open) else {
            return false;
        };
        if let Kind::Tags(TagDialog {
            adding: Some(_), ..
        }) = dialog.kind
        {
            if let Some(Kind::Tags(d)) = self.dialog.as_mut().map(|d| &mut d.kind) {
                d.adding = None;
            }
            ui::focus(&"tag-dialog-create".into(), window, cx);
            cx.notify();
        } else {
            self.close_dialog(cx);
            window.focus(&self.focus, cx);
        }
        true
    }

    fn confirm_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.as_ref().filter(|d| d.open) else {
            return;
        };
        match &dialog.kind {
            Kind::Move(d) => {
                let Some(&at) = d.shown.get(d.cursor) else {
                    return;
                };
                let (ids, parent) = (d.ids.clone(), d.folders[at].id.clone());
                self.store
                    .update(cx, |s, cx| s.move_nodes(ids, parent.as_deref(), cx));
            }
            Kind::Tags(_) => return self.end_new_tag(true, window, cx),
            Kind::DeleteTag { tag, .. } => {
                let tag = tag.clone();
                self.store.update(cx, |s, cx| s.delete_tag(&tag, cx));
            }
        }
        self.close_dialog(cx);
        window.focus(&self.focus, cx);
    }

    fn step_destination(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(Kind::Move(d)) = self.dialog.as_mut().map(|d| &mut d.kind) {
            d.cursor = d
                .cursor
                .saturating_add_signed(by)
                .min(d.shown.len().saturating_sub(1));
            d.scroll.scroll_to_item(d.cursor, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn toggle_item_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        let Some(Kind::Tags(d)) = self.dialog.as_mut().map(|d| &mut d.kind) else {
            return;
        };
        let added = match d.tags.iter().position(|t| t == tag) {
            Some(at) => {
                d.tags.remove(at);
                false
            }
            None => {
                d.tags.push(tag.to_owned());
                if !d.all.iter().any(|t| t == tag) {
                    d.all.push(tag.to_owned());
                }
                true
            }
        };
        let (id, tags, tag) = (d.id.clone(), d.tags.clone(), tag.to_owned());
        self.store.update(cx, |s, cx| {
            s.set_tags(&id, tags, cx);
            if added {
                s.add_registry_tags(vec![tag], cx);
            }
        });
        cx.notify();
    }

    fn start_new_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| EditableTextState::new(StringStorage::from(""), cx));
        let handle = input.focus_handle(cx);
        window.focus(&handle, cx);
        let blur = cx.on_blur(&handle, window, |this, window, cx| {
            this.end_new_tag(false, window, cx)
        });
        if let Some(Kind::Tags(d)) = self.dialog.as_mut().map(|d| &mut d.kind) {
            d.adding = Some((input, blur));
        }
        cx.notify();
    }

    fn end_new_tag(&mut self, refocus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Kind::Tags(d)) = self.dialog.as_mut().map(|d| &mut d.kind) else {
            return;
        };
        let Some((input, _)) = d.adding.take() else {
            return;
        };
        let tag = normalize_tag(input.read(cx).as_str());
        if !tag.is_empty() && !d.tags.contains(&tag) {
            self.toggle_item_tag(&tag, cx);
        }
        if refocus {
            // Its field is gone, so the dialog takes the keys back.
            ui::focus(&"tag-dialog-create".into(), window, cx);
        }
        cx.notify();
    }

    fn move_body(&self, d: &MoveDialog, th: &Theme, cx: &mut Context<Self>) -> Div {
        let p = &th.tokens.palette;
        let search = ui::t!(cx, library.itemMenu.searchFolders);
        let field = ui::named(
            div(),
            Role::SearchInput,
            "sidebar-move-search",
            search.clone(),
        )
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(34.))
        .px(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(p.control_edge)
        .child(icon(icons::SEARCH, px(14.), p.muted))
        .child(
            div().flex_1().min_w_0().child(
                text_input("sidebar-move-search-text")
                    .state(d.input.downgrade())
                    .placeholder(search)
                    .placeholder_color(p.muted)
                    .caret_color(th.recipes.field.caret)
                    .selection_color(th.recipes.field.selection)
                    .whitespace_nowrap()
                    .w_full(),
            ),
        );
        let label = ui::t!(cx, library.itemMenu.moveTo);
        let list = if d.shown.is_empty() {
            message(th, ui::t!(cx, library.explorerTree.emptySearch)).into_any_element()
        } else {
            uniform_list(
                "sidebar-move-rows",
                d.shown.len(),
                cx.processor(Self::destination_rows),
            )
            .track_scroll(&d.scroll)
            .size_full()
            .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(th.tokens.space.md)
            .capture_action(cx.listener(|this, _: &NavUp, _, cx| {
                cx.stop_propagation();
                this.step_destination(-1, cx);
            }))
            .capture_action(cx.listener(|this, _: &NavDown, _, cx| {
                cx.stop_propagation();
                this.step_destination(1, cx);
            }))
            .child(field)
            .child(
                ui::named(div(), Role::ListBox, "sidebar-move-list", label)
                    .h(px(ROW_HEIGHT * 9.))
                    .child(list),
            )
    }

    fn destination_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let th = Theme::get(cx);
        let p = &th.tokens.palette;
        let Some(Kind::Move(d)) = self.dialog.as_ref().map(|d| &d.kind) else {
            return Vec::new();
        };
        let library = self.store.read(cx).library();
        range
            .filter_map(|at| Some((at, &d.folders[*d.shown.get(at)?])))
            .map(|(at, folder)| {
                // Excluded folders would break an indented tree, so each row says where it is.
                let path: Option<String> = library.and_then(|l| {
                    let chain = l.folder_chain(l.slot(folder.id.as_deref()?)?);
                    let names = chain.iter().rev().skip(1).rev();
                    let names: Vec<&str> =
                        names.filter_map(|&s| l.get(s).map(|i| i.name)).collect();
                    (!names.is_empty()).then(|| names.join(" / "))
                });
                let key = folder.id.as_deref().unwrap_or("root");
                let selected = at == d.cursor;
                ui::named(
                    div(),
                    Role::ListBoxOption,
                    SharedString::from(format!("sidebar-move-{key}")),
                    folder.name.clone(),
                )
                .aria_selected(selected)
                .flex()
                .items_center()
                .gap(px(GAP))
                .w_full()
                .h(px(ROW_HEIGHT))
                .px(px(8.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_color(if selected { p.fg } else { p.fg_soft })
                .when(selected, |d| d.bg(p.press))
                .when(!selected, |d| {
                    let hover = p.hover;
                    d.hover_style(move |s| s.bg(hover))
                })
                .child(icon(icons::FOLDER, px(15.), p.muted))
                .child(div().min_w_0().truncate().child(folder.name.clone()))
                .children(path.map(|path| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child(path)
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Kind::Move(d)) = this.dialog.as_mut().map(|d| &mut d.kind) {
                        d.cursor = at;
                        cx.notify();
                    }
                }))
                .into_any_element()
            })
            .collect()
    }

    fn tags_body(&self, d: &TagDialog, th: &Theme, cx: &mut Context<Self>) -> Div {
        let p = &th.tokens.palette;
        let heading = |text: SharedString| {
            th.text(div(), &th.recipes.text.eyebrow)
                .child(SharedString::from(str::to_uppercase(&text)))
        };
        let mut active = div().flex().flex_wrap().gap(px(6.)).min_h(px(24.));
        if d.tags.is_empty() {
            active = active.child(
                th.text(div(), &th.recipes.text.muted)
                    .child(ui::t!(cx, library.tagDialog.noTags)),
            );
        }
        for tag in &d.tags {
            let remove = tag.clone();
            active = active.child(
                chip(
                    format!("tag-dialog-on-{tag}"),
                    format!("#{tag}"),
                    true,
                    th,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_item_tag(&remove, cx))),
            );
        }
        let available: Vec<&String> = d.all.iter().filter(|t| !d.tags.contains(t)).collect();
        let available = (!available.is_empty()).then(|| {
            let mut chips = div()
                .id("tag-dialog-available")
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .max_h(px(160.))
                .overflow_y_scroll();
            for tag in available {
                let add = tag.clone();
                chips = chips.child(
                    chip(
                        format!("tag-dialog-add-{tag}"),
                        format!("#{tag}"),
                        false,
                        th,
                        cx,
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_item_tag(&add, cx)),
                    ),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(heading(ui::t!(cx, library.tagDialog.available)))
                .child(chips)
        });
        let create = match &d.adding {
            Some((input, _)) => ui::named(
                div(),
                Role::TextInput,
                "tag-dialog-input",
                ui::t!(cx, library.tagDialog.createNew),
            )
            .flex()
            .gap(px(6.))
            .border_b_1()
            .border_color(p.signal_ink)
            .child(div().text_color(p.muted).child("#"))
            .child(
                div().flex_1().min_w_0().child(
                    text_input("tag-dialog-input-text")
                        .state(input.downgrade())
                        .placeholder(ui::t!(cx, library.tagDialog.placeholder))
                        .placeholder_color(p.muted)
                        .caret_color(th.recipes.field.caret)
                        .selection_color(th.recipes.field.selection)
                        .whitespace_nowrap()
                        .w_full(),
                ),
            )
            .into_any_element(),
            None => div()
                .flex()
                .child(
                    ui::button_with_icon(
                        "tag-dialog-create",
                        ui::t!(cx, library.tagDialog.createNew),
                        Some(icons::PLUS),
                        false,
                        th,
                    )
                    .track_focus(&ui::focus_handle(&"tag-dialog-create".into(), cx))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.start_new_tag(window, cx)),
                    ),
                )
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(th.tokens.space.md)
            .child(ui::t!(cx, library.tagDialog.description, name = d.name))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(heading(ui::t!(cx, library.tagDialog.activeTags)))
                    .child(active),
            )
            .children(available)
            .child(create)
    }

    fn dialog_layer(
        &self,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let dialog = self.dialog.as_ref()?;
        let button = |id: &'static str, label: SharedString, cx: &App| {
            ui::button(id, label, false, th).track_focus(&ui::focus_handle(&id.into(), cx))
        };
        let cancel = button("sidebar-dialog-cancel", ui::t!(cx, common.cancel), cx).on_click(
            cx.listener(|this, _, window, cx| {
                this.close_dialog(cx);
                window.focus(&this.focus, cx);
            }),
        );
        let (title, body, confirm) = match &dialog.kind {
            Kind::Move(d) => (
                ui::t!(cx, library.itemMenu.moveTo),
                self.move_body(d, th, cx),
                Some(button(
                    "sidebar-dialog-confirm",
                    ui::t!(cx, library.itemMenu.moveHere),
                    cx,
                )),
            ),
            Kind::Tags(d) => (
                ui::t!(cx, library.tagDialog.title),
                self.tags_body(d, th, cx),
                None,
            ),
            Kind::DeleteTag { tag, count } => (
                ui::t!(cx, library.semanticTags.deleteUsedTitle),
                div().child(ui::t!(
                    cx,
                    library.semanticTags.deleteUsedDescription,
                    count = *count,
                    tag = tag
                )),
                Some(
                    button(
                        "sidebar-dialog-confirm",
                        ui::t!(cx, library.semanticTags.deleteUsedAction),
                        cx,
                    )
                    .text_color(th.tokens.palette.destructive_text),
                ),
            ),
        };
        let footer = confirm.map(|confirm| {
            div()
                .flex()
                .justify_end()
                .gap(th.tokens.space.sm)
                .child(cancel)
                .child(confirm.on_click(
                    cx.listener(|this, _, window, cx| this.confirm_dialog(window, cx)),
                ))
        });
        let content = div()
            .flex()
            .flex_col()
            .gap(th.tokens.space.md)
            .text_color(th.tokens.palette.fg)
            .child(body)
            .children(footer);
        let me = cx.entity();
        let dismiss = {
            let me = me.clone();
            move |_: &mut Window, cx: &mut App| me.update(cx, |this, cx| this.close_dialog(cx))
        };
        let confirm = move |window: &mut Window, cx: &mut App| {
            me.update(cx, |this, cx| this.confirm_dialog(window, cx))
        };
        let open = dialog.open;
        let layer = ui::presence("sidebar-dialog-presence", open, th, window, cx, |phase| {
            ui::controls::modal(th, DIALOG, title, content, dismiss, confirm, &phase, cx)
                .into_any_element()
        })?;
        let mut view = window.viewport_size();
        // Centred in what the on-screen keyboard leaves.
        view.height -= cx
            .try_global::<editor::Insets>()
            .map_or(px(0.), |i| i.0.ime.bottom);
        Some(
            deferred(
                anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .relative()
                        .w(view.width)
                        .h(view.height)
                        .font_family(th.tokens.fonts.ui.clone())
                        .text_size(px(13.))
                        .child(layer),
                ),
            )
            .priority(8),
        )
    }
}
