use serde::{Deserialize, Serialize};

const DEFAULT_BRANCH: &str = "main";
const DEFAULT_CREDENTIAL: &str = "default";

/// Serializes like the legacy app's `repositoryConfig` pref, so a stored value loads unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum RepositoryConfig {
    #[default]
    Local,
    #[serde(rename = "github")]
    GitHub {
        owner: String,
        repo: String,
        #[serde(default)]
        branch: String,
        #[serde(default)]
        credential_id: String,
    },
    /// A provider this app has no client for, such as Google Drive. Never opened as another kind.
    #[serde(other)]
    Unsupported,
}

fn or(value: &str, default: &str) -> String {
    Some(value.trim())
        .filter(|v| !v.is_empty())
        .unwrap_or(default)
        .to_owned()
}

fn key_part(value: &str) -> String {
    let mut out = String::new();
    let mut replaced = false;
    for c in value.trim().chars() {
        let ok = c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
        if ok || !replaced {
            out.push(if ok { c } else { '_' });
        }
        replaced = !ok;
    }
    if out.is_empty() {
        "default".into()
    } else {
        out
    }
}

impl RepositoryConfig {
    /// Trims fields and fills the defaults, so equal configs compare equal.
    pub fn normalized(&self) -> Self {
        match self {
            Self::Local => Self::Local,
            Self::Unsupported => Self::Unsupported,
            Self::GitHub {
                owner,
                repo,
                branch,
                credential_id,
            } => Self::GitHub {
                owner: owner.trim().into(),
                repo: repo.trim().into(),
                branch: or(branch, DEFAULT_BRANCH),
                credential_id: or(credential_id, DEFAULT_CREDENTIAL),
            },
        }
    }

    /// Whether owner and repo are filled in; sync also needs a sign-in.
    pub fn is_complete(&self) -> bool {
        match self.normalized() {
            Self::Local | Self::Unsupported => true,
            Self::GitHub { owner, repo, .. } => !owner.is_empty() && !repo.is_empty(),
        }
    }

    pub fn credential_id(&self) -> Option<String> {
        match self.normalized() {
            Self::Local | Self::Unsupported => None,
            Self::GitHub { credential_id, .. } => Some(credential_id),
        }
    }

    /// The repository's folder under the app data directory; one per owner, repo and branch.
    pub fn storage_dir(&self) -> String {
        match self.normalized() {
            Self::Local => "repositories/local".into(),
            // `handoff::adopt` refuses it, so nothing creates this.
            Self::Unsupported => "repositories/unsupported".into(),
            Self::GitHub {
                owner,
                repo,
                branch,
                ..
            } => {
                format!(
                    "repositories/github/{}__{}__{}",
                    key_part(&owner),
                    key_part(&repo),
                    key_part(&branch)
                )
            }
        }
    }
}
