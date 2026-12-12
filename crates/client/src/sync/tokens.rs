use myelin_core::repository::remote::{
    oauth::{CredentialStore, GitHubCredentials},
    Error, Result,
};

use super::Main;

/// One sign-in per credential id.
// ponytail: the legacy app kept an encrypted Stronghold file; those tokens can't be read here, so users sign in again once.
pub struct TokenStore {
    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    pub main: Main,
    pub credential_id: String,
}

fn failed(e: impl ToString) -> Error {
    Error::Network(format!("Credential storage is unavailable: {}", e.to_string()))
}

fn parse(bytes: &[u8]) -> Result<Option<GitHubCredentials>> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim();
    // Older vaults stored only the access token.
    let credentials = if text.starts_with('{') {
        serde_json::from_str(text)?
    } else {
        GitHubCredentials { access_token: text.to_owned(), refresh_token: None, expires_at: None, refresh_expires_at: None }
    };
    Ok(Some(credentials).filter(|c| !c.access_token.is_empty()))
}

// The macOS Keychain re-prompts whenever the binary's code signature changes, so desktop keeps tokens in a user-only file like gh and git-credential-store.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
impl TokenStore {
    fn path(&self) -> Result<std::path::PathBuf> {
        let dir = platform_adapter::app_data_dir().ok_or_else(|| failed("no app data directory"))?;
        let id: String = self.credential_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        Ok(dir.join("credentials").join(format!("github-{id}.json")))
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
impl CredentialStore for TokenStore {
    fn save(&self, credentials: &GitHubCredentials) -> Result<()> {
        use std::io::Write;
        let path = self.path()?;
        let tmp = path.with_extension("json.tmp");
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(path.parent().expect("credential path has a parent"))?;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            options.open(&tmp)?.write_all(&serde_json::to_vec(credentials)?)?;
            // Rename keeps a concurrent refresh from reading a half-written file.
            std::fs::rename(&tmp, &path)
        };
        write().map_err(failed)
    }

    fn load(&self) -> Result<Option<GitHubCredentials>> {
        match std::fs::read(self.path()?) {
            Ok(bytes) => parse(&bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(failed(e)),
        }
    }

    fn clear(&self) -> Result<()> {
        match std::fs::remove_file(self.path()?) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed(e)),
            _ => Ok(()),
        }
    }
}

// The mobile platform stores are encrypted and never prompt.
// These block the calling thread on the main thread's reply, so they only run on background tasks.
#[cfg(any(target_os = "ios", target_os = "android"))]
impl CredentialStore for TokenStore {
    fn save(&self, credentials: &GitHubCredentials) -> Result<()> {
        use futures::executor::block_on;
        let (url, bytes) = (self.url(), serde_json::to_vec(credentials)?);
        let task = block_on(self.main.run(move |cx| cx.write_credentials(&url, "github", &bytes)))?;
        block_on(task).map_err(failed)
    }

    fn load(&self) -> Result<Option<GitHubCredentials>> {
        use futures::executor::block_on;
        let url = self.url();
        let task = block_on(self.main.run(move |cx| cx.read_credentials(&url)))?;
        let Some((_, bytes)) = block_on(task).map_err(failed)? else { return Ok(None) };
        parse(&bytes)
    }

    fn clear(&self) -> Result<()> {
        use futures::executor::block_on;
        let url = self.url();
        let task = block_on(self.main.run(move |cx| cx.delete_credentials(&url)))?;
        block_on(task).map_err(failed)
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
impl TokenStore {
    fn url(&self) -> String {
        format!("myelin-github:token:{}", self.credential_id)
    }
}
