//! User-picked folders outside the app sandbox: SAF tree URIs on Android, security-scoped
//! bookmarks on iOS. Port of the parts of `tauri-plugin-scoped-storage` myelin uses.
//!
//! `path` arguments are relative to the folder root, `/`-separated, `""` for the root itself.
//! File contents never cross the bridge: native opens the file and hands Rust an owned fd
//! (Android: `ParcelFileDescriptor.detachFd()`), which Rust reads or writes directly.

use std::{fs::File, io::Read, io::Write};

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
    let fd = crate::bridge::call("folders.openRead", json!({ "id": folder, "path": path })).await?;
    let mut contents = Vec::new();
    take_fd(fd)?.read_to_end(&mut contents)?;
    Ok(contents)
}

/// Creates or truncates the file. `recursive` creates missing parent directories.
pub async fn write_file(folder: &str, path: &str, contents: &[u8], recursive: bool) -> Result<()> {
    let fd = crate::bridge::call(
        "folders.openWrite",
        json!({ "id": folder, "path": path, "recursive": recursive }),
    )
    .await?;
    take_fd(fd)?.write_all(contents)?;
    Ok(())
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

/// Takes ownership of an fd the native side opened and detached for us.
fn take_fd(fd: i32) -> Result<File> {
    #[cfg(unix)]
    // SAFETY: the bridge contract transfers ownership of a valid, open fd to Rust.
    return Ok(unsafe { std::os::fd::FromRawFd::from_raw_fd(fd) });
    #[cfg(not(unix))]
    anyhow::bail!("fd {fd}: folders are mobile-only")
}
