use gpui::{AppContext as _, Context, IntoElement, Render, Window, div, prelude::*};
use ui::{Button, Dialog, Layout, Theme, Variant};

const PAGES: &[(&str, &str)] = &[
    ("Quote from PDFs", "Select text in a PDF and choose Quote, then tap a page to drop it in with a link back to where it came from."),
    (
        "Anchor notes to PDF pages",
        "What you write on a PDF page is attached to that page. Move the PDF or change its layout, and your notes stay in the same spot on the page. Anchor to page pins images and shapes the same way.",
    ),
    (
        "Flag spots on your canvas",
        "Use the Flag tool (B) to drop a flag, and pick its type or make your own. Jump between flags from the list at the top of the canvas or with [ and ], and open Flags at the top right to see them across all your notes.",
    ),
    (
        "Give each canvas its own style",
        "Pick a grid, dots, lines or your own image, and set the colors. Canvas style changes only the canvas you are on; Settings sets the default.",
    ),
    ("Draw straight lines with the ruler", "Turn on the Ruler in the toolbar, drag its knob to set the angle, and draw along its edge."),
    ("Rotate images, shapes and drawings", "Select one and drag the handle above it. Hold Shift to snap in 15° steps."),
];

struct WhatsNew {
    page: usize,
}

impl Render for WhatsNew {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let p = &th.tokens.palette;
        let (title, text) = PAGES[self.page];
        let last = self.page == PAGES.len() - 1;
        let dots = div().flex().gap(sp.xs).children((0..PAGES.len()).map(|i| {
            div().size(sp.xs + gpui::px(2.)).rounded_full().bg(if i == self.page { p.fg } else { p.border_strong })
        }));
        let mut buttons = div().flex().gap(sp.sm);
        if self.page > 0 {
            buttons = buttons.child(Button::new("dialogs.whats-new.back", "Back").variant(Variant::Ghost).on_click(cx.listener(|this, _, _, cx| {
                this.page -= 1;
                cx.notify();
            })));
        }
        buttons = buttons.child(if last {
            Button::new("dialogs.whats-new.dismiss", "Got it").on_click(|_, w, cx| ui::overlay::close(w, cx, "app.whats-new"))
        } else {
            Button::new("dialogs.whats-new.next", "Next").on_click(cx.listener(|this, _, _, cx| {
                this.page += 1;
                cx.notify();
            }))
        });
        div()
            .flex()
            .flex_col()
            .gap(sp.xl)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp.sm)
                    .min_h(sp.xl * 5.)
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_size(th.tokens.text.large).text_color(p.fg).child(title))
                    .child(div().text_color(p.fg_soft).child(text)),
            )
            .child(div().flex().items_center().justify_between().gap(sp.lg).child(dots).child(buttons))
    }
}

pub fn whats_new(window: &mut Window, cx: &mut gpui::App) {
    let view = cx.new(|_| WhatsNew { page: 0 });
    Dialog::new("app.whats-new", "What's new").body(move |_, _| view.clone().into_any_element()).open(window, cx);
}
