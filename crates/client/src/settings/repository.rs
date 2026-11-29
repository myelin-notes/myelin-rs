use super::parts::{panel, section_header, style_desc, style_label, text_block};
use gpui::{App, ColorExt as _, Entity, FontWeight, SharedString, Window, div, prelude::*};
use ui::{
    Button, Choice, Chip, Icon, Item, Layout, Menu, Separator, Size, TextInput, Tone, Variant, icon,
    theme::{Family, TextStyle, Theme},
};

const KINDS: [(&str, &str, &str, Icon); 3] = [
    ("local", "Local", "Notes stored on this device only", Icon::HardDrive),
    ("github", "GitHub", "Sync to a private GitHub repository", Icon::Github),
    ("google-drive", "Google Drive", "Sync to a folder in your Google Drive", Icon::Cloud),
];

const USER: &str = "octocat";
const ORGS: [&str; 2] = ["myelin-notes", "acme-co"];
const REPOS: [&str; 3] = ["notes", "journal", "research"];
const BRANCHES: [&str; 3] = ["main", "develop", "drafts"];

struct State {
    kind: usize,
    signed_in: bool,
    owner: Option<usize>,
    repo: Option<usize>,
    branch: usize,
}

fn owner_name(i: usize) -> &'static str {
    if i == 0 { USER } else { ORGS[i - 1] }
}

fn update(state: &Entity<State>, cx: &mut App, f: impl FnOnce(&mut State)) {
    state.update(cx, |s, cx| {
        f(s);
        cx.notify();
    });
}

#[derive(IntoElement)]
pub struct Repository;

impl RenderOnce for Repository {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let p = &th.tokens.palette;
        let state = window.use_keyed_state("settings.sync.state", cx, |_, _| State { kind: 0, signed_in: false, owner: None, repo: None, branch: 0 });
        let (kind, signed_in, owner, repo, branch) = {
            let s = state.read(cx);
            (s.kind, s.signed_in, s.owner, s.repo, s.branch)
        };

