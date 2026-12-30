//! Ported from the legacy app's `RepositoryEngine::schedule`/`synchronize`, `NativeRepository` and `github/credentials.ts`.
//! Network and credential work runs on background threads; the UI only ever reads `RepositoryStatus`.

mod auth;
mod http;
pub mod loopback;
mod tokens;

use std::{
    cell::RefCell,
    collections::HashMap,
    future::Future,
    io,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use futures::{
    FutureExt, StreamExt,
    channel::{mpsc, oneshot},
    future::{AbortHandle, abortable},
    select_biased,
};
use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, Task};
pub use myelin_core::repository::remote::{Account, Branch, Repo};
use myelin_core::repository::{
    FsStorage, Repository, RepositoryConfig, SettingKind, Settings, handoff,
    library::Library,
    remote::{
        Error, GitHub, HttpClient, Remote, SyncOutcome, begin, branches, exchange, finish,
        oauth::{self, ClientConfig, CredentialStore, OAuthTokens, now_ms},
        org_repos, orgs, user, user_repos,
    },
};

use crate::writer::{Delta, Queue, Touched, transact};
use auth::Browser;
use http::Http;
pub(crate) use http::install_provider;
pub use http::{fetch_image, images};
use tokens::TokenStore;

const SIGN_IN_REQUIRED: &str =
    "GitHub access expired or was revoked. Sign in again from Settings to resume sync.";
const NOT_CONFIGURED: &str = "GitHub sign-in is not configured in this build.";
const ATTEMPTS: usize = 3;
const INTERVAL: Duration = Duration::from_secs(30);
const DEBOUNCE: Duration = Duration::from_secs(1);
// Quick checks never flash a syncing state.
const SLOW: Duration = Duration::from_secs(1);
const READINESS_RETRY: Duration = Duration::from_secs(30);
const MANUAL_COOLDOWN: Duration = Duration::from_secs(5);

pub type SharedRepository = Arc<Mutex<Repository<FsStorage>>>;

#[derive(Clone, Debug, PartialEq)]
pub struct RepositoryStatus {
    pub config: RepositoryConfig,
    pub initializing: bool,
    /// A sync has been running for over a second.
    pub syncing: bool,
    pub pending_remote_writes: usize,
    /// False when the last sync failed or sign-in is missing.
    pub online: bool,
    /// Unix milliseconds of the last sync that reached the remote, including checks that found nothing to transfer.
    pub last_remote_sync_at: Option<u64>,
    pub last_error: Option<String>,
    /// Bumped whenever a sync changed or removed local nodes.
    pub data_version: u64,
    /// A manual `sync_now` is queued or running.
    pub refresh_pending: bool,
    /// The stored sign-in was looked for and there is none.
    pub needs_sign_in: bool,
}

impl RepositoryStatus {
    fn new(config: RepositoryConfig) -> Self {
        Self {
            config,
            initializing: true,
            syncing: false,
            pending_remote_writes: 0,
            online: true,
            last_remote_sync_at: None,
            last_error: None,
            data_version: 0,
            refresh_pending: false,
            needs_sign_in: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInResult {
    Complete,
    Cancelled,
    Failed(String),
}

pub struct Owners {
    pub user: Account,
    /// Empty when the organization list could not be loaded, as in the legacy app.
    pub orgs: Vec<Account>,
}

type Job = Box<dyn FnOnce(&mut App) + Send>;

/// A repository just opened, with what was read from it off the UI thread.
struct Opened {
    repository: SharedRepository,
    library: Box<Library>,
    settings: Box<Settings>,
}

enum Update {
    Opened(Opened),
    Status(RepositoryStatus),
    Refreshed,
}

enum Msg {
    Job(Job),
    Update(u64, Update),
    /// Keyed by the repository rather than the worker, which a new sign-in replaces.
    Delta {
        repository: SharedRepository,
        delta: Box<Delta>,
        local: bool,
    },
}

pub enum RepoEvent {
    Opened {
        repository: SharedRepository,
        /// Taken by the one subscriber that keeps it.
        library: RefCell<Option<Box<Library>>>,
    },
    Changed(Box<Delta>),
    /// The config now names another repository; `Opened` follows.
    Switched,
}

/// The open repositories by folder, so one never has two instances writing it.
type OpenRepositories = Arc<Mutex<HashMap<PathBuf, Weak<Mutex<Repository<FsStorage>>>>>>;

/// Runs closures on the main thread for background tasks; gpui's platform calls need it.
#[derive(Clone)]
pub struct Main(mpsc::UnboundedSender<Msg>);

impl Main {
    pub async fn run<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut App) -> R + Send + 'static,
    ) -> myelin_core::repository::remote::Result<R> {
        let (tx, rx) = oneshot::channel();
        let job: Job = Box::new(move |cx| drop(tx.send(f(cx))));
        let closed = || Error::Network("The app is shutting down.".into());
        self.0.unbounded_send(Msg::Job(job)).map_err(|_| closed())?;
        rx.await.map_err(|_| closed())
    }
}

#[derive(Clone)]
struct Env {
    http: Http,
    main: Main,
    epoch: u64,
    root: Option<PathBuf>,
    opened: OpenRepositories,
}

enum Wake {
    Edit,
    Manual,
}

struct Worker {
    _task: Task<()>,
    wake: mpsc::Sender<Wake>,
}

struct Reporter {
    main: Main,
    epoch: u64,
    status: RepositoryStatus,
    /// As last sent to the UI.
    settings: Settings,
}

impl Reporter {
    fn send(&self) {
        let _ = self
            .main
            .0
            .unbounded_send(Msg::Update(self.epoch, Update::Status(self.status.clone())));
    }

