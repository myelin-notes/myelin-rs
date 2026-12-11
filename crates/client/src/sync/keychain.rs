use futures::executor::block_on;
use myelin_core::repository::remote::{
    oauth::{CredentialStore, GitHubCredentials},
    Error, Result,
};

use super::Main;

const ACCOUNT: &str = "github";

/// One sign-in per credential id, in the OS credential store through gpui.
// ponytail: the legacy app kept an encrypted Stronghold file; those tokens can't be read here, so users sign in again once.
pub struct Keychain {
    pub main: Main,
    pub credential_id: String,
}

impl Keychain {
    fn url(&self) -> String {
        format!("myelin-github:token:{}", self.credential_id)
    }
}

fn failed(e: impl ToString) -> Error {
    Error::Network(format!("Credential storage is unavailable: {}", e.to_string()))
}

// These block the calling thread on the main thread's reply, so they only run on background tasks.
impl CredentialStore for Keychain {
    fn save(&self, credentials: &GitHubCredentials) -> Result<()> {
        let (url, bytes) = (self.url(), serde_json::to_vec(credentials)?);
        let task = block_on(self.main.run(move |cx| cx.write_credentials(&url, ACCOUNT, &bytes)))?;
        block_on(task).map_err(failed)
    }

    fn load(&self) -> Result<Option<GitHubCredentials>> {
        let url = self.url();
        let task = block_on(self.main.run(move |cx| cx.read_credentials(&url)))?;
        let Some((_, bytes)) = block_on(task).map_err(failed)? else { return Ok(None) };
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim();
        // Older vaults stored only the access token.
        let credentials = if text.starts_with('{') {
            serde_json::from_str(text)?
        } else {
            GitHubCredentials { access_token: text.to_owned(), refresh_token: None, expires_at: None, refresh_expires_at: None }
        };
        Ok(Some(credentials).filter(|c| !c.access_token.is_empty()))
    }

    fn clear(&self) -> Result<()> {
        let url = self.url();
        let task = block_on(self.main.run(move |cx| cx.delete_credentials(&url)))?;
        block_on(task).map_err(failed)
    }
}