        let heading = TextStyle::new(Family::Heading, th.tokens.text.large, FontWeight::NORMAL, p.fg);
        let mut kinds = div().flex().flex_col();
        for (i, (id, label, desc, ic)) in KINDS.into_iter().enumerate() {
            let on = kind == i;
            let st = state.clone();
            if i > 0 {
                kinds = kinds.child(Separator::horizontal());
            }
            kinds = kinds.child(
                Choice::new(format!("settings.sync.kind.{id}"), label)
                    .selected(on)
                    .radio_end()
                    .on_click(move |_, _, cx| update(&st, cx, |s| s.kind = i))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(sp.lg)
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(sp.control_lg)
                                    .rounded(th.tokens.radius.lg)
                                    .bg(if on { p.accent.opacity(0.35) } else { p.hover })
                                    .child(icon(ic).size(sp.icon).text_color(if on { p.primary } else { p.fg_soft })),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(sp.xs / 2.)
                                    .child(th.text(div(), &heading).text_color(if on { p.primary } else { p.fg }).child(label))
                                    .child(th.text(div(), &style_desc(&th)).child(desc)),
                            ),
                    ),
            );
        }

        let remote = kind > 0;
        let auth_icon = if kind == 2 { Icon::Cloud } else { Icon::Github };
        let gh_ready = kind == 1 && signed_in && owner.is_some() && repo.is_some();
        let drive_ready = kind == 2 && signed_in;
        let ready = gh_ready || drive_ready;

        let auth = {
            let st = state.clone();
            let right = if signed_in {
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(sp.md)
                    .child(Chip::new("Connected").tone(Tone::Success).icon(Icon::Check))
                    .child(
                        Button::new("settings.sync.sign-out", "Sign out")
                            .variant(Variant::Ghost)
                            .size(Size::Sm)
                            .icon(Icon::LogOut)
                            .on_click(move |_, _, cx| update(&st, cx, |s| s.signed_in = false)),
                    )
            } else {
                div().child(
                    Button::new("settings.sync.sign-in", "Sign in")
                        .icon(Icon::ExternalLink)
                        .on_click(move |_, _, cx| update(&st, cx, |s| s.signed_in = true)),
                )
            };
            let compact = Layout::get(cx).compact();
            panel(&th)
                .flex()
                .gap(sp.md)
                .px(sp.xl)
                .py(sp.lg)
                .when(compact, |e| e.flex_col())
                .when(!compact, |e| e.items_center().justify_between())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp.md)
                        .child(icon(auth_icon).size(sp.icon).flex_none().text_color(p.fg_soft))
                        .child(text_block(
                            &th,
                            "Repository Authentication",
                            if signed_in { "Sign-in is complete" } else { "Sign in to connect this repository" },
                        )),
                )
                .child(right)
        };

        let caption = |text: &'static str| th.text(div(), &super::parts::style_eyebrow(&th)).mb(sp.xs).child(text);
        let slash = |t: &'static str| th.text(div(), &heading).text_color(p.muted).child(t);
        let field = |id: &'static str, label: SharedString, icon: Icon, disabled: bool, menu: Menu, window: &Window| {
            div().flex_1().min_w_0().child(menu.dropdown(Button::new(id, label).variant(Variant::Ghost).icon(icon).icon_end(Icon::ChevronDown).disabled(disabled), window, cx))
        };

        let github = || {
            let mut owners = Menu::new("settings.sync.owner.menu");
            for i in 0..=ORGS.len() {
                let st = state.clone();
                owners = owners.item(
                    Item::new(owner_name(i), owner_name(i))
                        .radio(owner == Some(i))
                        .icon(if i == 0 { Icon::User } else { Icon::Building2 })
                        .shortcut(if i == 0 { "You" } else { "Org" })
                        .on_select(move |_, cx| {
                            update(&st, cx, |s| {
                                if s.owner != Some(i) {
                                    (s.owner, s.repo, s.branch) = (Some(i), None, 0);
                                }
                            })
                        }),
                );
            }
            let mut repos = Menu::new("settings.sync.repo.menu");
            for (i, name) in REPOS.into_iter().enumerate() {
                let st = state.clone();
                repos = repos.item(Item::new(name, name).radio(repo == Some(i)).on_select(move |_, cx| update(&st, cx, |s| (s.repo, s.branch) = (Some(i), 0))));
            }
            let mut branches = Menu::new("settings.sync.branch.menu");
            for (i, name) in BRANCHES.into_iter().enumerate() {
                let st = state.clone();
                branches = branches.item(Item::new(name, name).radio(branch == i).on_select(move |_, cx| update(&st, cx, |s| s.branch = i)));
            }
            let (owner_label, repo_label, branch_label): (SharedString, SharedString, SharedString) = (
                owner.map_or("Select owner".into(), |i| owner_name(i).into()),
                repo.map_or(if owner.is_some() { "Select repository" } else { "Pick owner" }.into(), |i| REPOS[i].into()),
                if repo.is_some() { BRANCHES[branch].into() } else { "Pick repo".into() },
            );
            div()
                .child(caption("Remote Repository"))
                .child(
                    panel(&th)
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(sp.xs / 2.)
                        .p(sp.xs)
                        .child(field("settings.sync.owner", owner_label, if owner == Some(0) { Icon::User } else { Icon::Building2 }, false, owners, window))
                        .child(slash("/"))
                        .child(field("settings.sync.repo", repo_label, Icon::Book, owner.is_none(), repos, window))
                        .child(slash("@"))
                        .child(field("settings.sync.branch", branch_label, Icon::GitBranch, repo.is_none(), branches, window)),
                )
        };

        let drive = || {
            div().child(caption("Drive Folder")).child(
                panel(&th).p(sp.sm).flex().items_center().gap(sp.sm).child(icon(Icon::Folder).size(sp.icon).flex_none().text_color(p.muted)).child(
                    div().flex_1().child(TextInput::new("settings.sync.folder", "Drive folder name").placeholder("Myelin").value("Myelin")),
                ),
            )
        };

        let (badge, tone, badge_icon, status_desc) = if ready {
            ("Synced", Tone::Success, Some(Icon::Check), "Remote repository is up to date.")
        } else {
            ("Setup required", Tone::Neutral, None, "Sign in and choose a repository to enable sync.")
        };
        let stat = |label: &'static str, value: &'static str| {
            div().child(th.text(div(), &super::parts::style_eyebrow(&th)).child(label)).child(th.text(div(), &style_label(&th)).mt(sp.xs).child(value))
        };
        let status = panel(&th)
            .px(sp.xl)
            .py(sp.lg)
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(sp.lg)
                    .child(text_block(&th, "Repository Sync", status_desc))
                    .child({
                        let c = Chip::new(badge).tone(tone);
                        if let Some(i) = badge_icon { c.icon(i) } else { c }
                    }),
            )
            .child(
                div()
                    .mt(sp.lg)
                    .flex()
                    .flex_wrap()
                    .gap(sp.lg)
                    .p(sp.md)
                    .rounded(th.tokens.radius.lg)
                    .border_1()
                    .border_color(p.border)
                    .bg(p.card)
                    .child(div().flex_1().min_w(sp.xl * 5.).child(stat("Queued changes", if ready { "0" } else { "—" })))
                    .child(div().flex_1().min_w(sp.xl * 5.).child(stat("Last sync", if ready { "2 minutes ago" } else { "—" }))),
            );

        div()
            .child(section_header(&th, "Repository", "Sync"))
            .child(panel(&th).overflow_hidden().child(kinds))
            .when(remote, |e| {
                e.child(
                    div()
                        .mt(sp.xl)
                        .flex()
                        .flex_col()
                        .gap(sp.lg)
                        .child(auth)
                        .when(signed_in && kind == 1, |e| e.child(github()))
                        .when(signed_in && kind == 2, |e| e.child(drive()))
                        .when(signed_in, |e| e.child(status)),
                )
            })
    }
}
