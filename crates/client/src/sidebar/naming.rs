use super::*;

/// A name being edited where the item is listed.
pub(crate) struct Renaming {
    pub(crate) id: Arc<str>,
    pub(crate) name: Arc<str>,
    pub(crate) input: Entity<EditableTextState>,
    /// A new note, whose template fields wait for its name.
    unfilled: bool,
    _blur: Subscription,
}

/// Created, and waiting to show up in the library to be named.
pub(super) struct Unnamed {
    id: String,
    unfilled: bool,
}

impl Renaming {
    /// Takes the keys, with the whole name selected.
    pub(crate) fn start<T: 'static>(
        id: Arc<str>,
        name: Arc<str>,
        window: &mut Window,
        cx: &mut Context<T>,
        blur: fn(&mut T, &mut Context<T>),
    ) -> Self {
        let input = cx.new(|cx| EditableTextState::new(StringStorage::from(&*name), cx));
        input.update(cx, |s, cx| s.select_document(cx));
        let handle = input.focus_handle(cx);
        window.focus(&handle, cx);
        let _blur = cx.on_blur(&handle, window, move |this, _, cx| blur(this, cx));
        Self {
            id,
            name,
            input,
            unfilled: false,
            _blur,
        }
    }

    /// Tauri's rules: a blank or unchanged name cancels.
    pub(crate) fn commit(self, store: &Entity<LibraryStore>, cx: &mut App) {
        let typed = self.input.read(cx).as_str().trim().to_owned();
        if !typed.is_empty() && typed != *self.name {
            store.update(cx, |s, cx| s.rename(&self.id, &typed, cx));
        }
    }

    /// The underlined field; `text_id` is for the input inside it.
    pub(crate) fn field(
        &self,
        id: &'static str,
        text_id: &'static str,
        label: SharedString,
        th: &Theme,
    ) -> Div {
        div()
            .border_b_1()
            .border_color(th.tokens.palette.signal_ink)
            .child(
                ui::named(div(), Role::TextInput, id, label).child(
                    text_input(text_id)
                        .state(self.input.downgrade())
                        .caret_color(th.recipes.field.caret)
                        .selection_color(th.recipes.field.selection)
                        .whitespace_nowrap()
                        .w_full(),
                ),
            )
    }
}

pub(super) enum New {
    Folder,
    Note(Source),
}

impl Sidebar {
    /// Creates the templates folder on first use, so an unsynced device can't add a second one.
    pub(super) fn open_templates(&mut self, cx: &mut Context<Self>) {
        let created = self.store.update(cx, |s, cx| s.ensure_templates_root(cx));
        self.show_templates(created, cx);
    }

    pub(super) fn import_templates(&mut self, cx: &mut Context<Self>) {
        let imported = template_files::import(&self.store, cx);
        self.show_templates(imported, cx);
    }

    fn show_templates(&mut self, folder: Task<Option<String>>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let Some(id) = folder.await else { return };
            this.update(cx, |this, cx| {
                if this.page.shown {
                    return this.enter(Some(id.into()), cx);
                }
                cx.global_mut::<ExpandedFolders>().0.insert(id.into());
                this.rebuild(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn new_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let created = self.store.update(cx, |s, cx| s.ensure_templates_root(cx));
        cx.spawn_in(window, async move |this, cx| {
            let Some(root) = created.await else { return };
            this.update_in(cx, |this, window, cx| {
                this.create(New::Note(Source::Blank), Some(root.into()), window, cx)
            })
            .ok();
        })
        .detach();
    }

    pub fn start_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.tree.index_of(id) else {
            return;
        };
        let row = &self.tree.rows()[at];
        if row.templates_root {
            return;
        }
        let (id, name) = (row.id.clone(), row.name.clone());
        self.begin_rename(id, name, false, window, cx);
        self.reveal(at);
    }

    pub(super) fn begin_rename(
        &mut self,
        id: Arc<str>,
        name: Arc<str>,
        recent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_rename(true, cx);
        self.page.renaming_recent = recent;
        self.renaming = Some(Renaming::start(id, name, window, cx, |this, cx| {
            this.end_rename(true, cx)
        }));
        cx.notify();
    }

    pub(super) fn end_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        let unfilled = renaming.unfilled.then(|| renaming.id.clone());
        if commit {
            renaming.commit(&self.store, cx);
        }
        if let Some(id) = unfilled {
            self.store.update(cx, |s, cx| s.fill_fields(&id, cx));
        }
        cx.notify();
    }

    pub(super) fn start_pending_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new = self.pending_rename.as_ref();
        let Some(at) = new.and_then(|new| self.tree.index_of(&new.id)) else {
            return;
        };
        let Some(new) = self.pending_rename.take() else {
            return;
        };
        self.tree.move_to(at, false);
        self.start_rename(&new.id, window, cx);
        if let Some(renaming) = self.renaming.as_mut().filter(|r| *r.id == *new.id) {
            renaming.unfilled = new.unfilled;
        }
    }

    pub fn new_note(
        &mut self,
        parent: Option<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.create(New::Note(Source::FolderDefault), parent, window, cx);
    }

    pub fn new_folder(
        &mut self,
        parent: Option<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.create(New::Folder, parent, window, cx);
    }

    pub(super) fn create(
        &mut self,
        what: New,
        parent: Option<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let base = match what {
            New::Folder => ui::t!(cx, library.createNew.unnamedFolder),
            New::Note(_) => ui::t!(cx, library.createNew.untitledCanvas),
        };
        let unfilled = matches!(&what, New::Note(s) if !matches!(s, Source::Blank));
        let Some(library) = self.store.read(cx).library() else {
            return ui::toast_error(ui::t!(cx, library.notReady), cx);
        };
        let name = library.unique_name(&base, parent.as_deref().and_then(|p| library.slot(p)));
        let created = self.store.update(cx, |s, cx| {
            let parent = parent.as_deref();
            match what {
                New::Folder => s.create_folder(&name, parent, cx),
                New::Note(source) => s.create_note(&name, parent, source, Naming::Pending, cx),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(id) = created.await else { return };
            this.update_in(cx, |this, window, cx| {
                // The new row has to be on screen to be named.
                if let (Some(parent), Some(library)) = (parent, this.store.read(cx).library())
                    && let Some(slot) = library.slot(&parent)
                {
                    let chain: Vec<Arc<str>> = library
                        .folder_chain(slot)
                        .into_iter()
                        .filter_map(|s| Some(library.handles(s)?.0.clone()))
                        .collect();
                    if this.page.shown {
                        this.page.trail = chain.clone();
                    }
                    cx.global_mut::<ExpandedFolders>().0.extend(chain);
                } else if this.page.shown {
                    this.page.trail.clear();
                }
                if !this.search.read(cx).as_str().is_empty() {
                    this.clear_search(cx);
                }
                this.apply_query(String::new(), cx);
                this.tags.active.clear();
                let new = Unnamed { id, unfilled };
                // One that never got to be named keeps the name it was made with.
                if let Some(old) = this.pending_rename.replace(new).filter(|n| n.unfilled) {
                    this.store.update(cx, |s, cx| s.fill_fields(&old.id, cx));
                }
                this.rebuild(cx);
                this.start_pending_rename(window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The field in place of the name being edited; Enter and Escape hand the keys back to the list.
    pub(super) fn rename_field(
        &self,
        renaming: &Renaming,
        name: SharedString,
        th: &Theme,
        cx: &Context<Self>,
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
    }
}
