use std::{
    collections::{HashMap, HashSet},
    time::{SystemTime, UNIX_EPOCH},
};

use editor::{FlagHost, TypeTest};
use gpui::{App, Entity, Task};
use myelin_core::{block::BlockId, doc::FlagEdit, repository::SettingKind};
use serde_json::Value;

use crate::sync::{self, RepositorySync};

/// Hands the repository's flag types to the editor whenever the repository opens, syncs or is edited, and takes its edits back.
pub fn follow(sync: &Entity<RepositorySync>, cx: &mut App) {
    cx.set_global(FlagHost {
        save_types,
        used,
        remove,
    });
    cx.observe(sync, |sync, cx| {
        let Some(repo) = sync.read(cx).repository().cloned() else {
            return;
        };
        let types = repo.lock().unwrap().settings().flag_types.clone();
        editor::set_flag_types(types, cx);
    })
    .detach();
}

fn save_types(types: Value, cx: &mut App) {
    let sync = sync::global(cx);
    let Some(repo) = sync.read(cx).repository().cloned() else {
        return;
    };
    let saved = repo
        .lock()
        .unwrap()
        .set_setting(SettingKind::FlagTypes, types);
    match saved {
        Ok(()) => sync.update(cx, |s, cx| s.local_changed(cx)),
        Err(e) => eprintln!("flag types were not saved: {e}"),
    }
}

fn used(test: TypeTest, cx: &mut App) -> Task<Result<Vec<(String, BlockId)>, String>> {
    let Some(repo) = sync::global(cx).read(cx).repository().cloned() else {
        return Task::ready(Err("the repository is not open".into()));
    };
    cx.background_executor().spawn(async move {
        let flags = repo.lock().unwrap().list_flags();
        Ok(flags
            .into_iter()
            .filter(|f| test(&f.type_id))
            .map(|f| (f.canvas, f.id))
            .collect())
    })
}

fn remove(flags: Vec<(String, BlockId)>, cx: &mut App) -> Task<Result<(), String>> {
    let sync = sync::global(cx);
    let Some(repo) = sync.read(cx).repository().cloned() else {
        return Task::ready(Err("the repository is not open".into()));
    };
    let work = cx.background_executor().spawn(async move {
        let mut targets: HashMap<String, HashSet<BlockId>> = HashMap::new();
        for (canvas, id) in flags {
            targets.entry(canvas).or_default().insert(id);
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        // shortcut: the returned updates are dropped as no open canvas is loaded from the repository yet; apply them by id when one is.
        repo.lock()
            .unwrap()
            .edit_flags(&targets, &FlagEdit::Remove, now)
            .map(drop)
            .map_err(|e| e.to_string())
    });
    cx.spawn(async move |cx| {
        let done = work.await;
        sync.update(cx, |s, cx| s.local_changed(cx));
        done
    })
}