    fn opened(&mut self, repo: &SharedRepository) {
        let r = repo.lock().unwrap();
        self.settings = r.settings().clone();
        // Sent under the lock, so no later write's delta can overtake it.
        let opened = Opened {
            repository: repo.clone(),
            library: Box::new(Library::new(r.manifest())),
            settings: Box::new(self.settings.clone()),
        };
        let _ = self
            .main
            .0
            .unbounded_send(Msg::Update(self.epoch, Update::Opened(opened)));
    }

    fn refreshed(&self) {
        let _ = self
            .main
            .0
            .unbounded_send(Msg::Update(self.epoch, Update::Refreshed));
    }

    fn stop(&mut self, error: Option<String>) {
        self.status.initializing = false;
        self.status.online = false;
        self.status.last_error = error;
        self.send();
    }
}

fn client_config() -> Option<ClientConfig> {
    let (client_id, client_secret) = (
        ui::env::GITHUB_CLIENT_ID.trim(),
        ui::env::GITHUB_CLIENT_SECRET.trim(),
    );
    (!client_id.is_empty() && !client_secret.is_empty()).then(|| ClientConfig {
        client_id: client_id.into(),
        client_secret: client_secret.into(),
    })
}

fn message(e: &Error) -> String {
    match e {
        Error::Auth => SIGN_IN_REQUIRED.into(),
        e => e.to_string(),
    }
}

fn recovered(
    repo: &Mutex<Repository<FsStorage>>,
) -> myelin_core::repository::remote::Result<std::sync::MutexGuard<'_, Repository<FsStorage>>> {
    let mut repo = repo.lock().unwrap();
    repo.recover()?;
    Ok(repo)
}

async fn sync_once(
    repo: &Mutex<Repository<FsStorage>>,
    remote: &impl Remote,
) -> myelin_core::repository::remote::Result<SyncOutcome> {
    for _ in 0..ATTEMPTS {
        let begun = begin(&mut *recovered(repo)?)?;
        match exchange(remote, begun).await {
            Err(Error::HeadMoved) => continue,
            x => return finish(&mut *recovered(repo)?, x?),
        }
    }
    Err(Error::HeadMoved)
}

