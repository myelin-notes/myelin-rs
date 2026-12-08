mod encode;
mod github;

use std::{collections::HashSet, fmt, io};

pub use encode::blob_sha;
pub use github::GitHub;

use super::{
    sync::{plan, Changes, Plan, Snapshot},
    outbox::OpKind,
    Repository, Storage, SyncState,
};

const ATTEMPTS: usize = 3;

#[derive(Debug)]
pub enum Error {
    /// The token was rejected even after a refresh.
    Auth,
    /// The remote moved between download and upload; the cycle starts over.
    HeadMoved,
    /// Seconds until the limit resets, when the server said.
    RateLimited(Option<u64>),
    Http { status: u16, message: String },
    Network(String),
    Invalid(String),
    Io(io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Auth => f.write_str("Authentication failed"),
            Self::HeadMoved => f.write_str("Repository changed during sync"),
            Self::RateLimited(_) => f.write_str("Rate limited"),
            Self::Http { status, message } => write!(f, "{message} ({status})"),
            Self::Network(m) | Self::Invalid(m) => f.write_str(m),
            Self::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Invalid(e.to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
}

pub struct Request {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Implemented by `client` over a real TLS stack; a transport failure is `Error::Network`.
#[allow(async_fn_in_trait)]
pub trait HttpClient {
    async fn send(&self, request: Request) -> Result<Response>;
}

#[allow(async_fn_in_trait)]
pub trait TokenProvider {
    fn token(&self) -> String;
    /// Called once after a 401; the returned token replaces the current one.
    async fn refresh(&self) -> Result<String>;
}

#[allow(async_fn_in_trait)]
pub trait Remote {
    async fn head(&self) -> Result<String>;

    /// `known` revisions are not fetched again unless the id is in `pending`.
    async fn download_snapshot(&self, known: &SyncState, pending: &HashSet<String>) -> Result<Snapshot>;

    /// `expected_head` is the revision the plan was built on; `HeadMoved` if the remote has since changed.
    async fn upload(&self, plan: &Plan, expected_head: &str) -> Result<SyncState>;
}

#[derive(Debug, Default)]
pub struct SyncOutcome {
    pub changes: Changes,
    pub uploaded: bool,
}

// ponytail: `&mut repo` is held across the remote awaits, so local edits wait out the network; split capture and apply_plan if that shows.
pub async fn sync<S: Storage>(repo: &mut Repository<S>, remote: &impl Remote) -> Result<SyncOutcome> {
    for _ in 0..ATTEMPTS {
        let captured = repo.capture()?;
        let head = remote.head().await?;
        if captured.outbox.is_empty() && repo.sync.head_revision.as_deref() == Some(&head) {
            return Ok(SyncOutcome::default());
        }
        let pending: HashSet<String> = captured
            .outbox
            .iter()
            .filter(|o| matches!(o.kind, OpKind::PushNote { .. }))
            .filter_map(|o| o.node_id.clone())
            .collect();
        let snapshot = remote.download_snapshot(&repo.sync, &pending).await?;
        let base = snapshot.sync.head_revision.clone().ok_or_else(|| Error::Invalid("Remote snapshot has no revision".into()))?;
        let plan = plan(&captured, snapshot, || (repo.ids)())?;
        let uploaded = !plan.additions.is_empty() || !plan.deletions.is_empty();
        let sync = if uploaded {
            match remote.upload(&plan, &base).await {
                Err(Error::HeadMoved) => continue,
                r => r?,
            }
        } else {
            plan.snapshot.sync.clone()
        };
        let changes = repo.apply_plan(&captured, plan, sync)?;
        return Ok(SyncOutcome { changes, uploaded });
    }
    Err(Error::HeadMoved)
}
