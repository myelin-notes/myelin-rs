use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    rc::Rc,
    time::Duration,
};

use futures::executor::block_on;
use myelin_core::{
    block::sha256_hex,
    repository::{
        IdSource, MemStorage, Node, NodeKind, Repository, SettingKind, SyncState,
        remote::{
            Error, GitHub, HttpClient, Method, Remote, Request, Response, Result,
            TokenProvider, begin, blob_sha, exchange, finish, sync,
        },
        sync::{Plan, Snapshot},
    },
};

const PREFIX: &str = "https://api.github.com/repos/o/r/";
const GOOD: &str = "good";

#[derive(Default)]
struct Hub {
    blobs: HashMap<String, Vec<u8>>,
    trees: HashMap<String, BTreeMap<String, String>>,
    commits: HashMap<String, (String, Option<String>)>,
    head: Option<String>,
    n: u64,
    log: Vec<String>,
    before_ref: Option<Box<dyn FnOnce(&mut Hub)>>,
    limits: VecDeque<(u16, Vec<(String, String)>)>,
    sleeps: Vec<Duration>,
    truncated: bool,
    codeload_auth: Vec<bool>,
}

impl Hub {
    fn id(&mut self) -> String {
        self.n += 1;
        sha256_hex(&self.n.to_be_bytes())[..40].into()
    }

    fn blob(&mut self, bytes: Vec<u8>) -> String {
        let sha = blob_sha(&bytes);
        self.blobs.insert(sha.clone(), bytes);
        sha
    }

    fn commit_tree(&mut self, tree: BTreeMap<String, String>) -> String {
        let (t, c) = (self.id(), self.id());
        self.trees.insert(t.clone(), tree);
        self.commits.insert(c.clone(), (t, self.head.clone()));
        self.head = Some(c.clone());
        c
    }

    fn files(&self) -> BTreeMap<String, String> {
        self.head
            .as_ref()
            .map(|h| self.trees[&self.commits[h].0].clone())
            .unwrap_or_default()
    }

    fn put(&mut self, path: &str, bytes: &[u8]) -> String {
        let mut t = self.files();
        let sha = self.blob(bytes.to_vec());
        t.insert(path.into(), sha);
        self.commit_tree(t)
    }

    fn remove(&mut self, path: &str) {
        let mut t = self.files();
        t.remove(path);
        self.commit_tree(t);
    }

    fn json(&self, path: &str) -> serde_json::Value {
        serde_json::from_slice(&self.blobs[&self.files()[path]]).unwrap()
    }

