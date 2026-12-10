use std::collections::{HashMap, HashSet};

use base64::prelude::*;
use serde_json::{json, Value};
use web_time::{SystemTime, UNIX_EPOCH};

use super::{
    encode::blob_sha,
    Error, HttpClient, Method, Remote, Request, Response, Result, TokenProvider,
};
use crate::repository::{
    manifest::{is_record, Manifest, NodeKind},
    sync::{file_key, Plan, Snapshot},
    SyncState, MANIFEST, MARKER,
};

const API: &str = "https://api.github.com";
const MAX_FILE: usize = 100_000_000;
const COMMIT_MESSAGE: &str = "Sync notes";
const INIT_MESSAGE: &str = "Initialize repository";
const INIT_FILE: &str = "README.md";
const FILE_MODE: &str = "100644";
pub(super) const H_ACCEPT: &str = "Accept";
pub(super) const H_AUTH: &str = "Authorization";
pub(super) const H_AGENT: &str = "User-Agent";
pub(super) const H_VERSION: &str = "X-GitHub-Api-Version";
pub(super) const H_TYPE: &str = "Content-Type";
pub(super) const H_RETRY: &str = "retry-after";
pub(super) const H_REMAINING: &str = "x-ratelimit-remaining";
pub(super) const H_RESET: &str = "x-ratelimit-reset";
pub(super) const ACCEPT_JSON: &str = "application/vnd.github+json";
const ACCEPT_RAW: &str = "application/vnd.github.raw+json";
pub(super) const AGENT: &str = "myelin";
const VERSION: &str = "2022-11-28";
pub(super) const JSON: &str = "application/json";

pub struct GitHub<H, T> {
    http: H,
    tokens: T,
    owner: String,
    repo: String,
    branch: String,
}

fn valid(part: &str) -> bool {
    !part.is_empty() && part != "." && part != ".." && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn oid(v: &Value) -> Result<String> {
    v.as_str()
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_owned)
        .ok_or_else(|| Error::Invalid("Invalid GitHub revision".into()))
}

fn invalid(msg: &str) -> Error {
    Error::Invalid(msg.into())
}

impl<H: HttpClient, T: TokenProvider> GitHub<H, T> {
    // ponytail: branch segments share the owner charset so URLs need no percent-encoding; names outside it are refused.
    pub fn new(http: H, tokens: T, owner: &str, repo: &str, branch: &str) -> Result<Self> {
        if !valid(owner) || !valid(repo) || !branch.split('/').all(valid) {
            return Err(invalid("Invalid GitHub repository configuration"));
        }
        Ok(Self { http, tokens, owner: owner.into(), repo: repo.into(), branch: branch.into() })
    }

    fn url(&self, rest: &str) -> String {
        format!("{API}/repos/{}/{}/{rest}", self.owner, self.repo)
    }

    async fn send(&self, method: Method, rest: &str, body: Option<Value>, accept: &str) -> Result<Response> {
        let mut token = self.tokens.token().await?;
        let mut refreshed = false;
        loop {
            let mut headers: Vec<(String, String)> = [
                (H_ACCEPT, accept.to_owned()),
                (H_AUTH, format!("Bearer {token}")),
                (H_AGENT, AGENT.into()),
                (H_VERSION, VERSION.into()),
            ]
            .map(|(k, v)| (k.to_owned(), v))
            .into();
            if body.is_some() {
                headers.push((H_TYPE.into(), JSON.into()));
            }
            let body = body.as_ref().map(serde_json::to_vec).transpose()?.unwrap_or_default();
            let r = self.http.send(Request { method, url: self.url(rest), headers, body }).await?;
            if r.status == 401 && !refreshed {
                token = match self.tokens.refresh(&token).await {
                    Err(Error::Auth) => {
                        self.tokens.revoked();
                        return Err(Error::Auth);
                    }
                    t => t?,
                };
                refreshed = true;
                continue;
            }
            if r.status == 401 {
                self.tokens.revoked();
            }
            return check(r);
        }
    }

    async fn json(&self, method: Method, rest: &str, body: Option<Value>) -> Result<Value> {
        Ok(serde_json::from_slice(&self.send(method, rest, body, ACCEPT_JSON).await?.body)?)
    }

    async fn blob(&self, sha: &str) -> Result<Vec<u8>> {
        let bytes = self.send(Method::Get, &format!("git/blobs/{sha}"), None, ACCEPT_RAW).await?.body;
        if blob_sha(&bytes) != sha {
            return Err(invalid("GitHub blob does not match its pinned revision"));
        }
        Ok(bytes)
    }

    fn branch_path(&self) -> String {
        format!("branches/{}", self.branch)
    }

