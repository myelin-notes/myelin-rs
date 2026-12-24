use std::sync::Arc;

use gpui::{
    AppContext as _, Context, Div, Image, ImageFormat, ObjectFit, SharedString, Stateful,
    StyledImage as _, Task, Window, div, img, prelude::*, px,
};
use gpui_elements::editable_text::{
    EditableTextState, StringStorage,
    actions::{Enter, Escape},
    text_input,
};
use ui::{Layout, Theme, icons};

use super::{super::visible_center, Chrome, Popover};
use crate::blocks::image::{
    Downloaded, ImageFetcher, UrlError, check_download, url_host, web_url,
};

/// The address composer; dropped whole when it closes, which abandons a running download.
pub(super) struct State {
    input: gpui::Entity<EditableTextState>,
    phase: Phase,
    _typed: gpui::Subscription,
}

enum Phase {
    Idle,
    Loading(#[allow(dead_code)] Task<()>),
    Ready {
        got: Downloaded,
        host: SharedString,
        preview: Option<Arc<Image>>,
    },
    /// Shown until the address is edited.
    Failed {
        input: String,
        message: SharedString,
    },
}

fn preview(bytes: &[u8]) -> Option<Arc<Image>> {
    let format = match image::guess_format(bytes).ok()? {
        image::ImageFormat::Png => ImageFormat::Png,
        image::ImageFormat::Jpeg => ImageFormat::Jpeg,
        image::ImageFormat::Gif => ImageFormat::Gif,
        image::ImageFormat::WebP => ImageFormat::Webp,
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(format, bytes.to_vec())))
}