    fn tarball(&self, head: &str) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (path, sha) in self.files() {
            let bytes = &self.blobs[&sha];
            let mut h = tar::Header::new_gnu();
            h.set_size(bytes.len() as u64);
            h.set_mode(0o644);
            b.append_data(&mut h, format!("o-r-{head}/{path}"), bytes.as_slice())
                .unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    fn descends(&self, from: &str, to: &str) -> bool {
        let mut at = Some(to.to_owned());
        while let Some(c) = at {
            if c == from {
                return true;
            }
            at = self.commits[&c].1.clone();
        }
        false
    }
}

fn unb64(s: &str) -> Vec<u8> {
    const A: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut out, mut acc, mut bits) = (Vec::new(), 0u32, 0);
    for c in s.bytes().filter(|c| *c != b'=') {
        acc = acc << 6 | A.find(c as char).unwrap() as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

#[derive(Clone, Default)]
struct Fake(Rc<RefCell<Hub>>);

fn reply(status: u16, body: serde_json::Value) -> Result<Response> {
    Ok(Response {
        status,
        headers: vec![],
        body: serde_json::to_vec(&body).unwrap(),
    })
}

impl HttpClient for Fake {
    async fn sleep(&self, d: Duration) {
        self.0.borrow_mut().sleeps.push(d);
    }

    async fn send(&self, r: Request) -> Result<Response> {
        let mut h = self.0.borrow_mut();
        if r.url.starts_with("https://codeload.github.com/") {
            h.codeload_auth
                .push(r.headers.iter().any(|(k, _)| k == "Authorization"));
            let head = h.head.clone().unwrap();
            return Ok(Response {
                status: 200,
                headers: vec![],
                body: h.tarball(&head),
            });
        }
        let auth = r
            .headers
            .iter()
            .find(|(k, _)| k == "Authorization")
            .map(|(_, v)| v.as_str());
        if auth != Some(&format!("Bearer {GOOD}")) {
            return reply(401, serde_json::json!({"message": "Bad credentials"}));
        }
        if let Some((status, headers)) = h.limits.pop_front() {
            return Ok(Response {
                status,
                headers,
                body: b"{}".to_vec(),
            });
        }
        let rest = r.url.strip_prefix(PREFIX).unwrap();
        h.log.push(format!("{:?} {rest}", r.method));
        let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let (path, _) = rest.split_once('?').unwrap_or((rest, ""));
        match (r.method, path) {
            (Method::Get, "branches/main") => match &h.head {
                Some(c) => reply(200, serde_json::json!({"commit": {"sha": c}})),
                None => reply(404, serde_json::json!({"message": "Branch not found"})),
            },
            (Method::Get, "branches") => reply(
                200,
                serde_json::json!(h.head.iter().map(|_| 1).collect::<Vec<_>>()),
            ),
            (Method::Put, "contents/README.md") => {
                let c = h.put("README.md", b"# r\n");
                reply(201, serde_json::json!({"commit": {"sha": c}}))
            }
            (Method::Get, p) if p.starts_with("git/commits/") => reply(
                200,
                serde_json::json!({"tree": {"sha": h.commits[&p[12..]].0}}),
            ),
            (Method::Get, p) if p.starts_with("git/trees/") => {
                let t: Vec<_> = h.trees[&p[10..]].iter().map(|(k, v)| serde_json::json!({"path": k, "type": "blob", "mode": "100644", "sha": v})).collect();
                reply(
                    200,
                    serde_json::json!({"truncated": h.truncated, "tree": t}),
                )
            }
            (Method::Get, p) if p.starts_with("tarball/") => {
                let location =
                    format!("https://codeload.github.com/o/r/legacy.tar.gz/{}", &p[8..]);
                Ok(Response {
                    status: 302,
                    headers: vec![("Location".into(), location)],
                    body: vec![],
                })
            }
            (Method::Get, p) if p.starts_with("git/blobs/") => Ok(Response {
                status: 200,
                headers: vec![],
                body: h.blobs[&p[10..]].clone(),
            }),
            (Method::Post, "git/blobs") => {
                let sha = h.blob(unb64(body["content"].as_str().unwrap()));
                reply(201, serde_json::json!({"sha": sha}))
            }
            (Method::Post, "git/trees") => {
                let mut t = h.trees[body["base_tree"].as_str().unwrap()].clone();
                for e in body["tree"].as_array().unwrap() {
                    let path = e["path"].as_str().unwrap().to_owned();
                    match (e["sha"].as_str(), e["content"].as_str()) {
                        (Some(s), _) => t.insert(path, s.into()),
                        (None, Some(c)) => t.insert(path, h.blob(c.as_bytes().to_vec())),
                        (None, None) => t.remove(&path),
                    };
                }
                let id = h.id();
                h.trees.insert(id.clone(), t);
                reply(201, serde_json::json!({"sha": id}))
            }
            (Method::Post, "git/commits") => {
                let id = h.id();
                let parent = body["parents"][0].as_str().map(str::to_owned);
                h.commits
                    .insert(id.clone(), (body["tree"].as_str().unwrap().into(), parent));
                reply(201, serde_json::json!({"sha": id}))
            }
            (Method::Patch, "git/refs/heads/main") => {
                if let Some(hook) = h.before_ref.take() {
                    hook(&mut h);
                }
                let sha = body["sha"].as_str().unwrap();
                if h.commits[sha].1 != h.head {
                    return reply(
                        422,
                        serde_json::json!({"message": "Update is not a fast forward"}),
                    );
                }
                h.head = Some(sha.into());
                reply(200, serde_json::json!({}))
            }
            (Method::Get, p) if p.starts_with("compare/") => {
                let (a, b) = p[8..].split_once("...").unwrap();
                let status = if a == b {
                    "identical"
                } else if h.descends(a, b) {
                    "ahead"
                } else {
                    "diverged"
                };
                reply(200, serde_json::json!({"status": status}))
            }
            _ => panic!("unrouted {:?} {rest}", r.method),
        }
    }
}

struct Tokens {
    current: RefCell<String>,
    next: &'static str,
    refreshes: Cell<usize>,
}

impl Tokens {
    fn new(current: &str, next: &'static str) -> Self {
        Self {
            current: current.to_owned().into(),
            next,
            refreshes: Cell::new(0),
        }
    }
}

impl TokenProvider for &Tokens {
    async fn token(&self) -> Result<String> {
        Ok(self.current.borrow().clone())
    }

    fn revoked(&self) {}

    async fn refresh(&self, _rejected: &str) -> Result<String> {
        self.refreshes.set(self.refreshes.get() + 1);
        *self.current.borrow_mut() = self.next.into();
        Ok(self.next.into())
    }
}

fn ids(p: &'static str) -> IdSource {
    let mut n = 0;
    Box::new(move || {
        n += 1;
        format!("{p}{n}")
    })
}

struct Device {
    repo: Repository<MemStorage>,
    tokens: Tokens,
}

fn device(p: &'static str) -> Device {
    Device {
        repo: Repository::open_with(MemStorage::default(), true, ids(p)).unwrap(),
        tokens: Tokens::new(GOOD, GOOD),
    }
}

impl Device {
    fn sync(&mut self, hub: &Fake) -> Result<myelin_core::repository::remote::SyncOutcome> {
        let gh = GitHub::new(hub.clone(), &self.tokens, "o", "r", "main").unwrap();
        block_on(sync(&mut self.repo, &gh))
    }

    fn note(&mut self, id: &str, strokes: usize) {
        if self.repo.get(id).is_none() {
            self.repo
                .put_node(&Node::new(id, id, NodeKind::File, 1))
                .unwrap();
        }
        let mut d = self.repo.load_document(id).unwrap_or_default();
        if d.layers().is_empty() {
            d.add_layer();
        }
        let l = d.layers()[0].id;
        for _ in 0..strokes {
            let x = d.strokes(l, 0).len() as u32 * 10 + self.repo.outbox().len() as u32 + 7;
            d.add_stroke(l, &[[x, 0], [x + 1, 1]]);
        }
        self.repo.save_document(id, &d, 2).unwrap();
    }

    fn strokes(&self, id: &str) -> usize {
        let d = self.repo.load_document(id).unwrap();
        d.strokes(d.layers()[0].id, 0).len()
    }
}

fn names(d: &Device) -> Vec<String> {
    let mut n: Vec<_> = d.repo.nodes().iter().map(|n| n.name.clone()).collect();
    n.sort();
    n
}

#[test]
fn two_devices_converge_and_idle_sync_downloads_nothing() {
    let hub = Fake::default();
    let (mut a, mut b) = (device("a"), device("b"));
    a.note("n", 1);
    assert!(a.sync(&hub).unwrap().uploaded);
    b.sync(&hub).unwrap();
    assert_eq!(b.strokes("n"), 1);

    b.note("n", 1);
    a.note("n", 1);
    b.sync(&hub).unwrap();
    a.sync(&hub).unwrap();
    b.sync(&hub).unwrap();
    assert_eq!((a.strokes("n"), b.strokes("n")), (3, 3));
    assert!(a.repo.outbox().is_empty() && b.repo.outbox().is_empty());

    let before = hub.0.borrow().log.len();
    let out = a.sync(&hub).unwrap();
    assert!(!out.uploaded);
    assert_eq!(hub.0.borrow().log.len(), before + 1, "only the head lookup");
}

#[test]
fn first_sync_initializes_an_empty_remote() {
    let hub = Fake::default();
    let mut a = device("a");
    a.note("n", 1);
    a.sync(&hub).unwrap();
    let files: Vec<_> = hub.0.borrow().files().into_keys().collect();
    assert_eq!(
        files,
        [
            "README.md",
            "files/n.meta.json",
            "files/n.myelin",
            "manifest.json",
            "repository.json"
        ]
    );
}

#[test]
fn head_moving_before_the_ref_update_retries_on_the_new_head() {
    let hub = Fake::default();
    let mut a = device("a");
    a.note("n", 1);
    a.sync(&hub).unwrap();
    a.note("n", 1);
    hub.0.borrow_mut().before_ref = Some(Box::new(|h| {
        h.put("other.txt", b"x");
    }));
    assert!(a.sync(&hub).unwrap().uploaded);
    let files = hub.0.borrow().files();
    assert!(files.contains_key("other.txt"));
    assert_eq!(
        files["files/n.myelin"],
        blob_sha(&a.repo.load_document("n").unwrap().encode())
    );
    assert!(a.repo.outbox().is_empty());
}

#[test]
fn a_401_refreshes_the_token_once_and_retries() {
    let hub = Fake::default();
    let mut a = device("a");
    a.tokens = Tokens::new("stale", GOOD);
    a.note("n", 1);
    a.sync(&hub).unwrap();
    assert_eq!(a.tokens.refreshes.get(), 1);

    let mut b = device("b");
    b.tokens = Tokens::new("stale", "still-stale");
    b.note("m", 1);
    assert!(matches!(b.sync(&hub), Err(Error::Auth)));
    assert_eq!(b.tokens.refreshes.get(), 1);
    assert!(
        !b.repo.outbox().is_empty(),
        "nothing is dropped on auth failure"
    );
}

#[test]
fn an_edit_to_a_note_another_device_deleted_comes_back_as_a_copy_everywhere() {
    let hub = Fake::default();
    let (mut a, mut b) = (device("a"), device("b"));
    a.note("n", 1);
    a.sync(&hub).unwrap();
    b.sync(&hub).unwrap();
    a.repo.delete("n").unwrap();
    a.sync(&hub).unwrap();
    b.note("n", 1);
    b.sync(&hub).unwrap();
    a.sync(&hub).unwrap();
    b.sync(&hub).unwrap();
    for d in [&a, &b] {
        assert_eq!(names(d), ["n (Recovered deleted file)"]);
        assert!(d.repo.get("n").is_none());
    }
    let copy = a.repo.nodes()[0].id.clone();
    assert_eq!(a.strokes(&copy), 2);
}

struct Stuck {
    uploads: Cell<usize>,
}

impl Remote for Stuck {
    async fn head(&self) -> Result<String> {
        Ok("0".repeat(40))
    }

    async fn download_snapshot(
        &self,
        _: &SyncState,
        _: &HashSet<String>,
        _: &HashMap<String, Vec<u8>>,
    ) -> Result<Snapshot> {
        Ok(Snapshot {
            manifest: Default::default(),
            records: HashMap::new(),
            marker: true,
            files: HashMap::new(),
            sync: SyncState {
                head_revision: Some("0".repeat(40)),
                ..SyncState::default()
            },
            corrupt: Vec::new(),
        })
    }

    async fn upload(&self, _: &Plan, _: &str) -> Result<SyncState> {
        self.uploads.set(self.uploads.get() + 1);
        Err(Error::HeadMoved)
    }
}

#[test]
fn a_head_that_keeps_moving_gives_up_without_losing_the_queue() {
    let mut a = device("a");
    a.note("n", 1);
    let remote = Stuck {
        uploads: Cell::new(0),
    };
    assert!(matches!(
        block_on(sync(&mut a.repo, &remote)),
        Err(Error::HeadMoved)
    ));
    assert_eq!(remote.uploads.get(), 3);
    assert!(!a.repo.outbox().is_empty());
}

#[test]
fn blob_sha_matches_git() {
    assert_eq!(
        blob_sha(b"hello\n"),
        "ce013625030ba8dba906f756967f9e9ca394464a"
    );
    assert_eq!(blob_sha(b""), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391");
}

#[test]
fn an_edit_between_exchange_and_finish_stays_queued_and_uploads_next_sync() {
    let hub = Fake::default();
    let mut a = device("a");
    a.note("n", 1);
    a.sync(&hub).unwrap();

    a.note("n", 1);
    let gh = GitHub::new(hub.clone(), &a.tokens, "o", "r", "main").unwrap();
    let x = block_on(exchange(&gh, begin(&mut a.repo).unwrap())).unwrap();
    a.note("n", 1);
    assert!(finish(&mut a.repo, x).unwrap().uploaded);
    assert!(!a.repo.outbox().is_empty());
    assert_eq!(a.strokes("n"), 3);
    assert_ne!(
        hub.0.borrow().files()["files/n.myelin"],
        blob_sha(&a.repo.load_document("n").unwrap().encode())
    );

    assert!(a.sync(&hub).unwrap().uploaded);
    assert_eq!(
        hub.0.borrow().files()["files/n.myelin"],
        blob_sha(&a.repo.load_document("n").unwrap().encode())
    );
    assert!(a.repo.outbox().is_empty());
}

#[test]
fn a_note_whose_sidecar_vanished_remotely_survives_and_is_republished() {
    let hub = Fake::default();
    let mut a = device("a");
    a.note("n", 1);
    a.sync(&hub).unwrap();
    hub.0.borrow_mut().remove("files/n.meta.json");
    a.sync(&hub).unwrap();
    assert_eq!(a.strokes("n"), 1);
    assert!(a.sync(&hub).unwrap().uploaded);
    assert_eq!(hub.0.borrow().json("files/n.meta.json")["node"]["id"], "n");
}

#[test]
fn a_corrupt_record_is_repaired_from_the_local_copy() {
    let hub = Fake::default();
    let mut a = device("a");
    a.note("n", 1);
    a.sync(&hub).unwrap();
    hub.0.borrow_mut().put("files/n.meta.json", b"{nope");
    a.sync(&hub).unwrap();
    a.sync(&hub).unwrap();
    assert_eq!(hub.0.borrow().json("files/n.meta.json")["node"]["id"], "n");
    assert_eq!(a.strokes("n"), 1);
}

#[test]
fn corrupt_remote_settings_never_overwrite_local_ones() {
    let hub = Fake::default();
    let mut a = device("a");
    a.repo
        .set_setting(SettingKind::TagRegistry, serde_json::json!(["x"]))
        .unwrap();
    a.note("n", 1);
    a.sync(&hub).unwrap();
    hub.0.borrow_mut().put("repository.json", b"garbage");
    a.sync(&hub).unwrap();
    assert_eq!(
        hub.0.borrow().json("repository.json")["tagRegistry"],
        serde_json::json!(["x"])
    );
    assert_eq!(a.repo.settings().tag_registry, serde_json::json!(["x"]));
}

#[test]
fn flag_types_reach_another_device() {
    let hub = Fake::default();
    let (mut a, mut b) = (device("a"), device("b"));
    let types =
        |name: &str| serde_json::json!([{ "id": "t", "name": name, "color": "#22c55e" }]);
    let set = |d: &mut Device, name| {
        d.repo
            .set_setting(SettingKind::FlagTypes, types(name))
            .unwrap()
    };
    set(&mut a, "To do");
    a.sync(&hub).unwrap();
    b.sync(&hub).unwrap();
    assert_eq!(b.repo.settings().flag_types, types("To do"));
    set(&mut b, "Done");
    b.sync(&hub).unwrap();
    a.sync(&hub).unwrap();
    assert_eq!(a.repo.settings().flag_types, types("Done"));
}

#[test]
fn unknown_sidecar_fields_survive_a_rename() {
    let hub = Fake::default();
    let mut a = device("a");
    a.note("n", 1);
    a.sync(&hub).unwrap();
    let mut rec = hub.0.borrow().json("files/n.meta.json");
    rec["links"] = serde_json::json!(["l"]);
    rec["legacy"] = serde_json::json!(1);
    hub.0
        .borrow_mut()
        .put("files/n.meta.json", &serde_json::to_vec(&rec).unwrap());
    a.sync(&hub).unwrap();
    let mut node = a.repo.get("n").unwrap().clone();
    node.name = "renamed".into();
    a.repo.put_node(&node).unwrap();
    a.sync(&hub).unwrap();
    let rec = hub.0.borrow().json("files/n.meta.json");
    assert_eq!(
        (&rec["node"]["name"], &rec["links"], &rec["legacy"]),
        (&"renamed".into(), &serde_json::json!(["l"]), &1.into())
    );
}

#[test]
fn a_later_sync_fetches_only_the_record_that_changed() {
    let hub = Fake::default();
    let (mut a, mut b) = (device("a"), device("b"));
    for id in ["n", "m", "k"] {
        a.note(id, 1);
    }
    a.sync(&hub).unwrap();
    b.sync(&hub).unwrap();
    let mut rec = hub.0.borrow().json("files/m.meta.json");
    rec["node"]["name"] = "moved".into();
    hub.0
        .borrow_mut()
        .put("files/m.meta.json", &serde_json::to_vec(&rec).unwrap());
    let new = hub.0.borrow().files()["files/m.meta.json"].clone();
    let marker = hub.0.borrow().files()["manifest.json"].clone();
    hub.0.borrow_mut().log.clear();
    b.sync(&hub).unwrap();
    let blobs: Vec<_> = hub
        .0
        .borrow()
        .log
        .iter()
        .filter(|l| l.contains("git/blobs/"))
        .cloned()
        .collect();
    assert_eq!(
        blobs,
        [
            format!("Get git/blobs/{marker}"),
            format!("Get git/blobs/{new}")
        ]
    );
}

fn limit(status: u16, headers: &[(&str, String)]) -> (u16, Vec<(String, String)>) {
    (
        status,
        headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    )
}

#[test]
fn a_rate_limit_waits_the_advertised_time_once_and_retries() {
    let hub = Fake::default();
    let tokens = Tokens::new(GOOD, GOOD);
    let gh = GitHub::new(hub.clone(), &tokens, "o", "r", "main").unwrap();
    hub.0.borrow_mut().put("a", b"x");
    hub.0
        .borrow_mut()
        .limits
        .push_back(limit(429, &[("retry-after", "1".into())]));
    block_on(gh.head()).unwrap();
    assert_eq!(hub.0.borrow().sleeps, [Duration::from_secs(1)]);

    let reset = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    hub.0.borrow_mut().limits.push_back(limit(
        403,
        &[
            ("x-ratelimit-remaining", "0".into()),
            ("x-ratelimit-reset", reset.to_string()),
        ],
    ));
    assert!(matches!(block_on(gh.head()), Err(Error::RateLimited(Some(s))) if s > 60));
    assert_eq!(hub.0.borrow().sleeps.len(), 1);
}

#[test]
fn records_and_the_marker_ride_inline_in_the_tree_request() {
    let hub = Fake::default();
    let mut a = device("a");
    a.note("n", 1);
    a.sync(&hub).unwrap();
    let h = hub.0.borrow();
    let posts = h.log.iter().filter(|l| *l == "Post git/blobs").count();
    assert_eq!(posts, 1, "only the content file needs a blob");
    assert_eq!(h.blobs[&h.files()["manifest.json"]], br#"{"version":4}"#);
    assert_eq!(h.json("files/n.meta.json")["node"]["id"], "n");
}

#[test]
fn a_truncated_tree_falls_back_to_an_unauthenticated_tarball() {
    let hub = Fake::default();
    let (mut a, mut b) = (device("a"), device("b"));
    a.note("n", 2);
    a.sync(&hub).unwrap();
    hub.0.borrow_mut().truncated = true;
    hub.0.borrow_mut().log.clear();
    b.sync(&hub).unwrap();
    assert_eq!(b.strokes("n"), 2);
    let h = hub.0.borrow();
    assert_eq!(h.codeload_auth, [false]);
    assert!(
        h.log.iter().any(|l| l.starts_with("Get tarball/"))
            && !h.log.iter().any(|l| l.contains("git/blobs/"))
    );
}

/// Puts a document with no common history where note `n` was, as a separate conversion does.
fn replace_remotely(hub: &Fake) {
    let mut d = myelin_core::doc::Document::new();
    let l = d.add_layer();
    for x in 0..5 {
        d.add_stroke(l, &[[x * 10, 500], [x * 10 + 1, 501]]);
    }
    hub.0.borrow_mut().put("files/n.myelin", &d.encode());
}

/// Strokes in every layer, so a doubled note shows.
fn total(d: &Device, id: &str) -> usize {
    let d = d.repo.load_document(id).unwrap();
    d.layers().iter().map(|l| l.strokes() as usize).sum()
}

/// The strokes of each "(Recovered edits)" note.
fn recovered(d: &Device) -> Vec<usize> {
    let notes = d.repo.nodes().into_iter();
    notes
        .filter(|n| n.name == "n (Recovered edits)")
        .map(|n| total(d, &n.id))
        .collect()
}

fn two_devices_with_a_note() -> (Fake, Device, Device) {
    let hub = Fake::default();
    let (mut a, mut b) = (device("a"), device("b"));
    a.note("n", 1);
    a.sync(&hub).unwrap();
    b.sync(&hub).unwrap();
    (hub, a, b)
}

#[test]
fn a_note_replaced_elsewhere_is_followed_and_not_merged() {
    let (hub, _, mut b) = two_devices_with_a_note();
    replace_remotely(&hub);
    b.sync(&hub).unwrap();
    assert_eq!((total(&b, "n"), recovered(&b)), (5, vec![]));
    assert!(b.repo.outbox().is_empty());
}

#[test]
fn unsent_edits_to_a_replaced_note_become_a_note_of_their_own() {
    let (hub, mut a, mut b) = two_devices_with_a_note();
    replace_remotely(&hub);
    let theirs = hub.0.borrow().files()["files/n.myelin"].clone();
    b.note("n", 1);
    b.sync(&hub).unwrap();
    a.sync(&hub).unwrap();
    assert_eq!(hub.0.borrow().files()["files/n.myelin"], theirs);
    for d in [&a, &b] {
        assert_eq!((total(d, "n"), recovered(d)), (5, vec![2]));
    }
    assert!(b.repo.outbox().is_empty());
}

#[test]
fn edits_made_while_the_replacement_was_downloading_are_recovered_next_sync() {
    let (hub, mut a, _) = two_devices_with_a_note();
    replace_remotely(&hub);
    let gh = GitHub::new(hub.clone(), &a.tokens, "o", "r", "main").unwrap();
    let x = block_on(exchange(&gh, begin(&mut a.repo).unwrap())).unwrap();
    a.note("n", 1);
    finish(&mut a.repo, x).unwrap();
    assert_eq!(total(&a, "n"), 2, "kept until it has a note of its own");
    a.sync(&hub).unwrap();
    assert_eq!((total(&a, "n"), recovered(&a)), (5, vec![2]));
    assert!(a.repo.outbox().is_empty());
}

/// Two devices with a note of two strokes, and a version of it with one.
fn two_devices_with_a_version() -> (Fake, Device, Device, String) {
    let (hub, mut a, mut b) = two_devices_with_a_note();
    let version = a.repo.capture_version("n", 10).unwrap().unwrap().id;
    a.note("n", 1);
    a.sync(&hub).unwrap();
    b.sync(&hub).unwrap();
    assert_eq!((total(&a, "n"), total(&b, "n")), (2, 2));
    (hub, a, b, version)
}

#[test]
fn a_restored_version_stays_restored_on_every_device() {
    let (hub, mut a, mut b, version) = two_devices_with_a_version();
    a.repo.restore_version("n", &version, 20).unwrap();
    a.sync(&hub).unwrap();
    b.sync(&hub).unwrap();
    assert_eq!((total(&a, "n"), total(&b, "n")), (1, 1));

    // Editing on goes both ways, as before.
    b.note("n", 1);
    b.sync(&hub).unwrap();
    a.sync(&hub).unwrap();
    assert_eq!((total(&a, "n"), total(&b, "n")), (2, 2));
    assert_eq!((recovered(&a), recovered(&b)), (vec![], vec![]));
}

#[test]
fn unsent_edits_are_kept_apart_from_a_restored_version() {
    let (hub, mut a, mut b, version) = two_devices_with_a_version();
    a.repo.restore_version("n", &version, 20).unwrap();
    a.sync(&hub).unwrap();
    b.note("n", 3);
    b.sync(&hub).unwrap();
    a.sync(&hub).unwrap();
    for d in [&a, &b] {
        assert_eq!((total(d, "n"), recovered(d)), (1, vec![5]));
        assert!(d.repo.outbox().is_empty());
    }
}

#[test]
fn a_restore_keeps_edits_it_had_not_downloaded_as_a_version() {
    let (hub, mut a, mut b, version) = two_devices_with_a_version();
    b.note("n", 3);
    b.sync(&hub).unwrap();
    a.repo.restore_version("n", &version, 20).unwrap();
    a.sync(&hub).unwrap();
    b.sync(&hub).unwrap();
    for d in [&a, &b] {
        assert_eq!(total(d, "n"), 1);
        let kept = d.repo.versions("n");
        let mut kept: Vec<_> = kept.iter().map(|v| total(d, &v.id)).collect();
        kept.sort();
        assert_eq!(kept, [1, 2, 5]);
    }
}

#[test]
fn two_restores_at_once_settle_on_one_and_lose_neither() {
    let (hub, mut a, mut b, version) = two_devices_with_a_version();
    a.repo.restore_version("n", &version, 20).unwrap();
    b.repo.restore_version("n", &version, 21).unwrap();
    b.note("n", 3);
    for _ in 0..2 {
        a.sync(&hub).unwrap();
        b.sync(&hub).unwrap();
    }
    assert_eq!(total(&a, "n"), total(&b, "n"));
    // Either the four strokes won and one was saved, or the other way round.
    let versions = |d: &Device| -> Vec<usize> {
        d.repo
            .versions("n")
            .iter()
            .map(|v| total(d, &v.id))
            .collect()
    };
    let kept = total(&a, "n") == 4 || recovered(&a) == [4];
    assert!(
        kept,
        "{} {:?} {:?}",
        total(&a, "n"),
        recovered(&a),
        versions(&a)
    );
    assert_eq!(recovered(&a), recovered(&b));
}

#[test]
fn a_restore_whose_answer_was_lost_is_not_repeated_over_later_edits() {
    let (hub, mut a, mut b, version) = two_devices_with_a_version();
    a.repo.restore_version("n", &version, 20).unwrap();
    let gh = GitHub::new(hub.clone(), &a.tokens, "o", "r", "main").unwrap();
    // Uploaded, but this device never records it.
    drop(block_on(exchange(&gh, begin(&mut a.repo).unwrap())).unwrap());
    b.sync(&hub).unwrap();
    b.note("n", 3);
    b.sync(&hub).unwrap();
    a.sync(&hub).unwrap();
    assert_eq!((total(&a, "n"), recovered(&a)), (4, vec![]));
}

#[test]
fn a_restore_during_a_sync_still_keeps_the_edits_that_sync_downloaded() {
    let (hub, mut a, mut b, version) = two_devices_with_a_version();
    b.note("n", 3);
    b.sync(&hub).unwrap();
    let gh = GitHub::new(hub.clone(), &a.tokens, "o", "r", "main").unwrap();
    let job = block_on(exchange(&gh, begin(&mut a.repo).unwrap())).unwrap();
    a.repo.restore_version("n", &version, 20).unwrap();
    finish(&mut a.repo, job).unwrap();
    a.sync(&hub).unwrap();
    assert_eq!(total(&a, "n"), 1);
    let kept = a.repo.versions("n");
    assert!(kept.iter().any(|v| total(&a, &v.id) == 5));
}