    /// Whether `commit` is the head or already under it, so a failed ref update that landed counts as done.
    async fn observed(&self, commit: &str) -> Result<bool> {
        let head = self.head().await?;
        if head == commit {
            return Ok(true);
        }
        match self.json(Method::Get, &format!("compare/{commit}...{head}"), None).await {
            Ok(c) => Ok(c["status"] == "ahead" || c["status"] == "identical"),
            // GitHub 404s a commit it never received.
            Err(Error::Http { status: 404, .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

fn check(r: Response) -> Result<Response> {
    if (200..300).contains(&r.status) {
        return Ok(r);
    }
    let limited = r.status == 429 || (r.status == 403 && (r.header(H_RETRY).is_some() || r.header(H_REMAINING) == Some("0")));
    let num = |h| r.header(h).and_then(|v| v.parse::<u64>().ok());
    if limited {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        return Err(Error::RateLimited(num(H_RETRY).or(num(H_RESET).map(|t| t.saturating_sub(now)))));
    }
    if r.status == 401 {
        return Err(Error::Auth);
    }
    let message = serde_json::from_slice::<Value>(&r.body).ok().and_then(|v| v["message"].as_str().map(str::to_owned));
    Err(Error::Http { status: r.status, message: message.unwrap_or_else(|| "GitHub request failed".into()) })
}

impl<H: HttpClient, T: TokenProvider> Remote for GitHub<H, T> {
    // A new repository has no branch and the Git Data API refuses it, so the contents API makes the first commit.
    async fn head(&self) -> Result<String> {
        let payload = match self.json(Method::Get, &self.branch_path(), None).await {
            Ok(p) => p,
            Err(e @ Error::Http { status: 404, .. }) => {
                if !self.json(Method::Get, "branches", None).await?.as_array().is_some_and(Vec::is_empty) {
                    return Err(e);
                }
                let body = json!({"message": INIT_MESSAGE, "content": BASE64_STANDARD.encode(format!("# {}\n", self.repo)), "branch": self.branch});
                self.json(Method::Put, &format!("contents/{INIT_FILE}"), Some(body)).await?
            }
            Err(e) => return Err(e),
        };
        oid(&payload["commit"]["sha"])
    }

    async fn download_snapshot(&self, known: &SyncState, pending: &HashSet<String>) -> Result<Snapshot> {
        let head = self.head().await?;
        let commit = self.json(Method::Get, &format!("git/commits/{head}"), None).await?;
        let tree = self.json(Method::Get, &format!("git/trees/{}?recursive=1", oid(&commit["tree"]["sha"])?), None).await?;
        // ponytail: legacy fell back to a tarball here; a truncated tree (100k entries) fails instead.
        if tree["truncated"] == true {
            return Err(invalid("GitHub repository tree is too large"));
        }
        let mut entries = HashMap::new();
        for e in tree["tree"].as_array().ok_or_else(|| invalid("Unreadable GitHub repository tree"))? {
            let (Some(path), true) = (e["path"].as_str(), e["type"] == "blob") else { continue };
            entries.insert(path.to_owned(), oid(&e["sha"])?);
        }
        let marker = match entries.get(MANIFEST) {
            Some(sha) if self.blob(sha).await? == MARKER => true,
            Some(_) => return Err(invalid("Unsupported repository format")),
            None => false,
        };
        // ponytail: metadata is fetched whole each cycle; persist a basis to skip unchanged records.
        let mut records = HashMap::new();
        for (path, sha) in entries.iter().filter(|(p, _)| is_record(p)) {
            records.insert(path.clone(), self.blob(sha).await?);
        }
        let manifest = Manifest::from_records(&records)?;
        let mut sync = SyncState { head_revision: Some(head), ..SyncState::default() };
        let mut files = HashMap::new();
        for n in manifest.live().filter(|n| n.kind == NodeKind::File) {
            let sha = entries.get(&file_key(n)).ok_or_else(|| invalid("GitHub tree is missing a repository file"))?;
            sync.file_revisions.insert(n.id.clone(), Some(sha.clone()));
            if known.file_revisions.get(&n.id) != Some(&Some(sha.clone())) || pending.contains(&n.id) {
                files.insert(n.id.clone(), crate::repository::sync::SnapFile::Bytes(self.blob(sha).await?));
            }
        }
        Ok(Snapshot { manifest, records, marker, files, sync })
    }

    async fn upload(&self, plan: &Plan, expected: &str) -> Result<SyncState> {
        if let Some(path) = plan.additions.iter().find(|(_, b)| b.len() > MAX_FILE).map(|(p, _)| p) {
            return Err(Error::Invalid(format!("File {path} exceeds the 100 MB GitHub sync limit")));
        }
        if self.head().await? != expected {
            return Err(Error::HeadMoved);
        }
        let parent = self.json(Method::Get, &format!("git/commits/{expected}"), None).await?;
        let mut tree = Vec::new();
        let mut shas = HashMap::new();
        for (path, bytes) in &plan.additions {
            let blob = self.json(Method::Post, "git/blobs", Some(json!({"content": BASE64_STANDARD.encode(bytes), "encoding": "base64"}))).await?;
            let sha = oid(&blob["sha"])?;
            tree.push(json!({"path": path, "mode": FILE_MODE, "type": "blob", "sha": sha}));
            shas.insert(path.as_str(), sha);
        }
        for path in &plan.deletions {
            tree.push(json!({"path": path, "mode": FILE_MODE, "type": "blob", "sha": null}));
        }
        let tree = self.json(Method::Post, "git/trees", Some(json!({"base_tree": parent["tree"]["sha"], "tree": tree}))).await?;
        let commit = self.json(Method::Post, "git/commits", Some(json!({"message": COMMIT_MESSAGE, "tree": tree["sha"], "parents": [expected]}))).await?;
        let commit = oid(&commit["sha"])?;
        if self.head().await? != expected {
            return Err(Error::HeadMoved);
        }
        let update = json!({"sha": commit, "force": false});
        if let Err(e) = self.json(Method::Patch, &format!("git/refs/heads/{}", self.branch), Some(update)).await {
            if !self.observed(&commit).await? {
                return Err(match e {
                    Error::Http { status: 409 | 422, .. } => Error::HeadMoved,
                    e => e,
                });
            }
        }
        let mut sync = plan.snapshot.sync.clone();
        sync.head_revision = Some(commit);
        let manifest = &plan.snapshot.manifest;
        sync.file_revisions.retain(|id, _| manifest.node(id).is_some());
        for n in manifest.live().filter(|n| n.kind == NodeKind::File) {
            if let Some(sha) = shas.get(file_key(n).as_str()) {
                sync.file_revisions.insert(n.id.clone(), Some(sha.clone()));
            }
        }
        Ok(sync)
    }
}
