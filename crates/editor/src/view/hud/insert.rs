use gpui::{Context, Div, div, prelude::*};
use ui::{Theme, icons};

use super::super::{CanvasView, SYNTH_BATCH};
use myelin_core::doc::Document;

impl CanvasView {
    pub(super) fn insert_menu(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let menu = ui::menu(th)
            .child(ui::menu_label(th, "Insert"))
            .child(ui::menu_item("import-pdf", icons::IMPORT, "Import PDF", th).on_click(cx.listener(|this, _, window, cx| {
                this.popover = None;
                if let Some(g) = this.gpu.as_mut() {
                    g.pdf.import(window, cx);
                }
                cx.notify();
            })));
        let dev = cfg!(debug_assertions).then(|| {
            ui::menu(th)
                .child(ui::menu_label(th, "Debug"))
                .child(ui::menu_item("synth", icons::PLUS, "+10k strokes", th).on_click(cx.listener(|this, _, _, cx| {
                    this.session.synth(&mut this.doc, SYNTH_BATCH);
                    cx.notify();
                })))
                .child(ui::menu_item("clear", icons::CLOSE, "Clear", th).on_click(cx.listener(|this, _, _, cx| {
                    this.session.reset();
                    this.doc = Document::new();
                    this.popover = None;
                    cx.notify();
                })))
        });
        // Nested menus would double the border, so the debug group is a second sibling card.
        div().flex().flex_col().gap_2().child(menu).children(dev)
    }
}
