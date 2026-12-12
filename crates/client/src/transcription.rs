use std::{
    collections::HashMap,
    sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}},
};

use futures::StreamExt as _;
use gpui::{Context, Div, ElementId, IntoElement, Render, Role, SharedString, Task, Window, div, prelude::*, px, relative};
use ui::{Layout, Theme, icons};

use crate::{
    models::{self, ModelSpec},
    prefs::Prefs,
};

struct Download {
    cancel: Arc<AtomicBool>,
    received: u64,
    _task: Task<()>,
}

pub struct TranscriptionView {
    downloads: HashMap<&'static str, Download>,
}

impl TranscriptionView {
    pub fn new(_: &mut Context<Self>) -> Self {
        Self { downloads: HashMap::new() }
    }

    fn select(&mut self, id: &'static str, cx: &mut Context<Self>) {
        // ponytail: Tauri prompts an upgrade for non-pro users here; the port has no upgrade dialog yet.
        if id != models::BUNDLED && !models::is_pro(cx.global::<Prefs>()) {
            return;
        }
        cx.global_mut::<Prefs>().set(models::TRANSCRIPTION_MODEL, id);
        models::apply(cx.global::<Prefs>());
        cx.notify();
    }

    fn download(&mut self, spec: &'static ModelSpec, cx: &mut Context<Self>) {
        // ponytail: Tauri prompts an upgrade for non-pro users here; the port has no upgrade dialog yet.
        if !models::is_pro(cx.global::<Prefs>()) || self.downloads.contains_key(spec.id) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let work = cx.background_executor().spawn(async move { models::download(spec, &flag, |n| drop(tx.unbounded_send(n))) });
        let task = cx.spawn(async move |this, cx| {
            while let Some(n) = rx.next().await {
                let alive = this.update(cx, |t, cx| {
                    if let Some(d) = t.downloads.get_mut(spec.id) {
                        d.received = n;
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
            let result = work.await;
            let _ = this.update(cx, |t, cx| {
                t.downloads.remove(spec.id);
                if let Err(e) = result {
                    log::warn!("transcription model download failed: {e}");
                    ui::toast_error(format!("{}: {e}", ui::t!(cx, settings.transcription.downloadFailed)), cx);
                }
                models::apply(cx.global::<Prefs>());
                cx.notify();
            });
        });
        self.downloads.insert(spec.id, Download { cancel, received: 0, _task: task });
        cx.notify();
    }

    fn delete(&mut self, spec: &'static ModelSpec, cx: &mut Context<Self>) {
        if cx.global::<Prefs>().get::<String>(models::TRANSCRIPTION_MODEL).as_deref() == Some(spec.id) {
            cx.global_mut::<Prefs>().remove(models::TRANSCRIPTION_MODEL);
        }
        if let Err(e) = models::delete(spec) {
            log::warn!("{e}");
        }
        models::apply(cx.global::<Prefs>());
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn row(&self, th: &Theme, layout: Layout, spec: Option<&'static ModelSpec>, radio: Option<(&std::rc::Rc<[ElementId]>, usize)>, active: bool, last: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let p = &th.tokens.palette;
        let id = spec.map_or(models::BUNDLED, |s| s.id);
        let download = self.downloads.get(id);
        let downloaded = spec.is_none_or(|s| models::downloaded_path(s.id).is_some());
        let (label, size, description) = match id {
            "small" => (ui::t!(cx, settings.transcription.models.small.label), None, ui::t!(cx, settings.transcription.models.small.description)),
            "large-v3-turbo" => (ui::t!(cx, settings.transcription.models.large_v3_turbo.label), None, ui::t!(cx, settings.transcription.models.large_v3_turbo.description)),
            _ => (ui::t!(cx, settings.transcription.models.base.label), Some(ui::t!(cx, settings.transcription.included)), ui::t!(cx, settings.transcription.models.base.description)),
        };
        let size = size.unwrap_or_else(|| ui::t!(cx, settings.transcription.size, megabytes = (spec.map_or(0, |s| s.bytes) as f64 / 1e6).round() as u64));
        let dot = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(16.))
            .rounded_full()
            .border_1()
            .border_color(if active { p.deep } else { p.muted })
            .when(!downloaded, |d| d.opacity(0.4))
            .children(active.then(|| ui::controls::node(th)));
        let text = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .child(th.text(div(), &th.recipes.text.label).font_weight(gpui::FontWeight::SEMIBOLD).child(label.clone()))
                    .child(th.text(div(), &th.recipes.text.muted).child(size)),
            )
            .child(th.text(div().max_w(px(440.)).line_height(relative(1.5)), &th.recipes.text.muted).child(description));
        let mut pick = ui::named(div().flex().flex_1().min_w_0().items_center().gap(px(12.)), Role::RadioButton, format!("settings-transcription-{id}"), label.clone()).aria_selected(active).child(dot).child(text);
        pick = match radio {
            Some((ids, i)) => {
                let this = cx.entity();
                let on_select: ui::OnSelect = std::rc::Rc::new(move |_, _, cx| this.update(cx, |t, cx| t.select(id, cx)));
                ui::radio(pick, ids, i, if active { i } else { usize::MAX }, th, cx, on_select).cursor_pointer().on_click(cx.listener(move |t, _, _, cx| t.select(id, cx)))
            }
            None => pick.aria_disabled(true).cursor_default(),
        };
        let control = match (spec, download) {
            (Some(s), Some(d)) => {
                let frac = (d.received as f32 / s.bytes as f32).clamp(0., 1.);
                let percent = (frac * 100.).floor() as u32;
                let cancel = d.cancel.clone();
                // A mint tip marks the fill as live, the mock's signal colour; inset so it doesn't read as a slider thumb.
                let bar = ui::named(div(), Role::ProgressIndicator, format!("settings-transcription-{id}-progress"), label.clone())
                    .aria_numeric_value(f64::from(percent))
                    .aria_min_numeric_value(0.)
                    .aria_max_numeric_value(100.)
                    .relative()
                    .w(px(112.))
                    .h(px(6.))
                    .rounded_full()
                    .bg(p.border_strong)
                    .child(div().absolute().top_0().left_0().h_full().w(px((frac * 112.).max(6.))).rounded_full().bg(p.deep).flex().justify_end().child(div().size(px(6.)).rounded_full().bg(p.accent)));
                let readout = th.text(div().w(px(36.)).flex().justify_end(), &th.recipes.text.mono).text_size(px(11.5)).font_weight(gpui::FontWeight::MEDIUM).child(format!("{percent}%"));
                let stop = ui::mini_button(format!("settings-transcription-{id}-cancel"), ui::t!(cx, common.cancel), icons::CLOSE, false, th, layout).on_click(move |_, _, _| cancel.store(true, Relaxed));
                Some(div().flex().items_center().gap(px(10.)).child(bar).child(readout).child(stop))
            }
            (Some(s), None) if !downloaded => {
                let b = ui::button_with_icon(format!("settings-transcription-{id}-download"), ui::t!(cx, settings.transcription.download), Some(icons::DOWNLOAD), false, th);
                Some(div().child(b.on_click(cx.listener(move |t, _, _, cx| t.download(s, cx)))))
            }
            (Some(s), None) => {
                let b = ui::mini_button(format!("settings-transcription-{id}-delete"), ui::t!(cx, settings.transcription.delete), icons::TRASH, false, th, layout);
                Some(div().child(b.on_click(cx.listener(move |t, _, _, cx| t.delete(s, cx)))))
            }
            (None, _) => None,
        };
        let hover = p.hover;
        let row: Div = div().flex().items_center().gap(px(12.)).px(th.space(layout).pad + px(2.)).py(px(14.)).w_full().child(pick).children(control.map(|c| c.flex_none()));
        let row = ui::controls::group_ends(row.id(format!("settings-transcription-{id}-row")), th, false, last);
        row.when(downloaded, move |r| r.hover_style(move |s| s.bg(hover))).into_any_element()
    }
}

impl Render for TranscriptionView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (th, layout) = (Theme::get(cx), Layout::get(cx));
        let active = models::effective(cx.global::<Prefs>());
        let specs: Vec<_> = std::iter::once(None).chain(models::available().map(Some)).collect();
        let enabled: Vec<_> = specs.iter().filter(|s| s.is_none_or(|s| models::downloaded_path(s.id).is_some())).map(|s| s.map_or(models::BUNDLED, |s| s.id)).collect();
        let ids: std::rc::Rc<[ElementId]> = enabled.iter().map(|id| SharedString::from(format!("settings-transcription-{id}")).into()).collect();
        let header = ui::controls::group_ends(ui::controls::setting_row(&th, layout, ui::t!(cx, settings.transcription.label), Some(ui::t!(cx, settings.transcription.description)), div()), &th, true, false).into_any_element();
        let mut rows = vec![header];
        for (i, spec) in specs.iter().enumerate() {
            let id = spec.map_or(models::BUNDLED, |s| s.id);
            let radio = enabled.iter().position(|e| *e == id).map(|j| (&ids, j));
            rows.push(self.row(&th, layout, *spec, radio, id == active, i == specs.len() - 1, cx));
        }
        ui::controls::setting_group(&th, rows)
    }
}
