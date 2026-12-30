//! Templates as `.myelin-template` files.

use std::{io, path::Path};

use gpui::{App, AppContext as _, Entity, PathPromptOptions, Task};
use myelin_core::{doc::Document, repository::note_json};

use crate::{store::LibraryStore, sync::SharedRepository};

const EXTENSION: &str = "myelin-template";

struct Media<'a>(&'a SharedRepository);

impl migrate::Media for Media<'_> {
    fn read(&self, digest: &str) -> io::Result<Option<Vec<u8>>> {
        let found = self.0.lock().unwrap().read_media(digest)?;
        Ok(found.map(|b| b.to_vec()))
    }
}

/// The name and canvas in a template file, which an older app may have written.
fn read(path: &Path, repository: &SharedRepository) -> io::Result<(String, Document)> {
    let note: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
    let doc = match note["version"].as_u64() {
        Some(1) => migrate::from_json(&note, &Media(repository)).map_err(io::Error::other)?,
        _ => note_json::read(&note)?,
    };
    let name = note["name"].as_str().map(str::trim);
    let name = name.filter(|n| !n.is_empty()).map(str::to_owned);
    let file = || {
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let named = file
            .strip_suffix(EXTENSION)
            .and_then(|f| f.strip_suffix('.'));
        let mut stem = named.unwrap_or(&file);
        // Android's picker copies files as `0-Name`, `1-Name`, ...
        if cfg!(target_os = "android") {
            stem = stem.split_once('-').map_or(stem, |(_, name)| name);
        }
        stem.to_owned()
    };
    Ok((name.unwrap_or_else(file), doc))
}

/// Asks for template files and adds them all, or none if one can't be read. Resolves to the
/// templates folder's id once they are in it.
pub(crate) fn import(store: &Entity<LibraryStore>, cx: &mut App) -> Task<Option<String>> {
    let Some(repository) = store.read(cx).repository().cloned() else {
        LibraryStore::not_ready(cx);
        return Task::ready(None);
    };
    let store = store.clone();
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: None,
    });
    cx.spawn(async move |cx| {
        let paths = picked.await.ok()?.unwrap_or_else(|e| {
            log::warn!("no template could be picked: {e}");
            None
        });
        let paths = paths.filter(|p| !p.is_empty())?;
        let read = cx.background_spawn(async move {
            let files = paths.iter().map(|path| read(path, &repository));
            files.collect::<io::Result<Vec<_>>>()
        });
        match read.await {
            Ok(files) => store.update(cx, |s, cx| s.add_templates(files, cx)).await,
            Err(e) => {
                log::warn!("a template was not imported: {e}");
                cx.update(|cx| ui::toast_error(ui::t!(cx, library.templates.importFailed), cx));
                None
            }
        }
    })
}

/// Asks where to put a template's file.
pub(crate) fn export(store: &Entity<LibraryStore>, id: &str, cx: &mut App) {
    let from = store.read(cx);
    let name = from
        .library()
        .and_then(|l| Some(l.get(l.slot(id)?)?.name.to_owned()));
    let (Some(repository), Some(name)) = (from.repository().cloned(), name) else {
        return LibraryStore::not_ready(cx);
    };
    let stem = editor::blocks::page::export::file_stem(&name);
    let id = id.to_owned();
    let executor = cx.background_executor().clone();
    let contents = async move {
        let write = move || {
            let repository = repository.lock().unwrap();
            let node = repository.get(&id).ok_or(io::ErrorKind::NotFound)?;
            note_json::write(node, &repository.load_document(&id)?)
        };
        executor.spawn(async move { write() }).await
    };
    let saved = platform_adapter::save_file(&stem, EXTENSION, contents, cx);
    cx.spawn(async move |cx| {
        if let Err(e) = saved.await {
            log::warn!("a template was not exported: {e}");
            cx.update(|cx| ui::toast_error(ui::t!(cx, library.templates.exportFailed), cx));
        }
    })
    .detach();
}
