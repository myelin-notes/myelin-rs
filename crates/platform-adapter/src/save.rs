use std::io;

use anyhow::Result;
use gpui::{App, Task};

/// Writes `contents`, which run only once a place is picked, to a file the user names. `false` if they cancel.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn save_file(
    stem: &str,
    extension: &str,
    contents: impl Future<Output = io::Result<Vec<u8>>> + 'static,
    cx: &App,
) -> Task<Result<bool>> {
    use gpui::AppContext as _;
    // ponytail: the dialog opens in the home folder; remember the last one with the app's preferences.
    let home = std::env::home_dir().unwrap_or_default();
    let picked = cx.prompt_for_new_path(&home, Some(&format!("{stem}.{extension}")));
    cx.spawn(async move |cx| {
        let Some(path) = picked.await?? else {
            return Ok(false);
        };
        let bytes = contents.await?;
        cx.background_spawn(async move { std::fs::write(path, bytes) })
            .await?;
        Ok(true)
    })
}

/// Phones and tablets have no save dialog here, so the user picks the folder and the name stays free.
#[cfg(any(target_os = "ios", target_os = "android"))]
pub fn save_file(
    stem: &str,
    extension: &str,
    contents: impl Future<Output = io::Result<Vec<u8>>> + 'static,
    cx: &App,
) -> Task<Result<bool>> {
    use crate::folders;
    let (stem, extension) = (stem.to_owned(), extension.to_owned());
    cx.spawn(async move |_| {
        let Some(folder) = folders::pick_folder().await? else {
            return Ok(false);
        };
        let bytes = contents.await?;
        let (mut name, mut n) = (format!("{stem}.{extension}"), 0);
        while folders::exists(&folder.id, &name).await? {
            n += 1;
            name = format!("{stem} {n}.{extension}");
        }
        folders::write_file(&folder.id, &name, &bytes, false).await?;
        Ok(true)
    })
}
