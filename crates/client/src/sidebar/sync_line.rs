//! When the library last reached its remote. Its own view, so that keeping the time fresh repaints nothing else.

use gpui::{
    Context, Entity, IntoElement, Render, Role, SharedString, Task, Window, div, prelude::*, px,
};
use myelin_core::repository::{RepositoryConfig, remote::oauth::now_ms};
use ui::Theme;

use crate::{
    repository::{SyncState, refresh_interval, sync_state, time_ago},
    sync::{self, RepositorySync},
};

pub struct SyncLine {
    sync: Entity<RepositorySync>,
    tick: Option<Task<()>>,
}

impl SyncLine {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let sync = sync::global(cx);
        cx.observe(&sync, |this, _, cx| {
            this.tick = None;
            cx.notify();
        })
        .detach();
        Self { sync, tick: None }
    }
}

impl Render for SyncLine {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let p = &th.tokens.palette;
        let status = self.sync.read(cx).status();
        let github = matches!(status.config, RepositoryConfig::GitHub { .. });
        let ready = status.config.is_complete() && !status.needs_sign_in;
        let state = sync_state(ready, status);
        let synced_at = status.last_remote_sync_at;
        let text: SharedString = match state {
            _ if !github => ui::t!(cx, sidebar.savedLocally),
            SyncState::SetupRequired => {
                ui::t!(cx, settings.repository.sync.status.setupRequired.label)
            }
            SyncState::Loading => ui::t!(cx, settings.repository.sync.status.loading.label),
            SyncState::Syncing => ui::t!(cx, sidebar.syncing),
            SyncState::Pending => ui::t!(cx, settings.repository.sync.status.pending.label),
            SyncState::Issue => ui::t!(cx, settings.repository.sync.status.issue.label),
            SyncState::Synced => match synced_at {
                Some(at) => {
                    if self.tick.is_none() {
                        let wait = refresh_interval(at, now_ms());
                        self.tick = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(wait).await;
                            this.update(cx, |this, cx| {
                                this.tick = None;
                                cx.notify();
                            })
                            .ok();
                        }));
                    }
                    ui::t!(cx, sidebar.synced, when = time_ago(cx, at))
                }
                None => ui::t!(cx, sidebar.syncedNever),
            },
        };
        let live = !github || state == SyncState::Synced;
        let dot = if live {
            ui::controls::node(&th)
        } else {
            div()
                .flex_none()
                .size(px(6.))
                .rounded_full()
                .border_1()
                .border_color(p.border_strong)
        };
        ui::named(div(), Role::Status, "sidebar-sync", text.clone())
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(14.))
            .py(px(10.))
            .border_t_1()
            .border_color(p.border)
            .font_family(th.tokens.fonts.ui.clone())
            .text_size(px(11.5))
            .text_color(p.muted)
            .child(dot)
            .child(div().min_w_0().truncate().child(text))
    }
}
