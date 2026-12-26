use std::collections::{HashMap, HashSet};

use editor::{FlagHost, TypeTest};
use gpui::{App, Entity, Task};
use myelin_core::{
    block::BlockId,
    doc::FlagEdit,
    repository::{SettingKind, remote::oauth::now_ms},
};
use serde_json::Value;

use crate::{
    sync::{self, RepositorySync},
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

const NOT_OPEN: &str = "the repository is not open";

fn used(test: TypeTest, cx: &mut App) -> Task<Result<Vec<(String, BlockId)>, String>> {
    let sync = sync::global(cx);
    let sync = sync.read(cx);
    let Some(repo) = sync.repository().cloned() else {
        return Task::ready(Err(NOT_OPEN.into()));
    };
    // Queued, so it sees the saves made before it.
    let listed = sync.write(cx, repo, |r| Ok((r.list_flags(), Touched::default())));
    cx.background_executor().spawn(async move {
        let flags = listed
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        Ok(flags
            .into_iter()
            .filter(|f| test(&f.type_id))
            .map(|f| (f.canvas, f.id))
            .collect())
    })
}

fn remove(flags: Vec<(String, BlockId)>, cx: &mut App) -> Task<Result<(), String>> {
    let sync = sync::global(cx);
    let sync = sync.read(cx);
    let Some(repo) = sync.repository().cloned() else {
        return Task::ready(Err(NOT_OPEN.into()));
    };
    let removed = sync.write(cx, repo, move |r| {
        let mut targets: HashMap<String, HashSet<BlockId>> = HashMap::new();
        for (canvas, id) in flags {
            targets.entry(canvas).or_default().insert(id);
        }
        let canvases: Vec<String> = r
            .edit_flags(&targets, &FlagEdit::Remove, now_ms())?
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
        removed
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
    })
}
