use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Context, Div, Entity, FontWeight, Hsla,
    IntoElement, Pixels, Render, Role, SharedString, StyledImage as _, Subscription, Task,
    Transformation, Window, anchored, deferred, div, point, prelude::*, px, radians, relative,
};
use myelin_core::repository::{RepositoryConfig, remote::oauth::now_ms};
use ui::{Layout, Theme, icon, icons, theme::Look};

use crate::{
    prefs::Prefs,
    sync::{Account, Branch, Repo, RepositoryStatus, RepositorySync, SignInResult},
};

pub const REPOSITORY_CONFIG: &str = "repository-config";

const PROVIDER: &str = "GitHub";

/// The stored config, or Local when it is missing or unparsable.
pub fn load_config(prefs: &Prefs) -> RepositoryConfig {
    prefs
        .get::<RepositoryConfig>(REPOSITORY_CONFIG)
        .map(|c| c.normalized())
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncState {
    SetupRequired,
    Loading,
    Syncing,
    Pending,
    Issue,
    Synced,
}

pub fn sync_state(ready: bool, s: &RepositoryStatus) -> SyncState {
    if !ready {
        SyncState::SetupRequired
    } else if s.initializing {
        SyncState::Loading
    } else if s.syncing {
        SyncState::Syncing
    } else if s.pending_remote_writes > 0 {
        SyncState::Pending
    } else if !s.online || s.last_error.is_some() {
        SyncState::Issue
    } else {
        SyncState::Synced
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ago {
    Now,
    Minutes(u64),
    Hours(u64),
    Days(u64),
    Weeks(u64),
    Months(u64),
    Years(u64),
}

type Unit = (u64, fn(u64) -> Ago);
const UNITS: [Unit; 6] = [
    (31_536_000, Ago::Years),
    (2_592_000, Ago::Months),
    (604_800, Ago::Weeks),
    (86_400, Ago::Days),
    (3_600, Ago::Hours),
    (60, Ago::Minutes),
];

/// Tauri's `formatRelativeTime` thresholds, including `Math.round` taking a half toward the future.
// ponytail: a time in the future reads "now" where Intl would say "in 2 minutes"; only clock skew gets there.
pub fn ago(then_ms: u64, now_ms: u64) -> Ago {
    let secs = ((then_ms as f64 - now_ms as f64) / 1000. + 0.5).floor();
    if secs >= 0. {
        return Ago::Now;
    }
    let abs = (-secs) as u64;
    UNITS
        .iter()
        .find(|(s, _)| abs >= *s)
        .map_or(Ago::Now, |(s, unit)| unit((2 * abs + s - 1) / (2 * s)))
}

/// Tauri's `getRelativeTimeUpdateInterval`.
pub fn refresh_interval(then_ms: u64, now_ms: u64) -> Duration {
    match then_ms.abs_diff(now_ms) {
        0..60_000 => Duration::from_secs(10),
        60_000..3_600_000 => Duration::from_secs(60),
        3_600_000..86_400_000 => Duration::from_secs(300),
        _ => Duration::from_secs(3_600),
    }
}

pub(crate) fn time_ago(cx: &App, then_ms: u64) -> SharedString {
    match ago(then_ms, now_ms()) {
        Ago::Now => ui::t!(cx, common.relativeTime.now),
        Ago::Minutes(n) => ui::t!(cx, common.relativeTime.minute, count = n),
        Ago::Hours(n) => ui::t!(cx, common.relativeTime.hour, count = n),
        Ago::Days(1) => ui::t!(cx, common.relativeTime.yesterday),
        Ago::Days(2) => ui::t!(cx, common.relativeTime.twoDaysAgo),
        Ago::Days(n) => ui::t!(cx, common.relativeTime.day, count = n),
        Ago::Weeks(1) => ui::t!(cx, common.relativeTime.lastWeek),
        Ago::Weeks(n) => ui::t!(cx, common.relativeTime.week, count = n),
        Ago::Months(1) => ui::t!(cx, common.relativeTime.lastMonth),
        Ago::Months(n) => ui::t!(cx, common.relativeTime.month, count = n),
        Ago::Years(1) => ui::t!(cx, common.relativeTime.lastYear),
        Ago::Years(n) => ui::t!(cx, common.relativeTime.year, count = n),
    }
}

/// `time_ago` for a card, which has room for a few characters only.
pub(crate) fn time_ago_short(cx: &App, then_ms: u64) -> SharedString {
    match ago(then_ms, now_ms()) {
        Ago::Minutes(n) => ui::t!(cx, common.relativeTimeShort.minute, count = n),
        Ago::Hours(n) => ui::t!(cx, common.relativeTimeShort.hour, count = n),
        Ago::Days(n) if n > 2 => ui::t!(cx, common.relativeTimeShort.day, count = n),
        Ago::Weeks(n) if n > 1 => ui::t!(cx, common.relativeTimeShort.week, count = n),
        Ago::Months(n) if n > 1 => ui::t!(cx, common.relativeTimeShort.month, count = n),
        Ago::Years(n) if n > 1 => ui::t!(cx, common.relativeTimeShort.year, count = n),
        _ => time_ago(cx, then_ms),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Owner,
    Repo,
    Branch,
}

impl Field {
    fn id(self) -> &'static str {
        match self {
            Field::Owner => "settings-sync-owner",
            Field::Repo => "settings-sync-repo",
            Field::Branch => "settings-sync-branch",
        }
    }
}

#[derive(Clone)]
struct Remote {
    owner: String,
    repo: String,
    branch: String,
    credential_id: String,
}

enum Mark {
    Icon(&'static str),
    Spin,
    Dot,
}

pub struct RepositoryView {
    sync: Entity<RepositorySync>,
    token_present: bool,
    checking: bool,
    awaiting: bool,
    auth_error: Option<SharedString>,
    user: Option<Account>,
    orgs: Vec<Account>,
    repos: Vec<Repo>,
    branches: Vec<Branch>,
    owners_loading: bool,
    repos_loading: bool,
    branches_loading: bool,
    selector_error: Option<SharedString>,
    open: Option<Field>,
    // What each fetch last ran for, so it reruns only when its inputs change.
    auth_key: Option<String>,
    owners_key: Option<String>,
    repos_key: Option<String>,
    branches_key: Option<String>,
    // Dropping a task abandons its request.
    token_task: Option<Task<()>>,
    sign_in_task: Option<Task<()>>,
    owners_task: Option<Task<()>>,
    repos_task: Option<Task<()>>,
    branches_task: Option<Task<()>>,
    _tick: Task<()>,
    _sub: Subscription,
}

impl RepositoryView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let sync = crate::sync::global(cx);
        let _sub = cx.observe(&sync, |this, _, cx| {
            this.effects(cx);
            cx.notify();
        });
        let _tick = cx.spawn(async move |this, cx| {
            loop {
                let Ok(wait) = this.update(cx, |this, cx| {
                    this.sync
                        .read(cx)
                        .status()
                        .last_remote_sync_at
                        .map_or(Duration::from_secs(60), |at| refresh_interval(at, now_ms()))
                }) else {
                    return;
                };
                cx.background_executor().timer(wait).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        let mut view = Self {
            sync,
            token_present: false,
            checking: false,
            awaiting: false,
            auth_error: None,
            user: None,
            orgs: Vec::new(),
            repos: Vec::new(),
            branches: Vec::new(),
            owners_loading: false,
            repos_loading: false,
            branches_loading: false,
            selector_error: None,
            open: None,
            auth_key: None,
            owners_key: None,
            repos_key: None,
            branches_key: None,
            token_task: None,
            sign_in_task: None,
            owners_task: None,
            repos_task: None,
            branches_task: None,
            _tick,
            _sub,
        };
        view.effects(cx);
        view
    }

    fn remote(&self, cx: &App) -> Option<Remote> {
        match &self.sync.read(cx).status().config {
            RepositoryConfig::GitHub {
                owner,
                repo,
                branch,
                credential_id,
            } => Some(Remote {
                owner: owner.clone(),
                repo: repo.clone(),
                branch: branch.clone(),
                credential_id: credential_id.clone(),
            }),
            RepositoryConfig::Local | RepositoryConfig::Unsupported => None,
        }
    }

    fn apply(&mut self, config: RepositoryConfig, cx: &mut Context<Self>) {
        let config = config.normalized();
        cx.global_mut::<Prefs>().set(REPOSITORY_CONFIG, &config);
        self.sync.update(cx, |s, cx| s.set_config(config, cx));
    }

    fn pick_kind(&mut self, github: bool, cx: &mut Context<Self>) {
        let current = &self.sync.read(cx).status().config;
        if github == self.remote(cx).is_some() && *current != RepositoryConfig::Unsupported {
            return;
        }
        let config = if github {
            RepositoryConfig::GitHub {
                owner: String::new(),
                repo: String::new(),
                branch: "main".into(),
                credential_id: "default".into(),
            }
        } else {
            RepositoryConfig::Local
        };
        self.apply(config, cx);
    }

    fn open_menu(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        self.open = Some(field);
        // Keys go to the menu: the current choice when the list has one, else the menu itself.
        let current = self.remote(cx).map(|r| match field {
            Field::Owner => r.owner,
            Field::Repo => r.repo,
            Field::Branch => r.branch,
        });
        let target = self
            .menu_entries(field)
            .into_iter()
            .find(|(_, name)| Some(name) == current.as_ref())
            .map(|(id, _)| id)
            .unwrap_or_else(|| format!("{}-menu", field.id()));
        ui::focus(&SharedString::from(target).into(), window, cx);
        cx.notify();
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = self.open.take() {
            ui::focus(&field.id().into(), window, cx);
        }
        cx.notify();
    }

    // The ids and labels of the open list's choices, in order.
    fn menu_entries(&self, field: Field) -> Vec<(String, String)> {
        let names: Vec<&str> = match field {
            Field::Owner => self
                .user
                .iter()
                .chain(&self.orgs)
                .map(|a| a.login.as_str())
                .collect(),
            Field::Repo => self.repos.iter().map(|p| p.name.as_str()).collect(),
            Field::Branch => self.branches.iter().map(|b| b.name.as_str()).collect(),
        };
        names
            .into_iter()
            .map(|n| (format!("{}-{n}", field.id()), n.to_owned()))
            .collect()
    }

    fn pick(&mut self, field: Field, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(window, cx);
        let Some(r) = self.remote(cx) else { return };
        let config = |owner: &str, repo: &str, branch: &str| RepositoryConfig::GitHub {
            owner: owner.into(),
            repo: repo.into(),
            branch: branch.into(),
            credential_id: r.credential_id.clone(),
        };
        let next = match field {
            Field::Owner if value != r.owner => config(value, "", "main"),
            Field::Repo if value != r.repo => {
                let default = self
                    .repos
                    .iter()
                    .find(|p| p.name == value)
                    .map(|p| p.default_branch.as_str())
                    .filter(|b| !b.is_empty());
                config(
                    &r.owner,
                    value,
                    default.unwrap_or(if r.branch.is_empty() {
                        "main"
                    } else {
                        &r.branch
                    }),
                )
            }
            Field::Branch if value != r.branch => config(&r.owner, &r.repo, value),
            _ => return,
        };
        self.apply(next, cx);
        cx.notify();
    }

    // The effects of the legacy `useRemoteAuth` and `useGitHubSelectors` hooks.
    fn effects(&mut self, cx: &mut Context<Self>) {
        let remote = self.remote(cx);
        let auth_key = remote
            .as_ref()
            .filter(|_| self.sync.read(cx).auth_available())
            .map(|r| r.credential_id.clone());
        if auth_key != self.auth_key {
            self.auth_key = auth_key;
            self.check_token(cx);
        }
        let active = self.token_present.then_some(remote.as_ref()).flatten();
        let owners_key = active.map(|r| r.credential_id.clone());
        if owners_key != self.owners_key {
            self.owners_key = owners_key;
            self.load_owners(cx);
        }
        let owner = active.map(|r| r.owner.trim()).unwrap_or_default();
        let repos_key = active
            .zip(self.user.as_ref())
            .filter(|_| !owner.is_empty())
            .map(|(r, u)| format!("{}\0{owner}\0{}", r.credential_id, u.login));
        if repos_key != self.repos_key {
            self.repos_key = repos_key;
            self.load_repos(cx);
        }
        let branches_key = active
            .filter(|r| !owner.is_empty() && !r.repo.trim().is_empty())
            .map(|r| format!("{}\0{owner}\0{}", r.credential_id, r.repo.trim()));
        if branches_key != self.branches_key {
            self.branches_key = branches_key;
            self.load_branches(cx);
        }
        if let (Some(r), Some(user)) = (&remote, &self.user)
            && r.owner.trim().is_empty()
        {
            let config = RepositoryConfig::GitHub {
                owner: user.login.clone(),
                repo: r.repo.clone(),
                branch: r.branch.clone(),
                credential_id: r.credential_id.clone(),
            };
            self.apply(config, cx);
        }
    }

    fn check_token(&mut self, cx: &mut Context<Self>) {
        if self.auth_key.is_none() {
            self.token_present = false;
            self.checking = false;
            self.token_task = None;
            return;
        }
        self.checking = true;
        let present = self.sync.read(cx).token_present(cx);
        self.token_task = Some(cx.spawn(async move |this, cx| {
            let present = present.await;
            this.update(cx, |this, cx| {
                this.token_present = present;
                this.checking = false;
                if present {
                    this.auth_error = None;
                }
                this.effects(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn fail(&mut self, e: String, fallback: SharedString) {
        self.selector_error = Some(if e.is_empty() { fallback } else { e.into() });
    }

    fn load_owners(&mut self, cx: &mut Context<Self>) {
        self.selector_error = None;
        if self.owners_key.is_none() {
            (self.user, self.orgs, self.owners_loading, self.owners_task) =
                (None, Vec::new(), false, None);
            return;
        }
        self.owners_loading = true;
        let owners = self.sync.read(cx).owners(cx);
        self.owners_task = Some(cx.spawn(async move |this, cx| {
            let owners = owners.await;
            this.update(cx, |this, cx| {
                this.owners_loading = false;
                match owners {
                    Ok(o) => (this.user, this.orgs) = (Some(o.user), o.orgs),
                    Err(e) => this.fail(e, ui::t!(cx, settings.repository.fields.owner.error)),
                }
                this.effects(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn load_repos(&mut self, cx: &mut Context<Self>) {
        let (Some(r), Some(user)) = (
            self.remote(cx).filter(|_| self.repos_key.is_some()),
            self.user.clone(),
        ) else {
            (self.repos, self.repos_loading, self.repos_task) = (Vec::new(), false, None);
            return;
        };
        self.selector_error = None;
        self.repos_loading = true;
        let owner = r.owner.trim().to_owned();
        let list = if owner == user.login {
            self.sync.read(cx).user_repos(cx)
        } else {
            self.sync.read(cx).org_repos(&owner, cx)
        };
        self.repos_task = Some(cx.spawn(async move |this, cx| {
            let list = list.await;
            this.update(cx, |this, cx| {
                this.repos_loading = false;
                match list {
                    Ok(list) => this.repos = list,
                    Err(e) => this.fail(e, ui::t!(cx, settings.repository.fields.repo.error)),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn load_branches(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.remote(cx).filter(|_| self.branches_key.is_some()) else {
            (self.branches, self.branches_loading, self.branches_task) =
                (Vec::new(), false, None);
            return;
        };
        self.selector_error = None;
        self.branches_loading = true;
        let list = self
            .sync
            .read(cx)
            .branches(r.owner.trim(), r.repo.trim(), cx);
        self.branches_task = Some(cx.spawn(async move |this, cx| {
            let list = list.await;
            this.update(cx, |this, cx| {
                this.branches_loading = false;
                match list {
                    Ok(list) => this.branches = list,
                    Err(e) => this.fail(e, ui::t!(cx, settings.repository.fields.branch.error)),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        self.auth_error = None;
        self.awaiting = true;
        let result = self.sync.update(cx, |s, cx| s.sign_in(cx));
        self.sign_in_task = Some(cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                match result {
                    SignInResult::Complete => {
                        (this.token_present, this.auth_error) = (true, None)
                    }
                    SignInResult::Failed(e) => this.auth_error = Some(e.into()),
                    SignInResult::Cancelled => return,
                }
                this.awaiting = false;
                this.effects(cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(crate) fn sign_in_abandoned(&mut self, cx: &mut Context<Self>) {
        if self.awaiting {
            self.cancel_sign_in(cx);
        }
    }

    fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        self.awaiting = false;
        self.sign_in_task = None;
        self.sync.update(cx, |s, cx| s.cancel_sign_in(cx));
        cx.notify();
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        let done = self.sync.update(cx, |s, cx| s.sign_out(cx));
        self.sign_in_task = Some(cx.spawn(async move |this, cx| {
            let done = done.await;
            this.update(cx, |this, cx| {
                match done {
                    Ok(()) => (this.token_present, this.auth_error) = (false, None),
                    Err(e) => this.auth_error = Some(e.into()),
                }
                this.effects(cx);
                cx.notify();
            })
            .ok();
        }));
    }
}

fn glyph(th: &Theme, g: &'static str) -> AnyElement {
    icon(g, px(16.), th.tokens.palette.muted).into_any_element()
}

fn placeholder_avatar(bg: Hsla, fg: Hsla, g: &'static str) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded_full()
        .bg(bg)
        .child(icon(g, px(12.), fg))
        .into_any_element()
}

// Asks GitHub for 2x the shown size so retina stays sharp while the decoded image stays small.
fn avatar(th: &Theme, url: Option<&str>, fallback: &'static str) -> AnyElement {
    let (bg, fg) = (th.tokens.palette.hover, th.tokens.palette.muted);
    let Some(url) = url else {
        return placeholder_avatar(bg, fg, fallback);
    };
    let url = format!("{url}{}s=40", if url.contains('?') { '&' } else { '?' });
    gpui::img(url)
        .size(px(20.))
        .flex_none()
        .rounded_full()
        .object_fit(gpui::ObjectFit::Cover)
        .with_loading(move || placeholder_avatar(bg, fg, fallback))
        .with_fallback(move || placeholder_avatar(bg, fg, fallback))
        .into_any_element()
}

pub(crate) fn spinner(
    id: &'static str,
    size: Pixels,
    color: Hsla,
    reduce_motion: bool,
) -> AnyElement {
    let glyph = icon(icons::LOADER, size, color);
    if reduce_motion {
        return glyph.into_any_element();
    }
    glyph
        .with_animation(
            id,
            Animation::new(Duration::from_secs(1)).repeat(),
            |g, t| {
                g.with_transformation(Transformation::rotate(radians(
                    t * std::f32::consts::TAU,
                )))
            },
        )
        .into_any_element()
}

fn badge(
    th: &Theme,
    look: &Look,
    mark: Mark,
    text: impl Into<SharedString>,
    reduce_motion: bool,
) -> Div {
    let color = look.text.color;
    let mark = match mark {
        Mark::Icon(g) => icon(g, px(12.), color).into_any_element(),
        Mark::Dot => div()
            .size(px(6.))
            .rounded_full()
            .bg(color)
            .into_any_element(),
        Mark::Spin => spinner("settings-sync-spin", px(12.), color, reduce_motion),
    };
    th.look(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(22.))
            .px(px(8.))
            .rounded(px(6.)),
        look,
    )
    .child(mark)
    .child(text.into())
}

fn note(th: &Theme, text: SharedString) -> Div {
    let p = &th.tokens.palette;
    th.text(
        div()
            .px(px(14.))
            .py(px(10.))
            .rounded(px(8.))
            .bg(p.destructive_soft)
            .line_height(relative(1.5)),
        &th.recipes.text.muted,
    )
    .text_color(p.destructive_text)
    .child(text)
}

fn action(
    th: &Theme,
    id: &'static str,
    label: SharedString,
    glyph: &'static str,
    disabled: bool,
) -> gpui::Stateful<Div> {
    let b = ui::button_with_icon(id, label, Some(glyph), false, th);
    if disabled {
        b.aria_disabled(true)
            .tab_stop(false)
            .opacity(0.4)
            .cursor_default()
    } else {
        b
    }
}

impl RepositoryView {
    #[allow(clippy::too_many_arguments)]
    fn kind_card(
        &self,
        th: &Theme,
        id: &'static str,
        glyph: &'static str,
        label: SharedString,
        description: SharedString,
        selected: bool,
        github: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = &th.tokens.palette;
        let node = selected.then(|| ui::controls::node(th));
        let ids: std::rc::Rc<[gpui::ElementId]> =
            ["settings-sync-kind-local", "settings-sync-kind-github"]
                .map(gpui::ElementId::from)
                .into();
        let (this, i) = (cx.entity(), usize::from(github));
        let on_select: ui::OnSelect =
            std::rc::Rc::new(move |i, _, cx| this.update(cx, |t, cx| t.pick_kind(i == 1, cx)));
        // The border is always there so selecting never shifts the layout.
        let card = Theme::surface(
            ui::radio(
                ui::named(div(), Role::RadioButton, id, label.clone()),
                &ids,
                i,
                if selected { i } else { 1 - i },
                th,
                cx,
                on_select,
            ),
            &th.recipes.card,
        );
        Theme::fade(card, &th.tokens.motion.snappy)
            .aria_selected(selected)
            .border_2()
            .border_color(if selected {
                p.deep
            } else {
                gpui::transparent_black()
            })
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(14.))
            .cursor_pointer()
            .hover_style(|s| s.translate(point(px(0.), px(-1.))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(icon(glyph, px(18.), p.fg))
                    .children(node),
            )
            .child(
                th.text(div(), &th.recipes.text.label)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label),
            )
            .child(
                th.text(div().line_height(relative(1.45)), &th.recipes.text.muted)
                    .child(description),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.pick_kind(github, cx)))
    }

    fn auth_row(
        &self,
        th: &Theme,
        layout: Layout,
        available: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let r = &th.recipes.chip;
        let reduce = cx.reduce_motion();
        let description = if self.awaiting {
            ui::t!(
                cx,
                settings.repository.auth.descriptions.awaitingRedirect,
                provider = PROVIDER
            )
        } else if self.token_present {
            ui::t!(cx, settings.repository.auth.descriptions.connected)
        } else if !available {
            ui::t!(cx, settings.repository.auth.descriptions.unavailable)
        } else {
            ui::t!(cx, settings.repository.auth.descriptions.signIn)
        };
        let mut control = div().flex().flex_wrap().items_center().gap(px(12.));
        if self.token_present {
            let badge = if self.checking {
                badge(
                    th,
                    &r.neutral,
                    Mark::Spin,
                    ui::t!(cx, settings.repository.authStatus.checking),
                    reduce,
                )
            } else if self.awaiting {
                badge(
                    th,
                    &r.neutral,
                    Mark::Spin,
                    ui::t!(cx, settings.repository.authStatus.authorizing),
                    reduce,
                )
            } else {
                badge(
                    th,
                    &r.success,
                    Mark::Icon(icons::CHECK),
                    ui::t!(cx, settings.repository.authStatus.connected),
                    reduce,
                )
            };
            control = control.child(badge).child(
                action(
                    th,
                    "settings-sync-sign-out",
                    ui::t!(cx, settings.repository.auth.buttons.signOut),
                    icons::LOG_OUT,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
            );
        } else if self.awaiting {
            control = control
                .child(badge(
                    th,
                    &r.neutral,
                    Mark::Spin,
                    ui::t!(cx, settings.repository.authStatus.authorizing),
                    reduce,
                ))
                .child(
                    action(
                        th,
                        "settings-sync-cancel",
                        ui::t!(cx, common.cancel),
                        icons::CLOSE,
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_sign_in(cx))),
                );
        } else {
            let button = action(
                th,
                "settings-sync-sign-in",
                ui::t!(cx, settings.repository.auth.buttons.signIn),
                icons::EXTERNAL_LINK,
                !available,
            );
            control = control.child(if available {
                button.on_click(cx.listener(|this, _, _, cx| this.sign_in(cx)))
            } else {
                button
            });
        }
        ui::controls::setting_row(
            th,
            layout,
            ui::t!(cx, settings.repository.auth.title),
            Some(description),
            control,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn trigger(
        &self,
        th: &Theme,
        id: &'static str,
        field: Field,
        leading: AnyElement,
        value: &str,
        placeholder: SharedString,
        lock: bool,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = &th.tokens.palette;
        let open = self.open == Some(field);
        let label: SharedString = if value.is_empty() {
            placeholder.clone()
        } else {
            value.to_owned().into()
        };
        let hover = p.hover;
        let handle = ui::focus_handle(&id.into(), cx);
        let el = ui::focusable(
            ui::named(div(), Role::Button, id, label.clone()).track_focus(&handle),
            th,
        )
        .aria_expanded(open)
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(36.))
        .px(px(10.))
        .rounded(px(8.))
        .child(leading)
        .child(
            th.text(div().min_w_0().truncate(), &th.recipes.field.text)
                .when(value.is_empty(), |d| d.text_color(p.muted))
                .child(label),
        )
        .children(lock.then(|| icon(icons::LOCK, px(12.), p.muted)))
        .child(icon(icons::DOWN, px(14.), p.muted).ml_auto())
        .when(open, |d| d.bg(hover));
        if disabled {
            el.aria_disabled(true)
                .tab_stop(false)
                .opacity(0.6)
                .cursor_default()
        } else {
            let snappy = th.tokens.motion.snappy.clone();
            el.cursor_pointer()
                .hover_style(move |s| s.bg(hover))
                .transitions(move |t| t.bg(snappy))
                .on_key_down(
                    cx.listener(move |this, e: &gpui::KeyDownEvent, window, cx| {
                        if matches!(e.keystroke.key.as_str(), "down" | "up")
                            && this.open != Some(field)
                        {
                            cx.stop_propagation();
                            this.open_menu(field, window, cx);
                        }
                    }),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.open == Some(field) {
                        this.close_menu(window, cx)
                    } else {
                        this.open_menu(field, window, cx)
                    }
                }))
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn menu_item(
        &self,
        th: &Theme,
        id: String,
        leading: AnyElement,
        label: &str,
        trailing: Option<SharedString>,
        lock: bool,
        selected: bool,
        field: Field,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = &th.tokens.palette;
        let value = label.to_owned();
        let hover_id: gpui::ElementId = SharedString::from(id.clone()).into();
        ui::menu_item_with(id, leading, label.to_owned(), th, cx)
            .on_hover(move |hovered, window, cx| {
                if *hovered {
                    ui::focus(&hover_id, window, cx);
                }
            })
            .aria_selected(selected)
            .when(selected, |d| d.bg(p.hover))
            .children(trailing.map(|t| {
                th.text(div().ml_auto(), &th.recipes.text.caption)
                    .text_color(p.muted)
                    .child(t)
            }))
            .children(lock.then(|| icon(icons::LOCK, px(12.), p.muted).ml_auto()))
            .on_click(
                cx.listener(move |this, _, window, cx| this.pick(field, &value, window, cx)),
            )
    }

    fn menu_note(th: &Theme, text: SharedString, spin: bool, reduce: bool) -> Div {
        let p = &th.tokens.palette;
        let row = th
            .text(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(8.)),
                &th.recipes.text.label,
            )
            .text_color(p.muted);
        row.children(spin.then(|| spinner("settings-sync-menu-spin", px(14.), p.muted, reduce)))
            .child(text)
    }

    fn popup(
        &self,
        th: &Theme,
        id: &'static str,
        items: Vec<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let size = window.viewport_size();
        let backdrop = div().w(size.width).h(size.height).occlude().on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, window, cx| this.close_menu(window, cx)),
        );
        let entries = self
            .open
            .map(|f| self.menu_entries(f))
            .unwrap_or_default()
            .into_iter()
            .map(|(id, name)| (SharedString::from(id).into(), name.into()))
            .collect();
        let me = cx.entity();
        let menu_id: gpui::ElementId = SharedString::from(format!("{id}-menu")).into();
        let menu = ui::menu_nav(
            ui::menu(th)
                .id(menu_id.clone())
                .min_w(px(208.))
                .max_h(px(320.))
                .overflow_y_scroll()
                .children(items),
            menu_id,
            entries,
            cx,
            move |window, cx| me.update(cx, |this, cx| this.close_menu(window, cx)),
        );
        div()
            .child(deferred(
                anchored().position(point(px(0.), px(0.))).child(backdrop),
            ))
            .child(
                deferred(
                    anchored()
                        .offset(point(px(0.), px(4.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(menu),
                )
                .priority(1),
            )
    }

    fn owner_field(
        &self,
        th: &Theme,
        r: &Remote,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disabled = !self.token_present;
        let selected = self
            .user
            .iter()
            .chain(&self.orgs)
            .find(|a| a.login == r.owner);
        let selected = selected.map(|a| {
            (
                a,
                if self.user.as_ref().is_some_and(|u| u.login == a.login) {
                    icons::USER
                } else {
                    icons::BUILDING
                },
            )
        });
        // An unset owner shows the user's own avatar once loaded.
        let current = selected
            .or(self
                .user
                .as_ref()
                .filter(|_| r.owner.is_empty())
                .map(|u| (u, icons::USER)))
            .map_or_else(
                || avatar(th, None, icons::USER),
                |(a, g)| avatar(th, a.avatar_url.as_deref(), g),
            );
        let placeholder = ui::t!(cx, settings.repository.fields.owner.select);
        // With orgs, or while loading, it opens; a loaded account with none has nothing to choose.
        if self.orgs.is_empty() && !self.owners_loading && self.user.is_some() {
            return self
                .trigger(
                    th,
                    "settings-sync-owner",
                    Field::Owner,
                    current,
                    &r.owner,
                    placeholder,
                    true,
                    true,
                    cx,
                )
                .into_any_element();
        }
        let mut field = div().relative().flex_1().min_w_0().child(self.trigger(
            th,
            "settings-sync-owner",
            Field::Owner,
            current,
            &r.owner,
            placeholder,
            false,
            disabled,
            cx,
        ));
        if self.open == Some(Field::Owner) && !disabled {
            let items: Vec<AnyElement> = if self.owners_loading && self.user.is_none() {
                vec![
                    Self::menu_note(
                        th,
                        ui::t!(cx, settings.repository.fields.owner.loading),
                        true,
                        cx.reduce_motion(),
                    )
                    .into_any_element(),
                ]
            } else {
                let you = ui::t!(cx, settings.repository.fields.owner.you);
                let org = ui::t!(cx, settings.repository.fields.owner.org);
                let user = self.user.iter().map(|u| (u, icons::USER, you.clone()));
                user.chain(self.orgs.iter().map(|o| (o, icons::BUILDING, org.clone())))
                    .map(|(a, g, tag)| {
                        self.menu_item(
                            th,
                            format!("settings-sync-owner-{}", a.login),
                            avatar(th, a.avatar_url.as_deref(), g),
                            &a.login,
                            Some(tag),
                            false,
                            a.login == r.owner,
                            Field::Owner,
                            cx,
                        )
                        .into_any_element()
                    })
                    .collect()
            };
            field = field.child(self.popup(th, "settings-sync-owner", items, window, cx));
        }
        field.into_any_element()
    }

    fn repo_field(
        &self,
        th: &Theme,
        r: &Remote,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disabled = !self.token_present || r.owner.trim().is_empty();
        let placeholder = if disabled {
            ui::t!(cx, settings.repository.fields.repo.pickOwner)
        } else {
            ui::t!(cx, settings.repository.fields.repo.select)
        };
        let private = self
            .repos
            .iter()
            .find(|p| p.name == r.repo)
            .is_some_and(|p| p.private);
        let mut field = div().relative().flex_1().min_w_0().child(self.trigger(
            th,
            "settings-sync-repo",
            Field::Repo,
            glyph(th, icons::BOOK),
            &r.repo,
            placeholder,
            private,
            disabled,
            cx,
        ));
        if self.open == Some(Field::Repo) && !disabled {
            let items: Vec<AnyElement> = if self.repos.is_empty() {
                let loading = self.repos_loading;
                let text = if loading {
                    ui::t!(cx, settings.repository.fields.repo.loading)
                } else {
                    ui::t!(cx, settings.repository.fields.repo.empty)
                };
                vec![Self::menu_note(th, text, loading, cx.reduce_motion()).into_any_element()]
            } else {
                self.repos
                    .iter()
                    .map(|p| {
                        self.menu_item(
                            th,
                            format!("settings-sync-repo-{}", p.name),
                            icon(
                                icons::BOOK,
                                th.tokens.space.icon_sm,
                                th.recipes.menu.item.rest.text.color,
                            )
                            .into_any_element(),
                            &p.name,
                            None,
                            p.private,
                            p.name == r.repo,
                            Field::Repo,
                            cx,
                        )
                        .into_any_element()
                    })
                    .collect()
            };
            field = field.child(self.popup(th, "settings-sync-repo", items, window, cx));
        }
        field.into_any_element()
    }

    fn branch_field(
        &self,
        th: &Theme,
        r: &Remote,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disabled = !self.token_present || r.repo.trim().is_empty();
        let placeholder = if disabled {
            ui::t!(cx, settings.repository.fields.branch.pickRepo)
        } else {
            ui::t!(cx, settings.repository.fields.branch.select)
        };
        let protected = self
            .branches
            .iter()
            .find(|b| b.name == r.branch)
            .is_some_and(|b| b.protected);
        let mut field = div().relative().flex_1().min_w_0().child(self.trigger(
            th,
            "settings-sync-branch",
            Field::Branch,
            glyph(th, icons::GIT_BRANCH),
            &r.branch,
            placeholder,
            protected,
            disabled,
            cx,
        ));
        if self.open == Some(Field::Branch) && !disabled {
            let items: Vec<AnyElement> = if self.branches.is_empty() {
                let loading = self.branches_loading;
                let text = if loading {
                    ui::t!(cx, settings.repository.fields.branch.loading)
                } else {
                    ui::t!(cx, settings.repository.fields.branch.empty)
                };
                vec![Self::menu_note(th, text, loading, cx.reduce_motion()).into_any_element()]
            } else {
                self.branches
                    .iter()
                    .map(|b| {
                        self.menu_item(
                            th,
                            format!("settings-sync-branch-{}", b.name),
                            icon(
                                icons::GIT_BRANCH,
                                th.tokens.space.icon_sm,
                                th.recipes.menu.item.rest.text.color,
                            )
                            .into_any_element(),
                            &b.name,
                            None,
                            b.protected,
                            b.name == r.branch,
                            Field::Branch,
                            cx,
                        )
                        .into_any_element()
                    })
                    .collect()
            };
            field = field.child(self.popup(th, "settings-sync-branch", items, window, cx));
        }
        field.into_any_element()
    }

    fn status_group(
        &self,
        th: &Theme,
        layout: Layout,
        status: &RepositoryStatus,
        ready: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let (r, reduce) = (&th.recipes, cx.reduce_motion());
        let state = sync_state(ready, status);
        let on = status.online;
        let (label, description, look, mark) = match state {
            SyncState::SetupRequired => (
                ui::t!(cx, settings.repository.sync.status.setupRequired.label),
                ui::t!(
                    cx,
                    settings.repository.sync.status.setupRequired.description
                ),
                &r.chip.neutral,
                Mark::Dot,
            ),
            SyncState::Loading => (
                ui::t!(cx, settings.repository.sync.status.loading.label),
                ui::t!(cx, settings.repository.sync.status.loading.description),
                &r.chip.neutral,
                Mark::Dot,
            ),
            SyncState::Syncing => (
                ui::t!(cx, settings.repository.sync.status.syncing.label),
                ui::t!(cx, settings.repository.sync.status.syncing.description),
                &r.chip.neutral,
                Mark::Dot,
            ),
            SyncState::Pending => {
                let n = status.pending_remote_writes;
                let description = if on {
                    ui::t!(
                        cx,
                        settings.repository.sync.status.pending.descriptionOnline,
                        count = n
                    )
                } else {
                    ui::t!(
                        cx,
                        settings.repository.sync.status.pending.descriptionOffline,
                        count = n
                    )
                };
                (
                    ui::t!(cx, settings.repository.sync.status.pending.label),
                    description,
                    &r.chip.neutral,
                    Mark::Dot,
                )
            }
            SyncState::Issue => {
                let description = if on {
                    ui::t!(cx, settings.repository.sync.status.issue.onlineDescription)
                } else {
                    ui::t!(cx, settings.repository.sync.status.issue.offlineDescription)
                };
                (
                    ui::t!(cx, settings.repository.sync.status.issue.label),
                    description,
                    &r.chip.destructive,
                    Mark::Icon(icons::CIRCLE_ALERT),
                )
            }
            SyncState::Synced => {
                let description = if status.last_remote_sync_at.is_some() {
                    ui::t!(cx, settings.repository.sync.status.synced.upToDate)
                } else {
                    ui::t!(cx, settings.repository.sync.status.synced.ready)
                };
                (
                    ui::t!(cx, settings.repository.sync.status.synced.label),
                    description,
                    &r.chip.success,
                    Mark::Icon(icons::CHECK),
                )
            }
        };
        let value = |text: SharedString| th.text(div(), &r.text.label).child(text);
        let dash = || SharedString::from("—");
        let queued = if ready {
            status.pending_remote_writes.to_string().into()
        } else {
            dash()
        };
        let last = match (ready, status.last_remote_sync_at) {
            (false, _) => dash(),
            (true, Some(at)) => time_ago(cx, at),
            (true, None) => ui::t!(cx, common.never),
        };
        let mut rows = vec![
            ui::controls::setting_row(
                th,
                layout,
                ui::t!(cx, settings.repository.sync.title),
                Some(description),
                badge(th, look, mark, label, reduce),
            )
            .into_any_element(),
            ui::controls::setting_row(
                th,
                layout,
                ui::t!(cx, settings.repository.sync.queuedChanges),
                None,
                value(queued),
            )
            .into_any_element(),
            ui::controls::setting_row(
                th,
                layout,
                ui::t!(cx, settings.repository.sync.lastSync),
                None,
                value(last),
            )
            .into_any_element(),
        ];
        if let Some(e) = status.last_error.clone().filter(|_| ready) {
            rows.push(note(th, e.into()).rounded(px(0.)).into_any_element());
        }
        ui::controls::setting_group(th, rows)
    }
}

impl Render for RepositoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (th, layout) = (Theme::get(cx), Layout::get(cx));
        let p = &th.tokens.palette;
        let status = self.sync.read(cx).status().clone();
        let remote = self.remote(cx);
        let kinds = div()
            .flex()
            .gap(px(10.))
            .when(layout.phone(), |d| d.flex_col())
            .child(self.kind_card(
                &th,
                "settings-sync-kind-local",
                icons::HARD_DRIVE,
                ui::t!(cx, settings.repository.kinds.local.label),
                ui::t!(cx, settings.repository.kinds.local.description),
                status.config == RepositoryConfig::Local,
                false,
                cx,
            ))
            .child(self.kind_card(
                &th,
                "settings-sync-kind-github",
                icons::GITHUB,
                ui::t!(cx, settings.repository.kinds.github.label),
                ui::t!(cx, settings.repository.kinds.github.description),
                remote.is_some(),
                true,
                cx,
            ));
        let mut col = div().flex().flex_col().gap(px(16.)).child(kinds);
        let Some(r) = remote else { return col };
        let available = self.sync.read(cx).auth_available();
        col = col.child(ui::controls::setting_group(
            &th,
            [self.auth_row(&th, layout, available, cx)],
        ));
        if let Some(e) = self.auth_error.clone() {
            col = col.child(note(&th, e));
        }
        if !self.token_present {
            return col;
        }
        let divider = |s: &'static str| {
            th.text(div().flex_none().px(px(2.)), &th.recipes.text.title)
                .text_color(p.muted)
                .child(s)
        };
        let fields = Theme::surface(
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .p(px(4.))
                .when(layout.phone(), |d| d.flex_wrap()),
            &th.recipes.card,
        )
        .child(self.owner_field(&th, &r, window, cx))
        .child(divider("/"))
        .child(self.repo_field(&th, &r, window, cx))
        .child(divider("@"))
        .child(self.branch_field(&th, &r, window, cx));
        col = col.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    th.text(div().px(px(2.)), &th.recipes.text.eyebrow)
                        .child(ui::t!(cx, settings.repository.sync.remoteRepository)),
                )
                .child(fields),
        );
        if let Some(e) = self.selector_error.clone() {
            col = col.child(note(&th, e));
        }
        let ready = status.config.is_complete() && self.token_present;
        col.child(self.status_group(&th, layout, &status, ready, cx))
    }
}