/// Whether the sign-in was lost, which ends the session.
async fn cycle(
    env: &Env,
    report: &mut Reporter,
    repo: &SharedRepository,
    remote: &impl Remote,
) -> bool {
    let mut run = Box::pin(sync_once(repo, remote).fuse());
    let mut slow = Box::pin(env.http.sleep(SLOW).fuse());
    let result = select_biased! {
        r = run => r,
        _ = slow => {
            report.status.syncing = true;
            report.send();
            let r = run.await;
            report.status.syncing = false;
            r
        }
    };
    let mut lost = false;
    match result {
        Ok(outcome) => {
            report.status.online = true;
            report.status.last_error = None;
            report.status.last_remote_sync_at = Some(now_ms());
            let changed = outcome.changes.changed;
            let mut ids = outcome.changes.deleted;
            if !changed.is_empty() || !ids.is_empty() {
                report.status.data_version += 1;
            }
            ids.extend_from_slice(&changed);
            let mut repo_now = repo.lock().unwrap();
            let delta = Delta::of(
                &mut repo_now,
                Touched {
                    ids,
                    content: changed,
                },
            );
            let nodes = !delta.upserted.is_empty() || !delta.removed.is_empty();
            if delta.full || nodes || delta.settings != report.settings {
                report.settings = delta.settings.clone();
                let _ = env.main.0.unbounded_send(Msg::Delta {
                    repository: repo.clone(),
                    delta: Box::new(delta),
                    local: false,
                });
            }
        }
        Err(e) => {
            lost = matches!(e, Error::Auth);
            report.status.online = false;
            report.status.last_error = Some(message(&e));
        }
    }
    report.status.pending_remote_writes = repo.lock().unwrap().outbox().len();
    report.send();
    lost
}

/// Shows the library once its first download is in. Until then an empty one would look like lost
/// notes, and settings changed in it would replace the remote's.
fn downloaded(report: &mut Reporter, repo: &SharedRepository, waiting: &mut bool) {
    if !*waiting {
        return;
    }
    if repo.lock().unwrap().sync_state().head_revision.is_some() {
        *waiting = false;
        report.opened(repo);
    } else if let Some(e) = report.status.last_error.take() {
        report.status.last_error = Some(format!(
            "Your notes have to be downloaded from GitHub again: {e}"
        ));
    }
}

async fn session(
    env: &Env,
    report: &mut Reporter,
    repo: &SharedRepository,
    remote: &impl Remote,
    wake: &mut mpsc::Receiver<Wake>,
) -> bool {
    let (has_local, mut waiting) = {
        let r = repo.lock().unwrap();
        let waiting = r.awaits_remote().unwrap_or(false);
        let has_local =
            !r.nodes().is_empty() || r.is_dirty() || r.sync_state().head_revision.is_some();
        (has_local && !waiting, waiting)
    };
    // An empty device downloads before anything is shown; otherwise the first sync runs behind the UI.
    if !has_local && cycle(env, report, repo, remote).await {
        return true;
    }
    downloaded(report, repo, &mut waiting);
    report.status.initializing = false;
    report.send();
    let mut first = has_local;
    loop {
        let wake_kind = if first {
            Some(Wake::Edit)
        } else {
            let mut tick = Box::pin(env.http.sleep(INTERVAL).fuse());
            select_biased! {
                w = wake.next() => match w {
                    Some(w) => Some(w),
                    None => return false,
                },
                _ = tick => None,
            }
        };
        first = false;
        let manual = matches!(wake_kind, Some(Wake::Manual));
        if matches!(wake_kind, Some(Wake::Edit)) {
            env.http.sleep(DEBOUNCE).await;
        }
        let lost = cycle(env, report, repo, remote).await;
        if waiting {
            downloaded(report, repo, &mut waiting);
            report.send();
        }
        if manual {
            report.refreshed();
        }
        if lost {
            return true;
        }
    }
}

