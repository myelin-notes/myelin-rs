mod page;
mod tree;

use std::{
    collections::{HashMap, HashSet},
    io,
};

use editor::{FlagError, FlagHost, TypeTest, Used};
use gpui::{App, Entity, Task};
use myelin_core::{
    block::BlockId,
    doc::FlagEdit,
    repository::{SettingKind, UnreadableNotes, remote::oauth::now_ms},
};
use serde_json::Value;

pub use page::FlagsPage;
pub use tree::{FlagTree, FlagsFilter, Row};

use crate::{
    sync::{self, RepositorySync},
    workspace,
    writer::Touched,
};

/// Hands the repository's flag types to the editor whenever the repository opens, syncs or is edited, and takes its edits back.
pub fn follow(sync: &Entity<RepositorySync>, cx: &mut App) {
    cx.set_global(FlagHost {
        save_types,
        used,
        remove,
    });
    cx.observe(sync, |sync, cx| {
        let Some(types) = sync.read(cx).settings().map(|s| s.flag_types.clone()) else {
            return;
        };
        editor::set_flag_types(types, cx);
    })
    .detach();
}

fn save_types(types: Value, cx: &mut App) {
    sync::global(cx).update(cx, |sync, cx| {
        sync.set_setting(SettingKind::FlagTypes, types, cx)
    });
}

fn error(e: io::Error) -> FlagError {
    match e.get_ref().and_then(|e| e.downcast_ref()) {
        Some(UnreadableNotes(names)) => FlagError::Unreadable(names.clone()),
        None => FlagError::Failed(e.to_string()),
    }
}

fn not_open() -> FlagError {
    FlagError::Failed("the repository is not open".into())
}

fn used(test: TypeTest, cx: &mut App) -> Task<Result<Used, FlagError>> {
    workspace::save_open_notes(cx);
    let sync = sync::global(cx);
    let sync = sync.read(cx);
    let Some(repo) = sync.repository().cloned() else {
        return Task::ready(Err(not_open()));
    };
    // Queued, so it sees the saves made before it.
    let listed = sync.run(cx, move || {
        let repo = repo.lock().unwrap();
        let listing = repo.list_flags();
        let name = |id: &String| repo.get(id).map(|n| n.name.clone());
        let unread: Vec<_> = listing.unread.iter().filter_map(name).collect();
        match unread.is_empty() {
            true => Ok(listing.flags),
            false => Err(FlagError::Unreadable(unread)),
        }
    });
    cx.background_executor().spawn(async move {
        let flags = listed
            .await
            .map_err(|e| FlagError::Failed(e.to_string()))??;
        Ok(flags
            .into_iter()
            .filter(|f| test(&f.type_id))
            .map(|f| (f.canvas, f.id))
            .collect())
    })
}

fn remove(flags: Used, cx: &mut App) -> Task<Result<(), FlagError>> {
    edit(flags, FlagEdit::Remove, cx)
}

/// Edits saved flags, in every note or, if one of them can't be read, in none.
pub fn edit(flags: Used, edit: FlagEdit, cx: &mut App) -> Task<Result<(), FlagError>> {
    let sync = sync::global(cx);
    let sync = sync.read(cx);
    let Some(repo) = sync.repository().cloned() else {
        return Task::ready(Err(not_open()));
    };
    let edited = sync.write(cx, repo, move |r| {
        let mut targets: HashMap<String, HashSet<BlockId>> = HashMap::new();
        for (canvas, id) in flags {
            targets.entry(canvas).or_default().insert(id);
        }
        let canvases: Vec<String> = r
            .edit_flags(&targets, &edit, now_ms())?
            .into_iter()
            .map(|(canvas, _)| canvas)
            .collect();
        // Naming them as changed content is what reaches the open copy.
        let touched = Touched {
            ids: canvases.clone(),
            content: canvases,
        };
        Ok(((), touched))
    });
    cx.background_executor().spawn(async move {
        edited
            .await
            .map_err(|e| FlagError::Failed(e.to_string()))?
            .map_err(error)
    })
}
