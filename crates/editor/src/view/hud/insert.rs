use gpui::{Context, Div, div, prelude::*};
use ui::{Theme, icons};

use super::{super::SYNTH_BATCH, Chrome};
use crate::blocks::audio;

impl Chrome {
    pub(super) fn insert_menu(&self, th: &Theme, cx: &Context<Self>) -> Div {
        let menu = ui::menu(th)
            .child(ui::menu_label(th, ui::t!(cx, canvas.insert.title)))
            .child(ui::menu_item("import-pdf", icons::IMPORT, ui::t!(cx, canvas.insert.importPdf), th, cx).on_click(cx.listener(|this, _, window, cx| {
                this.popover = None;
                this.canvas.update(cx, |c, cx| {
                    if let Some(g) = c.gpu.as_mut() {
                        g.pdf.import(window, cx);
                    }
                    cx.notify();
                });
                cx.notify();
            })))
            .child(ui::menu_item("insert-audio", icons::MIC, ui::t!(cx, canvas.insert.audio.label), th, cx).on_click(cx.listener(|this, _, window, cx| {
                this.popover = None;
                this.canvas.update(cx, |c, cx| {
                    let vp = window.viewport_size();
                    audio::insert(c, [vp.width.as_f32(), vp.height.as_f32()]);
                    cx.notify();
                });
                cx.notify();
            })));
        let dev = cfg!(debug_assertions).then(|| {
            ui::menu(th)
                .child(ui::menu_label(th, "Debug"))
                .child(ui::menu_item("synth", icons::PLUS, "+10k strokes", th, cx).on_click(self.act(|this, _, _| this.session.synth(&mut this.doc, SYNTH_BATCH))))
                .child(ui::menu_item("clear", icons::CLOSE, "Clear", th, cx).on_click(cx.listener(|this, _, _, cx| {
                    this.canvas.update(cx, |c, cx| {
                        c.session.clear(&mut c.doc);
                        cx.notify();
                    });
                    this.popover = None;
                    cx.notify();
                })))
        });
        // Nested menus would double the border, so the debug group is a second sibling card.
        div().flex().flex_col().gap_2().child(menu).children(dev)
    }
}
