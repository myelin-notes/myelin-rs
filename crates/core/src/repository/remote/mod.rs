mod api;
mod encode;
mod github;
pub mod oauth;

use std::{
    collections::{HashMap, HashSet},
    fmt, io,
};

pub use api::{Account, Branch, Repo, branches, org_repos, orgs, user, user_repos};
pub use encode::blob_sha;
pub use github::GitHub;

use super::{
    Captured, Repository, Storage, SyncState,
    outbox::OpKind,
    sync::{Changes, Plan, Snapshot, plan},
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
    Http {
        status: u16,
        message: String,
    },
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
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Implemented by `client` over a real TLS stack; a transport failure is `Error::Network`.
#[allow(async_fn_in_trait)]
pub trait HttpClient {
    async fn send(&self, request: Request) -> Result<Response>;
    /// Implemented by `client` with its runtime's timer, since core has none.
    async fn sleep(&self, d: std::time::Duration);
}

#[allow(async_fn_in_trait)]
pub trait TokenProvider {
    async fn token(&self) -> Result<String>;
    /// Called after a 401 for `rejected`; returns a different token if another caller already refreshed.
    async fn refresh(&self, rejected: &str) -> Result<String>;
    /// The credentials are dead (401 after a refresh, or refresh refused); forget them.
    fn revoked(&self);
}

#[allow(async_fn_in_trait)]
pub trait Remote {
    async fn head(&self) -> Result<String>;

    /// `known` revisions are not fetched again unless the id is in `pending`; `held` maps blob revisions to bytes already local.
    async fn download_snapshot(
        &self,
        known: &SyncState,
        pending: &HashSet<String>,
        held: &HashMap<String, Vec<u8>>,
    ) -> Result<Snapshot>;

    /// `expected_head` is the revision the plan was built on; `HeadMoved` if the remote has since changed.
    async fn upload(&self, plan: &Plan, expected_head: &str) -> Result<SyncState>;
}

#[derive(Debug, Default)]
pub struct SyncOutcome {
    pub changes: Changes,
    pub uploaded: bool,
}

pub struct Begun {
    captured: Captured,
    known: SyncState,
    generation: String,
}

/// Network results ready for `finish`; holds no repository.
pub struct Exchange {
    begun: Begun,
    plan: Option<Plan>,
    sync: SyncState,
}

pub fn begin<S: Storage>(repo: &mut Repository<S>) -> Result<Begun> {
    Ok(Begun {
        captured: repo.capture()?,
        known: repo.sync.clone(),
        generation: (repo.ids)(),
    })
}

pub async fn exchange(remote: &impl Remote, begun: Begun) -> Result<Exchange> {
    let head = remote.head().await?;
    if begun.captured.outbox.is_empty() && begun.known.head_revision.as_deref() == Some(&head) {
        return Ok(Exchange {
            begun,
            plan: None,
            sync: SyncState::default(),
        });
    }
    let pending: HashSet<String> = begun
        .captured
        .outbox
        .iter()
        .filter(|o| matches!(o.kind, OpKind::PushNote { .. }))
        .filter_map(|o| o.node_id.clone())
        .collect();
    let manifest = &begun.captured.manifest;
    let mut held = HashMap::new();
    for e in manifest.entries.values() {
        let bytes = serde_json::to_vec(e)?;
        held.insert(blob_sha(&bytes), bytes);
    }
    let bytes = serde_json::to_vec(&manifest.settings)?;
    held.insert(blob_sha(&bytes), bytes);
    let snapshot = remote
        .download_snapshot(&begun.known, &pending, &held)
        .await?;
    let base = snapshot
        .sync
        .head_revision
        .clone()
        .ok_or_else(|| Error::Invalid("Remote snapshot has no revision".into()))?;
    let plan = plan(&begun.captured, snapshot, || begun.generation.clone())?;
    let sync = if plan.additions.is_empty() && plan.deletions.is_empty() {
        plan.snapshot.sync.clone()
    } else {
        remote.upload(&plan, &base).await?
    };
    Ok(Exchange {
        begun,
        plan: Some(plan),
        sync,
    })
}

/// Edits made since `begin` stay queued for the next sync.
pub fn finish<S: Storage>(repo: &mut Repository<S>, x: Exchange) -> Result<SyncOutcome> {
    let Some(plan) = x.plan else {
        return Ok(SyncOutcome::default());
    };
    let uploaded = !plan.additions.is_empty() || !plan.deletions.is_empty();
    let changes = repo.apply_plan(&x.begun.captured, plan, x.sync)?;
    Ok(SyncOutcome { changes, uploaded })
}

/// Holds `&mut repo` across the network; callers that must not block edits drive `begin`/`exchange`/`finish` themselves.
pub async fn sync<S: Storage>(
    repo: &mut Repository<S>,
    remote: &impl Remote,
) -> Result<SyncOutcome> {
    for _ in 0..ATTEMPTS {
        match exchange(remote, begin(repo)?).await {
            Err(Error::HeadMoved) => continue,
            x => return finish(repo, x?),
        }
    }
    Err(Error::HeadMoved)
}
