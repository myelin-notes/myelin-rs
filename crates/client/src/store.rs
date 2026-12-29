//! What the library UI draws from, kept current without it locking the repository, and every library edit.

use std::{collections::HashSet, io, sync::Arc, time::Duration};

use gpui::{App, AppContext as _, Context, Entity, PathPromptOptions, Task};
use myelin_core::{
    doc::Document,
    repository::{
        FsStorage, Node, Repository, RepositoryConfig,
        library::{Library, free_name, is_templates_root},
        note_json,
        remote::oauth::now_ms,
    },
};

use crate::{
    sync::{RepoEvent, RepositorySync, SharedRepository},
    templates,
    thumbnails::Thumbnails,
    writer::Touched,
};

pub const UNDO_WINDOW: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryState {
    Loading,
    SetupRequired,
    Ready,
    /// The repository could not be opened; `RepositoryStatus::last_error` says why.
    Unavailable,
}

/// Notices that the library is now another repository's.
#[derive(Default)]
pub(crate) struct SharedRepositoryId(Option<SharedRepository>);

impl SharedRepositoryId {
    pub(crate) fn changed(&mut self, now: Option<&SharedRepository>) -> bool {
        let same = match (&self.0, now) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        self.0 = now.cloned();
        !same
    }
}

/// Hidden, not yet deleted.
struct PendingDelete {
    token: u64,
    repository: SharedRepository,
    ids: Vec<String>,
    toast: u64,
}

pub struct LibraryStore {
    sync: Entity<RepositorySync>,
    thumbnails: Entity<Thumbnails>,
    /// The repository `library` was read from.
    repository: Option<SharedRepository>,
    library: Option<Box<Library>>,
    tags: Vec<String>,
    deletes: Vec<PendingDelete>,
    next_token: u64,
    last_state: LibraryState,
}

fn tag_names(registry: &serde_json::Value) -> impl Iterator<Item = &str> {
    registry
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
}