async fn work(env: Env, config: RepositoryConfig, mut wake: mpsc::Receiver<Wake>) {
    let mut report = Reporter {
        main: env.main.clone(),
        epoch: env.epoch,
        status: RepositoryStatus::new(config.clone()),
        settings: Settings::default(),
    };
    report.send();
    let Some(data) = env.root.as_ref() else {
        return report.stop(Some("No app data directory is available.".into()));
    };
    let dir = data.join(config.storage_dir());
    let github = matches!(config, RepositoryConfig::GitHub { .. });
    let opened = {
        let mut open = env.opened.lock().unwrap();
        open.retain(|_, r| r.strong_count() > 0);
        match open.get(&dir).and_then(Weak::upgrade) {
            Some(repo) => Ok(repo),
            None => {
                let storage = FsStorage(dir.clone());
                let repo = handoff::adopt(data, &config).and_then(|()| {
                    if github {
                        Repository::open_tracked(storage)
                    } else {
                        Repository::open(storage)
                    }
                });
                repo.map(|r| {
                    let repo = Arc::new(Mutex::new(r));
                    open.insert(dir, Arc::downgrade(&repo));
                    repo
                })
            }
        }
    };
    let repo = match opened {
        Ok(r) => r,
        Err(e) => return report.stop(Some(format!("Could not open the repository: {e}"))),
    };
    let waiting = {
        let r = repo.lock().unwrap();
        report.status.pending_remote_writes = r.outbox().len();
        report.status.last_remote_sync_at = r.sync_state().last_remote_sync_at;
        r.awaits_remote()
    };
    match waiting {
        Ok(true) => {}
        Ok(false) => report.opened(&repo),
        Err(e) => return report.stop(Some(format!("Could not open the repository: {e}"))),
    }
    let RepositoryConfig::GitHub {
        owner,
        repo: name,
        branch,
        credential_id,
    } = config.normalized()
    else {
        report.status.initializing = false;
        return report.send();
    };
    loop {
        let Some(client) = client_config() else {
            return report.stop(Some(NOT_CONFIGURED.into()));
        };
        let store = TokenStore {
            main: env.main.clone(),
            credential_id: credential_id.clone(),
        };
        // Errors here read as not signed in, like the legacy readiness check.
        let credentials = if config.is_complete() {
            store.load().ok().flatten()
        } else {
            None
        };
        let Some(credentials) = credentials else {
            report.status.initializing = false;
            report.status.online = false;
            report.status.needs_sign_in = true;
            report.send();
            env.http.sleep(READINESS_RETRY).await;
            continue;
        };
        let tokens = OAuthTokens::new(env.http.clone(), store, client, now_ms, credentials);
        let remote = match GitHub::new(env.http.clone(), tokens, &owner, &name, &branch) {
            Ok(r) => r,
            Err(e) => return report.stop(Some(e.to_string())),
        };
        report.status.online = true;
        report.status.needs_sign_in = false;
        if !session(&env, &mut report, &repo, &remote, &mut wake).await {
            return;
        }
    }
}

/// `saved` plus what `toolbar` gained over `shown`; a repository's own list is never carried to another.
fn add_colors(
    mut saved: serde_json::Value,
    toolbar: &serde_json::Value,
    shown: &serde_json::Value,
) -> serde_json::Value {
    let Some(lists) = saved.as_object_mut() else {
        return saved;
    };
    for (tool, list) in toolbar.as_object().into_iter().flatten() {
        let old = shown[tool].as_array();
        for color in list.as_array().into_iter().flatten() {
            if old.is_some_and(|old| old.contains(color)) {
                continue;
            }
            let have = lists.entry(tool).or_insert_with(|| serde_json::json!([]));
            if let Some(have) = have.as_array_mut()
                && !have.contains(color)
            {
                have.push(color.clone());
            }
        }
    }
    saved
}

/// Keeps the editor's saved swatches and the repository's `colors` setting in step.
pub fn bind_swatches(editor: &Entity<editor::Editor>, cx: &mut App) {
    cx.set_global(editor::SwatchStore(|colors, cx| {
        global(cx).update(cx, |sync, cx| sync.save_colors(colors.clone(), cx));
    }));
    let load = |editor: &mut editor::Editor,
                sync: Entity<RepositorySync>,
                cx: &mut Context<editor::Editor>| {
        if let Some(colors) = sync.update(cx, |sync, cx| sync.load_colors(cx)) {
            editor.set_swatches(colors, cx);
        }
    };
    // The observer goes with the editor, whose pane may close.
    editor.update(cx, |editor, cx| {
        load(editor, global(cx), cx);
        cx.observe(&global(cx), load).detach();
    });
}

pub struct RepositorySync {
    status: RepositoryStatus,
    root: Option<PathBuf>,
    repository: Option<SharedRepository>,
    /// The open repository's settings as last read or written; no frame has to lock for them.
    settings: Option<Settings>,
    queue: Queue,
    opened: OpenRepositories,
    /// The swatches the toolbar was last given, and what it held when there was nowhere to save it.
    shown_colors: serde_json::Value,
    unsaved_colors: Option<serde_json::Value>,
    main: Main,
    http: Http,
    epoch: u64,
    worker: Option<Worker>,
    sign_in: Option<AbortHandle>,
    last_manual: Option<Instant>,
    _pump: Task<()>,
}

impl EventEmitter<RepoEvent> for RepositorySync {}

