use std::{
    collections::{HashMap, HashSet},
    io::Read,
    time::Duration,
};

use futures::{StreamExt, TryStreamExt, stream};

use base64::prelude::*;
use serde_json::{Value, json};
use web_time::{SystemTime, UNIX_EPOCH};

use super::{
    Error, HttpClient, Method, Remote, Request, Response, Result, TokenProvider,
    encode::blob_sha,
};
use crate::repository::{
    MANIFEST, MARKER, SyncState,
    manifest::{Manifest, NodeKind, is_record},
    sync::{Plan, SnapFile, Snapshot, file_key},
};

const API: &str = "https://api.github.com";
const CONCURRENCY: usize = 4;
const CODELOAD: &str = "https://codeload.github.com/";
const CORRUPT_FILE: &str = "GitHub tree contains an invalid repository file";
const MAX_WAIT: u64 = 60;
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
    !part.is_empty()
        && part != "."
        && part != ".."
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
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
        Ok(Self {
            http,
            tokens,
            owner: owner.into(),
            repo: repo.into(),
            branch: branch.into(),
        })
    }

    fn url(&self, rest: &str) -> String {
        format!("{API}/repos/{}/{}/{rest}", self.owner, self.repo)
    }

    async fn send(
        &self,
        method: Method,
        rest: &str,
        body: Option<Value>,
        accept: &str,
    ) -> Result<Response> {
        check(self.send_raw(method, rest, body, accept).await?)
    }

    async fn send_raw(
        &self,
        method: Method,
        rest: &str,
        body: Option<Value>,
        accept: &str,
    ) -> Result<Response> {
        authed(
            &self.http,
            &self.tokens,
            method,
            &self.url(rest),
            body.as_ref(),
            accept,
        )
        .await
    }

    async fn json(&self, method: Method, rest: &str, body: Option<Value>) -> Result<Value> {
        Ok(serde_json::from_slice(
            &self.send(method, rest, body, ACCEPT_JSON).await?.body,
        )?)
    }

    async fn blob(&self, sha: &str) -> Result<Vec<u8>> {
        let bytes = self
            .send(Method::Get, &format!("git/blobs/{sha}"), None, ACCEPT_RAW)
            .await?
            .body;
        if blob_sha(&bytes) != sha {
            return Err(invalid("GitHub blob does not match its pinned revision"));
        }
        Ok(bytes)
    }

    // Bounded concurrency: a full download is hundreds of small GETs, but unbounded would trip secondary rate limits.
    async fn blobs<K>(&self, items: Vec<(K, String)>) -> Result<Vec<(K, Vec<u8>)>> {
        stream::iter(items)
            .map(|(k, sha)| async move { Ok::<_, Error>((k, self.blob(&sha).await?)) })
            .buffer_unordered(CONCURRENCY)
            .try_collect()
            .await
    }

    // ponytail: the whole archive is held in memory; upgrade by streaming entries as they decompress.
    async fn tarball_snapshot(
        &self,
        head: String,
        known: &SyncState,
        pending: &HashSet<String>,
    ) -> Result<Snapshot> {
        let r = self
            .send_raw(Method::Get, &format!("tarball/{head}"), None, ACCEPT_JSON)
            .await?;
        let r = if (300..400).contains(&r.status) {
            let url = r
                .header("location")
                .filter(|l| l.starts_with(CODELOAD))
                .ok_or_else(|| invalid("Unexpected GitHub archive redirect"))?;
            // No Authorization: the codeload URL is pre-signed and must not leak the token.
            let headers = vec![(H_AGENT.to_owned(), AGENT.to_owned())];
            self.http
                .send(Request {
                    method: Method::Get,
                    url: url.to_owned(),
                    headers,
                    body: Vec::new(),
                })
                .await?
        } else {
            r
        };
        let mut archive = untar(&check(r)?.body)?;
        let marker = marker_ok(archive.get(MANIFEST).map(Vec::as_slice))?;
        let records: HashMap<_, _> = archive
            .iter()
            .filter(|(p, _)| is_record(p))
            .map(|(p, b)| (p.clone(), b.clone()))
            .collect();
        let (mut snap, wanted) = assemble(
            head,
            marker,
            records,
            &HashSet::new(),
            known,
            pending,
            |k| archive.get(k).map(|b| blob_sha(b)),
        )?;
        for (id, key, _) in wanted {
            snap.files.insert(
                id,
                SnapFile::Bytes(archive.remove(&key).unwrap_or_default()),
            );
        }
        Ok(snap)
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
        match self
            .json(Method::Get, &format!("compare/{commit}...{head}"), None)
            .await
        {
            Ok(c) => Ok(c["status"] == "ahead" || c["status"] == "identical"),
            // GitHub 404s a commit it never received.
            Err(Error::Http { status: 404, .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

fn marker_ok(bytes: Option<&[u8]>) -> Result<bool> {
    match bytes {
        Some(b) if b == MARKER => Ok(true),
        Some(_) => Err(invalid("Unsupported repository format")),
        None => Ok(false),
    }
}

fn untar(gz: &[u8]) -> Result<HashMap<String, Vec<u8>>> {
    let mut files = HashMap::new();
    for e in tar::Archive::new(flate2::read::GzDecoder::new(gz)).entries()? {
        let mut e = e?;
        if !e.header().entry_type().is_file() {
            continue;
        }
        let path = e
            .path()?
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| invalid("Invalid GitHub archive path"))?;
        if path.split('/').any(|c| c == "..") {
            return Err(invalid("Invalid GitHub archive path"));
        }
        let Some((_, rest)) = path.split_once('/') else {
            continue;
        };
        let mut bytes = Vec::new();
        e.read_to_end(&mut bytes)?;
        files.insert(rest.to_owned(), bytes);
    }
    Ok(files)
}

type Wanted = (String, String, String);

// Files to fetch are (id, key, sha); a file whose revision matches `known` is left out unless it has pending edits.
fn assemble(
    head: String,
    marker: bool,
    records: HashMap<String, Vec<u8>>,
    odd: &HashSet<&str>,
    known: &SyncState,
    pending: &HashSet<String>,
    rev: impl Fn(&str) -> Option<String>,
) -> Result<(Snapshot, Vec<Wanted>)> {
    let (manifest, corrupt) = Manifest::from_records(&records);
    let mut sync = SyncState {
        head_revision: Some(head),
        ..SyncState::default()
    };
    let mut wanted = Vec::new();
    for n in manifest.live().filter(|n| n.kind == NodeKind::File) {
        let key = file_key(n);
        if odd.contains(key.as_str()) {
            return Err(invalid(CORRUPT_FILE));
        }
        let sha =
            rev(&key).ok_or_else(|| invalid("GitHub tree is missing a repository file"))?;
        sync.file_revisions.insert(n.id.clone(), Some(sha.clone()));
        if known.file_revisions.get(&n.id) != Some(&Some(sha.clone()))
            || pending.contains(&n.id)
        {
            wanted.push((n.id.clone(), key, sha));
        }
    }
    Ok((
        Snapshot {
            manifest,
            records,
            marker,
            files: HashMap::new(),
            sync,
            corrupt,
        },
        wanted,
    ))
}

/// Authenticated, with one 401 refresh and one rate-limit wait; other statuses come back unchecked.
pub(super) async fn authed<H: HttpClient, T: TokenProvider>(
    http: &H,
    tokens: &T,
    method: Method,
    url: &str,
    body: Option<&Value>,
    accept: &str,
) -> Result<Response> {
    let mut token = tokens.token().await?;
    let (mut refreshed, mut waited) = (false, false);
    let body_bytes = body
        .map(serde_json::to_vec)
        .transpose()?
        .unwrap_or_default();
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
        let r = http
            .send(Request {
                method,
                url: url.to_owned(),
                headers,
                body: body_bytes.clone(),
            })
            .await?;
        if r.status == 401 && !refreshed {
            token = match tokens.refresh(&token).await {
                Err(Error::Auth) => {
                    tokens.revoked();
                    return Err(Error::Auth);
                }
                t => t?,
            };
            refreshed = true;
            continue;
        }
        if r.status == 401 {
            tokens.revoked();
        }
        if limited(&r)
            && !waited
            && let Some(d) = delay(&r).filter(|d| *d <= MAX_WAIT)
        {
            http.sleep(Duration::from_secs(d)).await;
            waited = true;
            continue;
        }
        return if r.status == 401 || limited(&r) {
            check(r)
        } else {
            Ok(r)
        };
    }
}

fn limited(r: &Response) -> bool {
    r.status == 429
        || (r.status == 403
            && (r.header(H_RETRY).is_some() || r.header(H_REMAINING) == Some("0")))
}

fn delay(r: &Response) -> Option<u64> {
    let num = |h| r.header(h).and_then(|v| v.parse::<u64>().ok());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    num(H_RETRY).or(num(H_RESET).map(|t| t.saturating_sub(now)))
}

pub(super) fn check(r: Response) -> Result<Response> {
    if (200..300).contains(&r.status) {
        return Ok(r);
    }
    if limited(&r) {
        return Err(Error::RateLimited(delay(&r)));
    }
    if r.status == 401 {
        return Err(Error::Auth);
    }
    let message = serde_json::from_slice::<Value>(&r.body)
        .ok()
        .and_then(|v| v["message"].as_str().map(str::to_owned));
    Err(Error::Http {
        status: r.status,
        message: message.unwrap_or_else(|| "GitHub request failed".into()),
    })
}

impl<H: HttpClient, T: TokenProvider> Remote for GitHub<H, T> {
    // A new repository has no branch and the Git Data API refuses it, so the contents API makes the first commit.
    async fn head(&self) -> Result<String> {
        let payload = match self.json(Method::Get, &self.branch_path(), None).await {
            Ok(p) => p,
            Err(e @ Error::Http { status: 404, .. }) => {
                if !self
                    .json(Method::Get, "branches", None)
                    .await?
                    .as_array()
                    .is_some_and(Vec::is_empty)
                {
                    return Err(e);
                }
                let body = json!({"message": INIT_MESSAGE, "content": BASE64_STANDARD.encode(format!("# {}\n", self.repo)), "branch": self.branch});
                self.json(Method::Put, &format!("contents/{INIT_FILE}"), Some(body))
                    .await?
            }
            Err(e) => return Err(e),
        };
        oid(&payload["commit"]["sha"])
    }

    async fn download_snapshot(
        &self,
        known: &SyncState,
        pending: &HashSet<String>,
        held: &HashMap<String, Vec<u8>>,
    ) -> Result<Snapshot> {
        let head = self.head().await?;
        let commit = self
            .json(Method::Get, &format!("git/commits/{head}"), None)
            .await?;
        let tree = self
            .json(
                Method::Get,
                &format!("git/trees/{}?recursive=1", oid(&commit["tree"]["sha"])?),
                None,
            )
            .await?;
        if tree["truncated"] == true {
            return self.tarball_snapshot(head, known, pending).await;
        }
        let mut entries = HashMap::new();
        let mut odd = HashSet::new();
        for e in tree["tree"]
            .as_array()
            .ok_or_else(|| invalid("Unreadable GitHub repository tree"))?
        {
            let Some(path) = e["path"].as_str().filter(|_| e["type"] != "tree") else {
                continue;
            };
            if e["type"] == "blob" && matches!(e["mode"].as_str(), Some("100644" | "100755")) {
                entries.insert(path.to_owned(), oid(&e["sha"])?);
            } else {
                odd.insert(path);
            }
        }
        if odd.iter().any(|p| *p == MANIFEST || is_record(p)) {
            return Err(invalid(CORRUPT_FILE));
        }
        let marker = match entries.get(MANIFEST) {
            Some(sha) => Some(self.blob(sha).await?),
            None => None,
        };
        let marker = marker_ok(marker.as_deref())?;
        let mut records = HashMap::new();
        let mut todo = Vec::new();
        for (path, sha) in entries.iter().filter(|(p, _)| is_record(p)) {
            match held.get(sha) {
                Some(b) => records.insert(path.clone(), b.clone()),
                None => {
                    todo.push((path.clone(), sha.clone()));
                    None
                }
            };
        }
        records.extend(self.blobs(todo).await?);
        let (mut snap, wanted) = assemble(head, marker, records, &odd, known, pending, |k| {
            entries.get(k).cloned()
        })?;
        let wanted = wanted
            .into_iter()
            .map(|(id, _, sha)| (id, sha))
            .collect::<Vec<_>>();
        let fetched = self.blobs(wanted.clone()).await?;
        snap.files
            .extend(fetched.into_iter().map(|(id, b)| (id, SnapFile::Bytes(b))));
        Ok(snap)
    }

    async fn upload(&self, plan: &Plan, expected: &str) -> Result<SyncState> {
        if let Some(path) = plan
            .additions
            .iter()
            .find(|(_, b)| b.len() > MAX_FILE)
            .map(|(p, _)| p)
        {
            return Err(Error::Invalid(format!(
                "File {path} exceeds the 100 MB GitHub sync limit"
            )));
        }
        if self.head().await? != expected {
            return Err(Error::HeadMoved);
        }
        let parent = self
            .json(Method::Get, &format!("git/commits/{expected}"), None)
            .await?;
        let mut tree = Vec::new();
        let mut shas = HashMap::new();
        for (path, bytes) in &plan.additions {
            let inline = (path == MANIFEST || is_record(path))
                .then(|| std::str::from_utf8(bytes).ok())
                .flatten();
            if let Some(content) = inline {
                tree.push(json!({"path": path, "mode": FILE_MODE, "type": "blob", "content": content}));
                continue;
            }
            // Serial: GitHub asks that content-creating requests not run concurrently, to avoid secondary rate limits.
            let blob = self
                .json(
                    Method::Post,
                    "git/blobs",
                    Some(
                        json!({"content": BASE64_STANDARD.encode(bytes), "encoding": "base64"}),
                    ),
                )
                .await?;
            let sha = oid(&blob["sha"])?;
            tree.push(json!({"path": path, "mode": FILE_MODE, "type": "blob", "sha": sha}));
            shas.insert(path.as_str(), sha);
        }
        for path in &plan.deletions {
            tree.push(json!({"path": path, "mode": FILE_MODE, "type": "blob", "sha": null}));
        }
        let tree = self
            .json(
                Method::Post,
                "git/trees",
                Some(json!({"base_tree": parent["tree"]["sha"], "tree": tree})),
            )
            .await?;
        let commit = self.json(Method::Post, "git/commits", Some(json!({"message": COMMIT_MESSAGE, "tree": tree["sha"], "parents": [expected]}))).await?;
        let commit = oid(&commit["sha"])?;
        if self.head().await? != expected {
            return Err(Error::HeadMoved);
        }
        let update = json!({"sha": commit, "force": false});
        if let Err(e) = self
            .json(
                Method::Patch,
                &format!("git/refs/heads/{}", self.branch),
                Some(update),
            )
            .await
        {
            if !self.observed(&commit).await? {
                return Err(match e {
                    Error::Http {
                        status: 409 | 422, ..
                    } => Error::HeadMoved,
                    e => e,
                });
            }
        }
        let mut sync = plan.snapshot.sync.clone();
        sync.head_revision = Some(commit);
        let manifest = &plan.snapshot.manifest;
        sync.file_revisions
            .retain(|id, _| manifest.node(id).is_some());
        for n in manifest.live().filter(|n| n.kind == NodeKind::File) {
            if let Some(sha) = shas.get(file_key(n).as_str()) {
                sync.file_revisions.insert(n.id.clone(), Some(sha.clone()));
            }
        }
        Ok(sync)
    }
}
