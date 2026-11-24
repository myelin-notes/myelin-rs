//! User-picked folders outside the app sandbox: SAF tree URIs on Android, security-scoped
//! bookmarks on iOS. Port of the parts of `tauri-plugin-scoped-storage` myelin uses.
//!
//! `path` arguments are relative to the folder root, `/`-separated, `""` for the root itself.
//! File contents cross the bridge as temp files (in `std::env::temp_dir()`), not JSON.

use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::Result;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Folder {
    /// Opaque, stable across launches while the permission is held.
    pub id: String,
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
}

/// `None` when the user cancels.
pub async fn pick_folder() -> Result<Option<Folder>> {
    crate::bridge::call("folders.pick", ()).await
}

pub async fn read_dir(folder: &str, path: &str) -> Result<Vec<DirEntry>> {
    crate::bridge::call("folders.readDir", json!({ "id": folder, "path": path })).await
}

pub async fn exists(folder: &str, path: &str) -> Result<bool> {
    crate::bridge::call("folders.exists", json!({ "id": folder, "path": path })).await
}

pub async fn read_file(folder: &str, path: &str) -> Result<Vec<u8>> {
    let temp = temp_path();
    crate::bridge::call::<()>(
        "folders.readFile",
        json!({ "id": folder, "path": path, "destination": temp }),
    )
    .await?;
    let contents = std::fs::read(&temp);
    std::fs::remove_file(&temp).ok();
    Ok(contents?)
}

/// `recursive` creates missing parent directories.
pub async fn write_file(folder: &str, path: &str, contents: &[u8], recursive: bool) -> Result<()> {
    let temp = temp_path();
    std::fs::write(&temp, contents)?;
    let result = crate::bridge::call(
        "folders.writeFile",
        json!({ "id": folder, "path": path, "source": temp, "recursive": recursive }),
    )
    .await;
    std::fs::remove_file(&temp).ok();
    result
}

pub async fn create_dir(folder: &str, path: &str, recursive: bool) -> Result<()> {
    crate::bridge::call(
        "folders.createDir",
        json!({ "id": folder, "path": path, "recursive": recursive }),
    )
    .await
}

pub async fn remove_dir(folder: &str, path: &str, recursive: bool) -> Result<()> {
    crate::bridge::call(
        "folders.removeDir",
        json!({ "id": folder, "path": path, "recursive": recursive }),
    )
    .await
}

fn temp_path() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("mobl-folders-{}-{n}", std::process::id()))
}
