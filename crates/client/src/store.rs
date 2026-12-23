//! What the library UI draws from, kept current without it locking the repository, and every library edit.

use std::{collections::HashSet, io, sync::Arc, time::Duration};

use gpui::{App, Context, Entity, Task};
use myelin_core::{
    doc::Document,
    repository::{
        FsStorage, Node, Repository, RepositoryConfig, library::Library, remote::oauth::now_ms,
    },
};

use crate::{
    sync::{RepoEvent, RepositorySync, SharedRepository},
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
        let sync = self.sync.read(cx);
        let Some(repository) = sync.repository().cloned() else {
            Self::not_ready(cx);
            return Task::ready(None);
        };
        let done = sync.write(cx, repository, |r| {
            edit(r).map(|(value, ids)| (value, Touched::from(ids)))
        });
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

    /// Resolves to the new note's id.
    pub fn create_note(
        &mut self,
        name: &str,
        parent: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Task<Option<String>> {
        let (name, parent) = (name.to_owned(), parent.map(str::to_owned));
        self.edit(cx, move |r| {
            let node =
                r.create_document(&name, parent.as_deref(), &Document::new(), now_ms())?;
            Ok((node.id.clone(), vec![node.id]))
        })
    }

    pub fn move_nodes(
        &mut self,
        ids: Vec<String>,
        parent: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let parent = parent.map(str::to_owned);
        self.edit(cx, move |r| {
            let moved = r.move_many(&ids, parent.as_deref(), now_ms())?;
            Ok(((), moved))
        })
        .detach();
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
