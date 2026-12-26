use gpui::{Context, Div, ElementId, SharedString, Stateful, Window, div, prelude::*};
use ui::{Theme, icons};

use super::{
    super::{SYNTH_BATCH, TOOL_KEYS, centring_size, visible_center},
    Chrome, Popover,
};
use crate::{
    blocks::{audio, image::ImageFetcher},
    session::Tool,
};

impl Chrome {
    /// Where on screen the open insert menu puts things.
    pub(super) fn insert_point(&self, window: &Window, cx: &Context<Self>) -> [f32; 2] {
        self.insert_at.unwrap_or_else(|| visible_center(window, cx))
    }

    pub(super) fn insert_menu(&self, th: &Theme, cx: &Context<Self>) -> Stateful<Div> {
        // Hidden where the app installs no fetcher.
        let embed = cx.has_global::<ImageFetcher>().then(|| {
            ui::menu_item(
                "insert-embed",
                icons::LINK,
                ui::t!(cx, canvas.insert.embed.label),
                th,
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.popover = Some(Popover::Embed);
                cx.notify();
            }))
        });
        let placed = |id: &'static str, glyph, label: SharedString, tool: Tool| {
            let key = TOOL_KEYS.iter().find(|k| k.0 == tool).map(|k| {
                th.text(div().ml_auto().pl_3(), &th.recipes.menu.shortcut)
                    .child(k.1)
            });
            ui::menu_item(id, glyph, label, th, cx)
                .children(key)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_popover(window, cx);
                    let at = this.insert_at;
                    this.canvas.update(cx, |c, cx| {
                        c.session.insert(&mut c.doc, tool, at);
                        cx.notify();
                    });
                    cx.notify();
                }))
        };
        let page = placed(
            "insert-page",
            icons::PAGE,
            ui::t!(cx, canvas.insert.frame.label),
            Tool::Page,
        );
        let latex = placed(
            "insert-latex",
            icons::SIGMA,
            ui::t!(cx, canvas.insert.latex.label),
            Tool::Latex,
        );
        let menu = ui::menu(th)
            .child(ui::menu_label(th, ui::t!(cx, canvas.insert.title)))
            .child(
                ui::menu_item(
                    "insert-paste",
                    icons::PASTE,
                    ui::t!(cx, canvas.insert.paste.label),
                    th,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_popover(window, cx);
                    let at = this.insert_point(window, cx);
                    this.canvas.update(cx, |c, cx| {
                        c.paste(at, window, cx);
                        cx.notify();
                    });
                    cx.notify();
                })),
            )
            .child(page)
            .children(embed)
            .child(
                ui::menu_item(
                    "insert-image",
                    icons::IMAGE,
                    ui::t!(cx, canvas.insert.importImage),
                    th,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_popover(window, cx);
                    let at = this.insert_point(window, cx);
                    this.canvas
                        .update(cx, |c, cx| c.import_images(at, window, cx));
                    cx.notify();
                })),
            )
            .child(
                ui::menu_item(
                    "import-pdf",
                    icons::IMPORT,
                    ui::t!(cx, canvas.insert.importPdf),
                    th,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_popover(window, cx);
                    let at = this.insert_at;
                    this.canvas.update(cx, |c, cx| {
                        if let Some(g) = c.gpu.as_mut() {
                            g.pdf.import(at, window, cx);
                        }
                        cx.notify();
                    });
                    cx.notify();
                })),
            )
            .child(latex)
            .child(
                ui::menu_item(
                    "insert-audio",
                    icons::MIC,
                    ui::t!(cx, canvas.insert.audio.label),
                    th,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_popover(window, cx);
                    let at = this.insert_at;
                    this.canvas.update(cx, |c, cx| {
                        audio::insert(c, at, centring_size(window, cx));
                        cx.notify();
                    });
                    cx.notify();
                })),
            );
        let dev = cfg!(debug_assertions).then(|| {
            ui::menu(th)
                .child(ui::menu_label(th, "Debug"))
                .child(
                    ui::menu_item("synth", icons::PLUS, "+10k strokes", th, cx).on_click(
                        self.act(|this, _, _| this.session.synth(&mut this.doc, SYNTH_BATCH)),
                    ),
                )
                .child(
                    ui::menu_item("clear", icons::CLOSE, "Clear", th, cx).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.canvas.update(cx, |c, cx| {
                                c.session.clear(&mut c.doc);
                                cx.notify();
                            });
                            this.close_popover(window, cx);
                        }),
                    ),
                )
        });
        let mut items: Vec<(ElementId, SharedString)> = vec![
            ("insert-paste".into(), ui::t!(cx, canvas.insert.paste.label)),
            ("insert-page".into(), ui::t!(cx, canvas.insert.frame.label)),
            ("insert-image".into(), ui::t!(cx, canvas.insert.importImage)),
            ("import-pdf".into(), ui::t!(cx, canvas.insert.importPdf)),
            ("insert-latex".into(), ui::t!(cx, canvas.insert.latex.label)),
            ("insert-audio".into(), ui::t!(cx, canvas.insert.audio.label)),
        ];
        if cx.has_global::<ImageFetcher>() {
            let label = ui::t!(cx, canvas.insert.embed.label);
            items.insert(2, ("insert-embed".into(), label));
        }
        if dev.is_some() {
            items.extend([
                ("synth".into(), "+10k strokes".into()),
                ("clear".into(), "Clear".into()),
            ]);
        }
        let me = cx.entity();
        // Nested menus would double the border, so the debug group is a second sibling card.
        ui::menu_nav(
            div()
                .id("insert-menu")
                .flex()
                .flex_col()
                .gap_2()
                .child(menu)
                .children(dev),
            "insert-menu".into(),
            items,
            cx,
            move |window, cx| me.update(cx, |this, cx| this.close_popover(window, cx)),
        )
    }
}
