//! Templates as `.myelin-template` files.

use std::{io, path::Path};

use gpui::{App, AppContext as _, Entity, PathPromptOptions, Task};
use myelin_core::{doc::Document, repository::note_json};

use crate::{store::LibraryStore, sync::SharedRepository};

const EXTENSION: &str = ".myelin-template";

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
        let mut stem = file.strip_suffix(EXTENSION).unwrap_or(&file);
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
    let read = move || {
        let repository = repository.lock().unwrap();
        let node = repository.get(&id).ok_or(io::ErrorKind::NotFound)?;
        note_json::write(node, &repository.load_document(&id)?)
    };
    let saved = save_file(stem, read, cx);
    cx.spawn(async move |cx| {
        if let Err(e) = saved.await {
            log::warn!("a template was not exported: {e}");
            cx.update(|cx| ui::toast_error(ui::t!(cx, library.templates.exportFailed), cx));
        }
    })
    .detach();
}

/// Writes what `read` gives to a file the user picks, and nothing if they cancel.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn save_file(
    stem: String,
    read: impl FnOnce() -> io::Result<Vec<u8>> + Send + 'static,
    cx: &App,
) -> Task<Result<(), String>> {
    let home = std::env::home_dir().unwrap_or_default();
    let name = format!("{stem}{}", EXTENSION);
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
        let (mut name, mut n) = (format!("{stem}{}", EXTENSION), 0);
        while folders::exists(&folder.id, &name)
            .await
            .map_err(|e| e.to_string())?
        {
            n += 1;
            name = format!("{stem} {n}{}", EXTENSION);
        }
        let written = folders::write_file(&folder.id, &name, &bytes, false).await;
        written.map_err(|e| e.to_string())
    })
}
