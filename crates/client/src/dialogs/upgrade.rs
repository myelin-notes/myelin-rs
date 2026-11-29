use gpui::{AppContext as _, Context, IntoElement, Render, Window, div, prelude::*};
use ui::{Button, Dialog, Layout, Theme, Variant};

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    Agents,
    Code,
    CanvasImage,
    Transcription,
    Handwriting,
    Limits,
}

const FEATURES: &[(Feature, &str, &str)] = &[
    (Feature::Agents, "AI agents over MCP", "Let the AI app you already use read your notes and, when you allow it, write to them."),
    (Feature::Code, "Run code blocks", "Run the code in a page and see its output right beside it."),
    (Feature::CanvasImage, "Your own canvas background", "Use any image as the background behind your notes."),
    (
        Feature::Transcription,
        "More accurate transcription",
        "Download larger on-device models that transcribe more accurately, especially outside English.",
    ),
    (Feature::Handwriting, "Search your handwriting", "Find words you wrote by hand with canvas search. Ink is recognized on your device."),
    (Feature::Limits, "Higher limits", "Up to 8 flag types, unlimited flags per note, and 16 pen presets."),
];

struct Upgrade {
    feature: usize,
}

impl Render for Upgrade {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let p = &th.tokens.palette;
        let (_, title, text) = FEATURES[self.feature];
        let dots = div().flex().gap(sp.xs).children(FEATURES.iter().enumerate().map(|(i, (_, name, _))| {
            let dot = div().size(sp.xs + gpui::px(2.)).rounded_full().bg(if i == self.feature { p.fg } else { p.border_strong });
            div()
                .id(format!("dialogs.upgrade.feature.{i}"))
                .role(gpui::Role::Button)
                .aria_label(*name)
                .accessibility_id(format!("dialogs.upgrade.feature.{i}"))
                .p(sp.xs)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.feature = i;
                    cx.notify();
                }))
                .child(dot)
        }));
        div()
            .flex()
            .flex_col()
            .gap(sp.xl)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp.sm)
                    .min_h(sp.xl * 4.)
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_size(th.tokens.text.large).text_color(p.fg).child(title))
                    .child(div().text_color(p.fg_soft).child(text)),
            )
            .child(
                div().flex().items_center().justify_between().gap(sp.lg).child(dots).child(
                    div()
                        .flex()
                        .gap(sp.sm)
                        .child(Button::new("dialogs.upgrade.license", "I have a license").variant(Variant::Ghost).on_click(|_, w, cx| ui::overlay::close(w, cx, "app.upgrade")))
                        .child(Button::new("dialogs.upgrade.buy", "Upgrade").on_click(|_, w, cx| ui::overlay::close(w, cx, "app.upgrade"))),
                ),
            )
    }
}

pub fn upgrade(feature: Feature, window: &mut Window, cx: &mut gpui::App) {
    let i = FEATURES.iter().position(|(f, ..)| *f == feature).unwrap_or(0);
    let view = cx.new(|_| Upgrade { feature: i });
    Dialog::new("app.upgrade", "Upgrade to Myelin Notes Pro")
        .description("A one-time purchase, support the development and unlock some cool features!")
        .body(move |_, _| view.clone().into_any_element())
        .open(window, cx);
}