impl LibraryStore {
    pub fn new(
        sync: Entity<RepositorySync>,
        thumbnails: Entity<Thumbnails>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&sync, Self::on_repository).detach();
        cx.observe(&sync, |this, _, cx| {
            let state = this.state(cx);
            if std::mem::replace(&mut this.last_state, state) != state {
                cx.notify();
            }
        })
        .detach();
        Self {
            sync,
            thumbnails,
            repository: None,
            library: None,
            tags: Vec::new(),
            deletes: Vec::new(),
            next_token: 0,
            last_state: LibraryState::Loading,
        }
    }

    /// `None` until the repository has been read.
    pub fn library(&self) -> Option<&Library> {
        self.library.as_deref()
    }

    pub fn repository(&self) -> Option<&SharedRepository> {
        self.repository.as_ref()
    }

    pub fn tag_registry(&self) -> &[String] {
        &self.tags
    }

    /// A sign-in still being checked never hides the local copy.
    pub fn state(&self, cx: &App) -> LibraryState {
        let status = self.sync.read(cx).status();
        let github = matches!(status.config, RepositoryConfig::GitHub { .. });
        if !status.config.is_complete() || (github && status.needs_sign_in) {
            return LibraryState::SetupRequired;
        }
        match &self.library {
            // An empty device is still downloading.
            Some(library) if status.initializing && library.is_empty() => LibraryState::Loading,
            Some(_) => LibraryState::Ready,
            None if !status.initializing && status.last_error.is_some() => {
                LibraryState::Unavailable
            }
            None => LibraryState::Loading,
        }
    }

    fn on_repository(
        &mut self,
        _: Entity<RepositorySync>,
        event: &RepoEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            RepoEvent::Opened {
                repository,
                library,
            } => {
                let Some(mut library) = library.borrow_mut().take() else {
                    return;
                };
                for delete in &self.deletes {
                    if Arc::ptr_eq(&delete.repository, repository) {
                        library.hide(&delete.ids);
                    }
                }
                self.tags = self
                    .sync
                    .read(cx)
                    .settings()
                    .map(|s| tag_names(&s.tag_registry).map(Into::into).collect())
                    .unwrap_or_default();
                self.repository = Some(repository.clone());
                self.library = Some(library);
                cx.notify();
            }
            RepoEvent::Changed(delta) => {
                let Some(library) = &mut self.library else {
                    return;
                };
                let nodes = !delta.upserted.is_empty() || !delta.removed.is_empty();
                if delta.full {
                    let kept: HashSet<&str> =
                        delta.upserted.iter().map(|n| n.id.as_str()).collect();
                    let gone: Vec<String> = library
                        .ids()
                        .filter(|id| !kept.contains(id))
                        .map(str::to_owned)
                        .collect();
                    library.apply(&delta.upserted, gone.iter().map(String::as_str));
                    self.forget_thumbnails(&delta.upserted, gone, cx);
                } else if nodes {
                    library.apply(&delta.upserted, delta.removed.iter().map(String::as_str));
                    self.forget_thumbnails(&delta.upserted, delta.removed.clone(), cx);
                }
                let tags = !tag_names(&delta.settings.tag_registry)
                    .eq(self.tags.iter().map(String::as_str));
                if tags {
                    self.tags = tag_names(&delta.settings.tag_registry)
                        .map(Into::into)
                        .collect();
                }
                if delta.full || nodes || tags {
                    cx.notify();
                }
            }
            RepoEvent::Switched => {
                self.commit_deletes(cx);
                self.repository = None;
                self.library = None;
                self.tags.clear();
                cx.notify();
            }
        }
    }

    /// Keeps thumbnails in step with what a write or a sync removed, or brought back.
    fn forget_thumbnails(&self, upserted: &[Node], removed: Vec<String>, cx: &mut App) {
        self.thumbnails.update(cx, |t, cx| {
            if let Some(files) = t.files() {
                files.restore(upserted.iter().map(|n| n.id.as_str()));
            }
            if !removed.is_empty() {
                t.remove(removed, cx);
            }
        });
    }

    fn not_ready(cx: &mut App) {
        ui::toast_error(ui::t!(cx, library.notReady), cx);
    }

    /// Runs `edit` after every edit issued before it, and tells the user if it fails.
    fn edit<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Repository<FsStorage>) -> io::Result<(T, Vec<String>)>
        + Send
        + 'static,
    ) -> Task<Option<T>> {
        self.edit_content(cx, |r| {
            edit(r).map(|(value, ids)| (value, Touched::from(ids)))
        })
    }

    /// `edit` for one that may change the content of an open note.
    fn edit_content<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Repository<FsStorage>) -> io::Result<(T, Touched)> + Send + 'static,
    ) -> Task<Option<T>> {
        let sync = self.sync.read(cx);
        let Some(repository) = sync.repository().cloned() else {
            Self::not_ready(cx);
            return Task::ready(None);
        };
        let done = sync.write(cx, repository, edit);
        cx.spawn(async move |_, cx| match done.await.ok()? {
            Ok(value) => Some(value),
            Err(e) => {
                cx.update(|cx| ui::toast_error(ui::t!(cx, library.editFailed, reason = e), cx));
                None
            }
        })
    }

    pub fn rename(&mut self, id: &str, name: &str, cx: &mut Context<Self>) {
        let (id, name) = (id.to_owned(), name.to_owned());
        self.edit(cx, move |r| {
            r.rename(&id, &name, now_ms())?;
            Ok(((), vec![id]))
        })
        .detach();
    }

    /// Resolves to the new folder's id.
    pub fn create_folder(
        &mut self,
        name: &str,
        parent: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Task<Option<String>> {
        let (name, parent) = (name.to_owned(), parent.map(str::to_owned));
        self.edit(cx, move |r| {
            let node = r.create_folder(&name, parent.as_deref(), now_ms())?;
            Ok((node.id.clone(), vec![node.id]))
        })
    }

    /// A new note from the folder's default template, or blank without one. Resolves to its id.
    pub fn create_note(
        &mut self,
        name: &str,
        parent: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Task<Option<String>> {
        let folder = parent.map(str::to_owned);
        let default = move |r: &Repository<FsStorage>| {
            let id = r.get(folder.as_deref()?)?.extra.get("defaultTemplateId")?;
            id.as_str().map(str::to_owned)
        };
        self.create_canvas(name, parent, default, cx)
    }

    pub fn create_blank(
        &mut self,
        name: &str,
        parent: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Task<Option<String>> {
        self.create_canvas(name, parent, |_| None, cx)
    }

    /// A new note with the template's content, media and tags. Resolves to its id. Its fields stay
    /// as typed until `fill_fields`, when its name is final.
    pub fn create_from_template(
        &mut self,
        template: &str,
        name: &str,
        parent: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Task<Option<String>> {
        let template = template.to_owned();
        self.create_canvas(name, parent, |_| Some(template), cx)
    }

    /// Blank if the template is gone, as in Tauri.
    fn create_canvas(
        &mut self,
        name: &str,
        parent: Option<&str>,
        template: impl FnOnce(&Repository<FsStorage>) -> Option<String> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Option<String>> {
        let (name, parent) = (name.to_owned(), parent.map(str::to_owned));
        self.edit(cx, move |r| {
            let source = match template(r) {
                Some(id) => match r.load_document(&id) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                    doc => Some((doc?, r.get(&id).map(|n| n.tags.clone()).unwrap_or_default())),
                },
                None => None,
            };
            let (doc, tags) = source.unwrap_or_else(|| {
                // Its layer tells sync that every copy began here, so their edits merge.
                let mut doc = Document::new();
                doc.add_layer();
                (doc, Vec::new())
            });
            let node = r.create_document(&name, parent.as_deref(), &doc, now_ms())?;
            if !tags.is_empty() {
                r.set_tags(&node.id, tags, now_ms())?;
            }
            Ok((node.id.clone(), vec![node.id]))
        })
    }

    /// Replaces `{title}`, `{folder}`, `{date}` and the like with the note's own. Does nothing to a
    /// template, which has to keep them.
    pub fn fill_fields(&mut self, id: &str, cx: &mut Context<Self>) -> Task<Option<()>> {
        let id = id.to_owned();
        let (at, locale) = (chrono::Local::now().naive_local(), ui::i18n::locale(cx));
        self.edit_content(cx, move |r| {
            let unchanged = Ok(((), Touched::default()));
            let Some(node) = r.get(&id) else {
                return unchanged;
            };
            let parent = node.parent_id.as_deref().and_then(|p| r.get(p));
            if parent.is_some_and(is_templates_root) {
                return unchanged;
            }
            let title = node.name.clone();
            let folder = parent.map(|p| p.name.clone()).unwrap_or_default();
            let mut doc = r.load_document(&id)?;
            if doc.fill_fields(|name| templates::field(name, &title, &folder, at, locale)) == 0
            {
                return unchanged;
            }
            r.save_document(&id, &doc, now_ms())?;
            let touched = Touched {
                ids: vec![id.clone()],
                content: vec![id],
            };
            Ok(((), touched))
        })
    }

    /// Shown at once, and put back if the write fails.
    pub fn move_nodes(
        &mut self,
        ids: Vec<String>,
        parent: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let shown = match &mut self.library {
            Some(library) => library.reparent(&ids, parent),
            None => Vec::new(),
        };
        let repository = self.repository.clone();
        let parent = parent.map(str::to_owned);
        let target = parent.clone();
        let done = self.edit(cx, move |r| {
            let moved = r.move_many(&ids, target.as_deref(), now_ms())?;
            Ok(((), moved))
        });
        if !shown.is_empty() {
            cx.notify();
        }
        cx.spawn(async move |this, cx| {
            if done.await.is_some() {
                return;
            }
            this.update(cx, |this, cx| {
                this.put_back(repository, shown, parent.as_deref(), cx)
            })
            .ok();
        })
        .detach();
    }

    fn put_back(
        &mut self,
        repository: Option<SharedRepository>,
        shown: Vec<(Arc<str>, Option<Arc<str>>)>,
        moved_to: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let same = matches!(
            (&self.repository, &repository),
            (Some(a), Some(b)) if Arc::ptr_eq(a, b)
        );
        let (true, Some(library)) = (same, &mut self.library) else {
            return;
        };
        for (id, was) in shown {
            // Unless sync has since put it somewhere else.
            let parent = library.slot(&id).and_then(|s| library.get(s)?.parent);
            if parent.and_then(|p| Some(library.get(p)?.id)) == moved_to {
                library.reparent(&[id], was.as_deref());
            }
        }
        cx.notify();
    }

    /// Copies a note into the templates folder, creating that if need be.
    pub fn save_as_template(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(library) = &self.library else {
            return Self::not_ready(cx);
        };
        let Some(source) = library.slot(id).and_then(|s| library.get(s)) else {
            return;
        };
        let shown = source.name.to_owned();
        let name = match library.templates_root() {
            Some(root) => library.unique_name(source.name, Some(root)),
            None => shown.clone(),
        };
        let id = id.to_owned();
        let done = self.edit(cx, move |r| {
            let doc = r.load_document(&id)?;
            let root = r.ensure_templates_root(now_ms())?;
            let node = r.create_document(&name, Some(&root.id), &doc, now_ms())?;
            Ok(((), vec![root.id, node.id]))
        });
        cx.spawn(async move |_, cx| {
            if done.await.is_some() {
                cx.update(|cx| {
                    let text = ui::t!(cx, library.templates.savedAsTemplate, name = shown);
                    ui::toast(text, ui::icons::TEMPLATE, cx);
                });
            }
        })
        .detach();
    }

    /// Asks where to put a template's file.
    pub fn export_template(&mut self, id: &str, cx: &mut Context<Self>) {
        let library = self.library.as_deref();
        let name = library.and_then(|l| Some(l.get(l.slot(id)?)?.name.to_owned()));
        let (Some(repository), Some(name)) = (self.repository.clone(), name) else {
            return Self::not_ready(cx);
        };
        let stem = editor::blocks::page::export::file_stem(&name);
        let id = id.to_owned();
        let read = move || {
            let repository = repository.lock().unwrap();
            let node = repository.get(&id).ok_or(io::ErrorKind::NotFound)?;
            note_json::write(node, &repository.load_document(&id)?)
        };
        let saved = save_file(stem, read, cx);
        cx.spawn(async move |_, cx| {
            if let Err(e) = saved.await {
                log::warn!("a template was not exported: {e}");
                cx.update(|cx| ui::toast_error(ui::t!(cx, library.templates.exportFailed), cx));
            }
        })
        .detach();
    }

    /// Asks for template files and adds them all, or none if one can't be read. Resolves to the
    /// templates folder's id once they are in it.
    pub fn import_templates(&mut self, cx: &mut Context<Self>) -> Task<Option<String>> {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let paths = picked.await.ok()?.unwrap_or_else(|e| {
                log::warn!("no template could be picked: {e}");
                None
            })?;
            if paths.is_empty() {
                return None;
            }
            let added = this.update(cx, |this, cx| {
                this.edit(cx, move |r| {
                    let files: io::Result<Vec<_>> =
                        paths.iter().map(|path| templates::read(path, r)).collect();
                    let files = match files {
                        Ok(files) => files,
                        Err(e) => {
                            log::warn!("a template was not imported: {e}");
                            return Ok((None, Vec::new()));
                        }
                    };
                    let root = r.ensure_templates_root(now_ms())?.id;
                    let mut taken: HashSet<String> = r
                        .nodes()
                        .into_iter()
                        .filter(|n| n.parent_id.as_ref() == Some(&root))
                        .map(|n| n.name.clone())
                        .collect();
                    let mut ids = vec![root.clone()];
                    for (name, doc) in files {
                        let name = free_name(&name, |n| taken.contains(n));
                        ids.push(r.create_document(&name, Some(&root), &doc, now_ms())?.id);
                        taken.insert(name);
                    }
                    Ok((Some(root), ids))
                })
            });
            let added = added.ok()?.await?;
            if added.is_none() {
                cx.update(|cx| ui::toast_error(ui::t!(cx, library.templates.importFailed), cx));
            }
            added
        })
    }

    pub fn set_tags(&mut self, id: &str, tags: Vec<String>, cx: &mut Context<Self>) {
        let id = id.to_owned();
        self.edit(cx, move |r| {
            r.set_tags(&id, tags, now_ms())?;
            Ok(((), vec![id]))
        })
        .detach();
    }

    pub fn set_folder_color(&mut self, id: &str, color: Option<&str>, cx: &mut Context<Self>) {
        let (id, color) = (id.to_owned(), color.map(str::to_owned));
        self.edit(cx, move |r| {
            r.set_folder_color(&id, color.as_deref(), now_ms())?;
            Ok(((), vec![id]))
        })
        .detach();
    }

    pub fn add_registry_tags(&mut self, tags: Vec<String>, cx: &mut Context<Self>) {
        self.edit(cx, move |r| {
            r.add_registry_tags(&tags)?;
            Ok(((), Vec::new()))
        })
        .detach();
    }

    pub fn delete_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        let tag = tag.to_owned();
        self.edit(cx, move |r| {
            let changed = r.delete_tag(&tag, now_ms())?;
            Ok(((), changed))
        })
        .detach();
    }

    /// Resolves to the templates folder's id.
    pub fn ensure_templates_root(&mut self, cx: &mut Context<Self>) -> Task<Option<String>> {
        self.edit(cx, |r| {
            let node = r.ensure_templates_root(now_ms())?;
            Ok((node.id.clone(), vec![node.id]))
        })
    }

    /// Hides `ids` at once and deletes them when the undo window closes.
    pub fn delete(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let (Some(repository), Some(library)) = (self.repository.clone(), &mut self.library)
        else {
            return Self::not_ready(cx);
        };
        if ids.is_empty() {
            return;
        }
        library.hide(&ids);
        let token = self.next_token;
        self.next_token += 1;
        let this = cx.weak_entity();
        let toast = ui::toast_action(
            ui::t!(cx, library.deleted, count = ids.len()),
            ui::icons::TRASH,
            ui::t!(cx, library.undo),
            move |_, cx| {
                this.update(cx, |this, cx| this.undo(token, cx)).ok();
            },
            cx,
        );
        self.deletes.push(PendingDelete {
            token,
            repository,
            ids,
            toast,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_WINDOW).await;
            this.update(cx, |this, cx| this.commit_delete(token, cx))
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn take_delete(&mut self, token: u64, cx: &mut Context<Self>) -> Option<PendingDelete> {
        let at = self.deletes.iter().position(|d| d.token == token)?;
        let delete = self.deletes.remove(at);
        ui::dismiss_toast(delete.toast, cx);
        Some(delete)
    }

    fn undo(&mut self, token: u64, cx: &mut Context<Self>) {
        if let Some(delete) = self.take_delete(token, cx) {
            self.unhide(&delete, cx);
        }
    }

    fn unhide(&mut self, delete: &PendingDelete, cx: &mut Context<Self>) {
        let (Some(repository), Some(library)) = (&self.repository, &mut self.library) else {
            return;
        };
        if !Arc::ptr_eq(repository, &delete.repository) {
            return;
        }
        library.unhide(&delete.ids);
        // Another pending delete may name the same nodes.
        for other in &self.deletes {
            if Arc::ptr_eq(&other.repository, repository) {
                library.hide(&other.ids);
            }
        }
        cx.notify();
    }

    fn commit_delete(&mut self, token: u64, cx: &mut Context<Self>) {
        let Some(delete) = self.take_delete(token, cx) else {
            return;
        };
        let ids = delete.ids.clone();
        // Removed in the write itself, which quitting waits for and a repository switch still reports nothing of.
        let files = self.thumbnails.read(cx).files().cloned();
        let done = self
            .sync
            .read(cx)
            .write(cx, delete.repository.clone(), move |r| {
                let removed = r.delete_many(&ids)?;
                if let Some(files) = files {
                    files.remove(&removed);
                }
                Ok(((), Touched::from(removed)))
            });
        cx.spawn(async move |this, cx| {
            let Ok(Err(e)) = done.await else { return };
            this.update(cx, |this, cx| {
                this.unhide(&delete, cx);
                ui::toast_error(ui::t!(cx, library.editFailed, reason = e), cx);
            })
            .ok();
        })
        .detach();
    }

    /// Ends every undo window now.
    pub fn commit_deletes(&mut self, cx: &mut Context<Self>) {
        while let Some(token) = self.deletes.first().map(|d| d.token) {
            self.commit_delete(token, cx);
        }
    }
}

/// Writes what `read` gives to a file the user picks, and nothing if they cancel.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn save_file(
    stem: String,
    read: impl FnOnce() -> io::Result<Vec<u8>> + Send + 'static,
    cx: &App,
) -> Task<Result<(), String>> {
    let home = std::env::home_dir().unwrap_or_default();
    let name = format!("{stem}{}", templates::EXTENSION);
    let picked = cx.prompt_for_new_path(&home, Some(&name));
    cx.background_spawn(async move {
        let picked = picked.await.map_err(|e| e.to_string())?;
        let Some(path) = picked.map_err(|e| e.to_string())? else {
            return Ok(());
        };
        let bytes = read().map_err(|e| e.to_string())?;
        std::fs::write(path, bytes).map_err(|e| e.to_string())
    })
}

/// Phones and tablets have no save dialog here, so the user picks the folder and the name stays free.
#[cfg(any(target_os = "ios", target_os = "android"))]
fn save_file(
    stem: String,
    read: impl FnOnce() -> io::Result<Vec<u8>> + Send + 'static,
    cx: &App,
) -> Task<Result<(), String>> {
    use platform_adapter::folders;
    cx.spawn(async move |cx| {
        let picked = folders::pick_folder().await.map_err(|e| e.to_string())?;
        let Some(folder) = picked else { return Ok(()) };
        let bytes = cx.background_spawn(async move { read() });
        let bytes = bytes.await.map_err(|e| e.to_string())?;
        let (mut name, mut n) = (format!("{stem}{}", templates::EXTENSION), 0);
        while folders::exists(&folder.id, &name)
            .await
            .map_err(|e| e.to_string())?
        {
            n += 1;
            name = format!("{stem} {n}{}", templates::EXTENSION);
        }
        let written = folders::write_file(&folder.id, &name, &bytes, false).await;
        written.map_err(|e| e.to_string())
    })
}
