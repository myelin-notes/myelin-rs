//! OAuth via ASWebAuthenticationSession (iOS only). Port of myelin's `tauri-plugin-apple-compliance` (auth half).

use anyhow::Result;
use serde::Deserialize;
use serde_json::json;

/// Opens `url` in a system auth session and returns the callback URL that matched `callback_scheme`.
pub async fn authenticate(url: &str, callback_scheme: &str) -> Result<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Callback {
        callback_url: String,
    }
    let callback: Callback = crate::bridge::call(
        "webAuth.authenticate",
        json!({ "url": url, "callbackScheme": callback_scheme }),
    )
    .await?;
    Ok(callback.callback_url)
}

/// Cancels the session in progress, if any; its `authenticate` call then fails.
pub async fn cancel() -> Result<()> {
    crate::bridge::call("webAuth.cancel", ()).await
}
