use gpui::{App, Entity};

use crate::sync::RepositorySync;

/// Hands the repository's flag types to the editor whenever the repository opens, syncs or is edited.
pub fn follow(sync: &Entity<RepositorySync>, cx: &mut App) {
    cx.observe(sync, |sync, cx| {
        let Some(repo) = sync.read(cx).repository().cloned() else {
            return;
        };
        let types = repo.lock().unwrap().settings().flag_types.clone();
        editor::set_flag_types(types, cx);
    })
    .detach();
}