impl Chrome {
    /// Opens or drops the composer's state to follow the popover.
    pub(super) fn settle_embed(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.popover, Some(Popover::Embed(_))) {
            self.embed = None;
        } else if self.embed.is_none() {
            let input = cx.new(|cx| EditableTextState::new(StringStorage::from(""), cx));
            let typed = cx.observe(&input, |_, _, cx| cx.notify());
            self.embed = Some(State {
                input,
                phase: Phase::Idle,
                _typed: typed,
            });
        }
    }

    fn fetch_address(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.embed.as_mut() else {
            return;
        };
        let typed = state.input.read(cx).as_str().to_owned();
        let Some(url) = web_url(&typed).map(str::to_owned) else {
            return;
        };
        let Some(&ImageFetcher(fetch)) = cx.try_global::<ImageFetcher>() else {
            return;
        };
        let host = url_host(&url);
        let task = cx.spawn(async move |this, cx| {
            let loaded = match host {
                Some(host) => cx
                    .background_executor()
                    .spawn(async move {
                        let got = check_download(url.clone(), fetch(url).await)?;
                        let preview = preview(&got.bytes);
                        Ok((got, preview))
                    })
                    .await
                    .map(|(got, preview)| (got, preview, host)),
                None => Err(UrlError::Fetch),
            };
            let _ = this.update(cx, |this, cx| {
                let Some(state) = this.embed.as_mut() else {
                    return;
                };
                state.phase = match loaded {
                    Ok((got, preview, host)) => Phase::Ready {
                        got,
                        preview,
                        host: host.into(),
                    },
                    Err(e) => Phase::Failed {
                        input: typed,
                        message: match e {
                            UrlError::Fetch => {
                                ui::t!(cx, canvas.embedComposer.errors.fetchFailed)
                            }
                            UrlError::Undecodable => {
                                ui::t!(cx, canvas.embedComposer.errors.embedFailed)
                            }
                            // Tauri embeds PDFs from an address; this editor does not yet.
                            UrlError::NotImage(mime) if mime == "application/pdf" => {
                                ui::i18n::keys::canvas::embedComposer::errors::unsupportedDesc
                                    .get(cx, &[("type", &mime)])
                            }
                            UrlError::NotImage(_) => {
                                ui::t!(cx, canvas.embedComposer.errors.unsupportedUrl)
                            }
                        },
                    },
                };
                cx.notify();
            });
        });
        state.phase = Phase::Loading(task);
        cx.notify();
    }

    fn embed_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Phase::Ready { got, .. }) = self.embed.take().map(|s| s.phase) else {
            return;
        };
        let at = match self.popover {
            Some(Popover::Embed(Some(at))) => at,
            _ => visible_center(window, cx),
        };
        self.canvas
            .update(cx, |c, cx| c.embed_download(&got, at, window, cx));
        self.close_popover(window, cx);
    }

    pub(super) fn embed_panel(&self, th: &Theme, layout: Layout, cx: &Context<Self>) -> Div {
        let Some(state) = self.embed.as_ref() else {
            return div();
        };
        let close = ui::bar_button(
            "embed-close",
            ui::t!(cx, common.close),
            Some(icons::CLOSE),
            false,
            false,
            None,
            th,
            layout,
        )
        .on_click(cx.listener(|this, _, window, cx| this.close_popover(window, cx)));
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(th.tokens.space.md)
            .child(ui::t!(cx, canvas.embedComposer.title))
            .child(close);
        let body: Div = match &state.phase {
            Phase::Ready { host, preview, .. } => self.ready(host, preview, th, layout, cx),
            phase => {
                let typed = state.input.read(cx).as_str();
                let loading = matches!(phase, Phase::Loading(_));
                let off = loading || web_url(typed).is_none();
                let fetch: Stateful<Div> = ui::label_button(
                    "embed-fetch",
                    ui::t!(cx, canvas.embedComposer.fetch),
                    false,
                    th,
                    layout,
                )
                .when(off, |b| b.opacity(0.4))
                .when(!off, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.fetch_address(cx)))
                });
                let fetch = if loading {
                    fetch.child(ui::icon(
                        icons::LOADER,
                        th.space(layout).icon,
                        th.tokens.palette.fg,
                    ))
                } else {
                    fetch
                };
                let field = ui::named(
                    div(),
                    gpui::Role::TextInput,
                    "embed-url",
                    ui::t!(cx, canvas.embedComposer.urlPlaceholder),
                )
                .flex_1()
                .px_2()
                .capture_action(cx.listener(|this, _: &Enter, _, cx| {
                    cx.stop_propagation();
                    this.fetch_address(cx);
                }))
                .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                    cx.stop_propagation();
                    window.blur(cx);
                    this.close_popover(window, cx);
                }))
                .child(
                    text_input("embed-url-text")
                        .state(state.input.downgrade())
                        .placeholder(ui::t!(cx, canvas.embedComposer.urlPlaceholder))
                        .caret_color(th.recipes.field.caret)
                        .w_full(),
                );
                let error = match phase {
                    Phase::Failed { input, message } if input == typed => Some(message.clone()),
                    _ => None,
                };
                let row = div()
                    .flex()
                    .items_center()
                    .gap(th.tokens.space.md)
                    .child(ui::icon(
                        icons::LINK,
                        th.space(layout).icon,
                        th.tokens.palette.fg,
                    ))
                    .child(field)
                    .child(fetch);
                div().flex().flex_col().child(row).children(error.map(|m| {
                    ui::named(div(), gpui::Role::Alert, "embed-error", m.clone())
                        .text_color(th.tokens.palette.destructive_text)
                        .child(m)
                }))
            }
        };
        ui::controls::panel(th)
            .w(px(296.0))
            .child(header)
            .child(body)
    }

    fn ready(
        &self,
        host: &SharedString,
        preview: &Option<Arc<Image>>,
        th: &Theme,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Div {
        let clear = ui::bar_button(
            "embed-clear",
            ui::t!(cx, common.clear),
            Some(icons::CLOSE),
            false,
            false,
            None,
            th,
            layout,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.embed = None;
            this.settle_embed(cx);
            cx.notify();
        }));
        let card = div()
            .flex()
            .items_center()
            .gap(th.tokens.space.md)
            .children(
                preview
                    .clone()
                    .map(|p| img(p).size(px(44.0)).object_fit(ObjectFit::Cover)),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(ui::t!(cx, canvas.embedComposer.readyToEmbed))
                    .child(div().truncate().child(host.clone())),
            )
            .child(clear);
        let embed = ui::label_button(
            "embed-image",
            ui::t!(cx, canvas.embedComposer.embedImage),
            false,
            th,
            layout,
        )
        .on_click(cx.listener(|this, _, window, cx| this.embed_address(window, cx)));
        div()
            .flex()
            .flex_col()
            .gap(th.tokens.space.md)
            .child(card)
            .child(embed)
    }
}