struct GlobalSync(Entity<RepositorySync>);

impl Global for GlobalSync {}

pub fn init(config: RepositoryConfig, cx: &mut App) -> Entity<RepositorySync> {
    let sync = cx.new(|cx| RepositorySync::new(config, cx));
    cx.set_global(GlobalSync(sync.clone()));
    sync
}

pub fn global(cx: &App) -> Entity<RepositorySync> {
    cx.global::<GlobalSync>().0.clone()
}

impl RepositorySync {
    fn new(config: RepositoryConfig, cx: &mut Context<Self>) -> Self {
        let (tx, mut rx) = mpsc::unbounded::<Msg>();
        let pump = cx.spawn(async move |this, cx| {
            while let Some(msg) = rx.next().await {
                match msg {
                    Msg::Job(job) => cx.update(|cx| job(cx)),
                    Msg::Delta {
                        repository,
                        delta,
                        local,
                    } => {
                        let applied = this
                            .update(cx, |s, cx| s.apply_delta(&repository, delta, local, cx));
                        if applied.is_err() {
                            return;
                        }
                    }
                    Msg::Update(epoch, update) => {
                        if this.update(cx, |s, cx| s.apply(epoch, update, cx)).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        let config = config.normalized();
        let mut sync = Self {
            status: RepositoryStatus::new(config),
            root: platform_adapter::app_data_dir(),
            repository: None,
            settings: None,
            queue: Queue::default(),
            opened: OpenRepositories::default(),
            shown_colors: Default::default(),
            unsaved_colors: None,
            main: Main(tx),
            http: Http::new(cx.background_executor().clone()),
            epoch: 0,
            worker: None,
            sign_in: None,
            last_manual: None,
            _pump: pump,
        };
        sync.start(cx);
        sync
    }

    fn apply(&mut self, epoch: u64, update: Update, cx: &mut Context<Self>) {
        if epoch != self.epoch {
            return;
        }
        match update {
            Update::Opened(opened) => {
                self.repository = Some(opened.repository.clone());
                self.settings = Some(*opened.settings);
                cx.emit(RepoEvent::Opened {
                    repository: opened.repository,
                    library: RefCell::new(Some(opened.library)),
                });
            }
            Update::Status(s) => {
                self.status = RepositoryStatus {
                    refresh_pending: self.status.refresh_pending,
                    ..s
                }
            }
            Update::Refreshed => self.status.refresh_pending = false,
        }
        cx.notify();
    }

    fn apply_delta(
        &mut self,
        repository: &SharedRepository,
        delta: Box<Delta>,
        local: bool,
        cx: &mut Context<Self>,
    ) {
        if !self
            .repository
            .as_ref()
            .is_some_and(|r| Arc::ptr_eq(r, repository))
        {
            return;
        }
        if self.settings.as_ref() != Some(&delta.settings)
            || self.status.pending_remote_writes != delta.pending
        {
            self.settings = Some(delta.settings.clone());
            self.status.pending_remote_writes = delta.pending;
            cx.notify();
        }
        cx.emit(RepoEvent::Changed(delta));
        if local {
            self.wake();
        }
    }

    fn wake(&mut self) {
        // A full channel already holds a pending wake.
        if let Some(w) = &mut self.worker {
            let _ = w.wake.try_send(Wake::Edit);
        }
    }

    /// Runs `job` off the UI thread, after every job queued before it. It runs even if the result is dropped.
    pub fn run<T: Send + 'static>(
        &self,
        cx: &App,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> oneshot::Receiver<T> {
        let (tx, rx) = oneshot::channel();
        if self.queue.push(move || drop(tx.send(job()))) {
            let queue = self.queue.clone();
            cx.background_executor()
                .spawn(async move { queue.drain() })
                .detach();
        }
        rx
    }

    /// Queues an edit of `repository`, which need not be the open one, and reports what it changed.
    pub fn write<T: Send + 'static>(
        &self,
        cx: &App,
        repository: SharedRepository,
        edit: impl FnOnce(&mut Repository<FsStorage>) -> io::Result<(T, Touched)> + Send + 'static,
    ) -> oneshot::Receiver<io::Result<T>> {
        let main = self.main.clone();
        self.run(cx, move || {
            transact(&repository, edit, |delta| {
                let _ = main.0.unbounded_send(Msg::Delta {
                    repository: repository.clone(),
                    delta: Box::new(delta),
                    local: true,
                });
            })
        })
    }

    /// Finishes every queued job on this thread; only for quitting and backgrounding.
    pub fn drain(&self) {
        self.queue.drain();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.epoch += 1;
        self.status = RepositoryStatus::new(self.status.config.clone());
        let env = Env {
            http: self.http.clone(),
            main: self.main.clone(),
            epoch: self.epoch,
            root: self.root.clone(),
            opened: self.opened.clone(),
        };
        let (tx, rx) = mpsc::channel(1);
        let task = cx
            .background_executor()
            .spawn(work(env, self.status.config.clone(), rx));
        self.worker = Some(Worker {
            _task: task,
            wake: tx,
        });
        cx.notify();
    }

    pub fn status(&self) -> &RepositoryStatus {
        &self.status
    }

    /// The open repository's settings.
    pub fn settings(&self) -> Option<&Settings> {
        self.settings.as_ref()
    }

    /// The local repository, once opened. Lock it only off the UI thread, and edit it through `write`.
    pub fn repository(&self) -> Option<&SharedRepository> {
        self.repository.as_ref()
    }

    /// Switching to a different repository restarts the worker; an equal config is ignored.
    pub fn set_config(&mut self, config: RepositoryConfig, cx: &mut Context<Self>) {
        let config = config.normalized();
        if config == self.status.config {
            return;
        }
        self.status.config = config;
        self.repository = None;
        self.settings = None;
        cx.emit(RepoEvent::Switched);
        self.start(cx);
    }

    /// The repository's swatches, with any added before it opened saved into them.
    fn load_colors(&mut self, cx: &mut Context<Self>) -> Option<serde_json::Value> {
        let mut colors = self.settings.as_ref()?.colors.clone();
        if let Some(unsaved) = self.unsaved_colors.take() {
            let merged = add_colors(colors.clone(), &unsaved, &self.shown_colors);
            if merged != colors {
                colors = merged.clone();
                self.set_setting(SettingKind::Colors, merged, cx);
            }
        }
        self.shown_colors = colors.clone();
        Some(colors)
    }

    fn save_colors(&mut self, colors: serde_json::Value, cx: &mut Context<Self>) {
        if self.repository.is_none() {
            self.unsaved_colors = Some(colors);
            return;
        }
        self.set_setting(SettingKind::Colors, colors, cx);
    }

    /// Stores a repository setting; does nothing before the repository opens.
    pub fn set_setting(
        &mut self,
        kind: SettingKind,
        value: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let (Some(repo), Some(settings)) = (self.repository.clone(), &mut self.settings) else {
            return;
        };
        // Shown at once; the write's delta restores what is stored if it fails.
        settings.set(kind, value.clone());
        cx.notify();
        let saved = self.write(cx, repo, move |r| {
            r.set_setting(kind, value)?;
            Ok(((), Touched::default()))
        });
        cx.spawn(async move |this, cx| {
            let Ok(Err(e)) = saved.await else { return };
            this.update(cx, |s, cx| {
                s.status.last_error = Some(format!("Could not save settings: {e}"));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Runs a sync now, at most once per five seconds and coalescing repeats, like the legacy refresh.
    pub fn sync_now(&mut self, cx: &mut Context<Self>) {
        let github = matches!(self.status.config, RepositoryConfig::GitHub { .. });
        if !github || self.status.initializing || self.status.refresh_pending {
            return;
        }
        self.status.refresh_pending = true;
        cx.notify();
        let wait = self.last_manual.map_or(Duration::ZERO, |t| {
            MANUAL_COOLDOWN.saturating_sub(t.elapsed())
        });
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |s, cx| {
                s.last_manual = Some(Instant::now());
                let queued = s.epoch == epoch
                    && s.worker
                        .as_mut()
                        .is_some_and(|w| w.wake.try_send(Wake::Manual).is_ok());
                if !queued {
                    s.status.refresh_pending = false;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Whether this build carries GitHub OAuth client credentials.
    pub fn auth_available(&self) -> bool {
        client_config().is_some()
    }

    fn credential_id(&self) -> String {
        self.status
            .config
            .credential_id()
            .unwrap_or_else(|| "default".into())
    }

    fn token_store(&self) -> TokenStore {
        TokenStore {
            main: self.main.clone(),
            credential_id: self.credential_id(),
        }
    }

    pub fn token_present(&self, cx: &App) -> Task<bool> {
        let store = self.token_store();
        cx.background_executor()
            .spawn(async move { store.load().ok().flatten().is_some() })
    }

    /// Opens the browser and waits for the redirect. Completing it stores the credentials and restarts sync.
    pub fn sign_in(&mut self, cx: &mut Context<Self>) -> Task<SignInResult> {
        self.cancel_sign_in(cx);
        let Some(client) = client_config() else {
            return Task::ready(SignInResult::Failed(NOT_CONFIGURED.into()));
        };
        let title = ui::t!(
            cx,
            settings.repository.auth.browserCallback.title,
            provider = "GitHub"
        )
        .to_string();
        let page_message =
            ui::t!(cx, settings.repository.auth.browserCallback.message).to_string();
        let (main, http, store) = (self.main.clone(), self.http.clone(), self.token_store());
        let executor = cx.background_executor().clone();
        let (flow, abort) = abortable(async move {
            let browser = Browser::start(main, executor, &title, &page_message)?;
            let mut random =
                |b: &mut [u8]| getrandom::fill(b).expect("the OS random source is available");
            let credentials =
                oauth::sign_in(&http, &browser, &client, &mut random, now_ms()).await?;
            store.save(&credentials)
        });
        self.sign_in = Some(abort);
        let flow = cx.background_executor().spawn(flow);
        cx.spawn(async move |this, cx| {
            let result = match flow.await {
                Err(_) => SignInResult::Cancelled,
                Ok(Ok(())) => SignInResult::Complete,
                Ok(Err(e)) => SignInResult::Failed(e.to_string()),
            };
            this.update(cx, |s, cx| {
                s.sign_in = None;
                if result == SignInResult::Complete {
                    s.start(cx);
                }
            })
            .ok();
            result
        })
    }

    pub fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        if let Some(abort) = self.sign_in.take() {
            abort.abort();
            #[cfg(target_os = "ios")]
            cx.background_executor().spawn(auth::cancel()).detach();
        }
        let _ = cx;
    }

    /// Forgets the credentials and stops syncing until the next sign-in.
    pub fn sign_out(&mut self, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let store = self.token_store();
        let cleared = cx.background_executor().spawn(async move { store.clear() });
        cx.spawn(async move |this, cx| {
            let result = cleared.await.map_err(|e| e.to_string());
            this.update(cx, |s, cx| s.start(cx)).ok();
            result
        })
    }

    // Builds its own token provider from the stored credentials; concurrent refreshes reconcile through the credential store.
    fn api<
        T: Send + 'static,
        F: Future<Output = myelin_core::repository::remote::Result<T>> + Send,
    >(
        &self,
        cx: &App,
        call: impl FnOnce(Http, OAuthTokens<Http, TokenStore>) -> F + Send + 'static,
    ) -> Task<Result<T, String>> {
        let (http, store) = (self.http.clone(), self.token_store());
        let client = client_config();
        cx.background_executor().spawn(async move {
            let run = async {
                let credentials = store.load()?.ok_or(Error::Auth)?;
                let client = client.ok_or_else(|| Error::Invalid(NOT_CONFIGURED.into()))?;
                call(
                    http.clone(),
                    OAuthTokens::new(http, store, client, now_ms, credentials),
                )
                .await
            };
            run.await.map_err(|e| message(&e))
        })
    }

    pub fn owners(&self, cx: &App) -> Task<Result<Owners, String>> {
        self.api(cx, |http, tokens| async move {
            let (me, orgs) =
                futures::future::join(user(&http, &tokens), orgs(&http, &tokens)).await;
            Ok(Owners {
                user: me?,
                orgs: orgs.unwrap_or_default(),
            })
        })
    }

    /// The signed-in user's own repositories, most recently pushed first.
    pub fn user_repos(&self, cx: &App) -> Task<Result<Vec<Repo>, String>> {
        self.api(cx, |http, tokens| async move {
            user_repos(&http, &tokens).await
        })
    }

    pub fn org_repos(&self, org: &str, cx: &App) -> Task<Result<Vec<Repo>, String>> {
        let org = org.to_owned();
        self.api(cx, move |http, tokens| async move {
            org_repos(&http, &tokens, &org).await
        })
    }

    pub fn branches(
        &self,
        owner: &str,
        repo: &str,
        cx: &App,
    ) -> Task<Result<Vec<Branch>, String>> {
        let (owner, repo) = (owner.to_owned(), repo.to_owned());
        self.api(cx, move |http, tokens| async move {
            branches(&http, &tokens, &owner, &repo).await
        })
    }
}

#[cfg(target_os = "android")]
pub use auth::deep_link;

#[cfg(test)]
mod tests {
    use std::{
        collections::HashSet,
        sync::atomic::{AtomicBool, Ordering},
    };

    use myelin_core::repository::{
        SyncState,
        manifest::Manifest,
        remote::Result,
        sync::{Plan, Snapshot},
    };

    use super::*;

    const RECORD: &str = r#"{"version":1,"links":[],"node":{"id":"folder","name":"Folder","type":"folder","parentId":null,"tags":[],"createdAt":1,"modifiedAt":1}}"#;

    struct Cloud(Arc<AtomicBool>);

    impl Remote for Cloud {
        async fn head(&self) -> Result<String> {
            match self.0.load(Ordering::Relaxed) {
                true => Ok("head".into()),
                false => Err(Error::Network("offline".into())),
            }
        }

        async fn download_snapshot(
            &self,
            _: &SyncState,
            _: &HashSet<String>,
            _: &HashMap<String, Vec<u8>>,
        ) -> Result<Snapshot> {
            let mut settings = serde_json::to_value(Settings::default()).unwrap();
            settings["version"] = 1.into();
            let records = HashMap::from([
                ("files/folder.meta.json".to_owned(), RECORD.into()),
                ("repository.json".to_owned(), settings.to_string().into()),
            ]);
            Ok(Snapshot {
                manifest: Manifest::from_records(&records).0,
                records,
                marker: true,
                files: HashMap::new(),
                sync: SyncState {
                    head_revision: Some("head".into()),
                    ..SyncState::default()
                },
                corrupt: Vec::new(),
            })
        }

        async fn upload(&self, _: &Plan, _: &str) -> Result<SyncState> {
            Ok(SyncState {
                head_revision: Some("head".into()),
                ..SyncState::default()
            })
        }
    }

    #[test]
    fn a_replaced_copy_is_shown_only_once_it_is_downloaded() {
        let dir = std::env::temp_dir().join(format!("myelin-session-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".handoff.json"),
            r#"{"version":1,"fromRemote":true}"#,
        )
        .unwrap();
        let repo = Repository::open_tracked(FsStorage(dir.clone())).unwrap();
        assert!(repo.awaits_remote().unwrap());

        let cx = gpui::TestAppContext::single();
        let (tx, mut messages) = mpsc::unbounded();
        let env = Env {
            http: Http::new(cx.executor()),
            main: Main(tx),
            epoch: 1,
            root: None,
            opened: OpenRepositories::default(),
        };
        let mut report = Reporter {
            main: env.main.clone(),
            epoch: 1,
            status: RepositoryStatus::new(RepositoryConfig::Local),
            settings: Settings::default(),
        };
        let online = Arc::new(AtomicBool::new(false));
        let remote = Cloud(online.clone());
        let (_wake, mut woken) = mpsc::channel(1);
        let repo = Arc::new(Mutex::new(repo));
        let _session = cx
            .executor()
            .spawn(async move { session(&env, &mut report, &repo, &remote, &mut woken).await });
        let mut drain = || {
            cx.executor().run_until_parked();
            let (mut nodes, mut status) = (None, None);
            while let Ok(message) = messages.try_recv() {
                match message {
                    Msg::Update(_, Update::Opened(o)) => nodes = Some(o.library.is_empty()),
                    Msg::Update(_, Update::Status(s)) => status = Some(s),
                    _ => {}
                }
            }
            (nodes, status.unwrap())
        };

        let (empty, status) = drain();
        assert_eq!(empty, None);
        assert!(!status.initializing);
        assert!(
            status
                .last_error
                .unwrap()
                .contains("downloaded from GitHub")
        );

        online.store(true, Ordering::Relaxed);
        cx.executor().advance_clock(INTERVAL);
        let (empty, status) = drain();
        assert_eq!((empty, status.last_error), (Some(false), None));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
