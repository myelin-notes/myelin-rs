use gpui::{Context, Div, ElementId, SharedString, Stateful, Window, div, prelude::*};
use ui::{Theme, icons};

use super::{
    super::{CanvasView, SYNTH_BATCH, TOOL_KEYS, centring_size, visible_center},
    Chrome, Popover,
};
use crate::{
    blocks::{audio, image::ImageFetcher},
    session::Tool,
};

/// Adds an item's thing at a point on screen, or where its kind goes by default.
type Insert = fn(&mut CanvasView, Option<[f32; 2]>, &mut Window, &mut Context<CanvasView>);

struct Item {
    id: &'static str,
    glyph: &'static str,
    label: SharedString,
    /// The tool that places it, whose key the menu shows.
    tool: Option<Tool>,
    /// `None` opens the address composer instead.
    insert: Option<Insert>,
}

fn items(cx: &Context<Chrome>) -> Vec<Item> {
    let item = |id, glyph, label, insert: Insert| Item {
        id,
        glyph,
        label,
        tool: None,
        insert: Some(insert),
    };
    let mut items = vec![
        item(
            "insert-paste",
            icons::PASTE,
            ui::t!(cx, canvas.insert.paste.label),
            |c, at, window, cx| {
                let at = at.unwrap_or_else(|| visible_center(window, cx));
                c.paste(at, window, cx)
            },
        ),
        Item {
            tool: Some(Tool::Page),
            ..item(
                "insert-page",
                icons::PAGE,
                ui::t!(cx, canvas.insert.frame.label),
                |c, at, _, _| c.session.insert(&mut c.doc, Tool::Page, at),
            )
        },
    ];
    // Left out where the app installs no fetcher.
    if cx.has_global::<ImageFetcher>() {
        items.push(Item {
            id: "insert-embed",
            glyph: icons::LINK,
            label: ui::t!(cx, canvas.insert.embed.label),
            tool: None,
            insert: None,
        });
    }
    items.extend([
        item(
            "insert-image",
            icons::IMAGE,
            ui::t!(cx, canvas.insert.importImage),
            |c, at, window, cx| {
                let at = at.unwrap_or_else(|| visible_center(window, cx));
                c.import_images(at, window, cx)
            },
        ),
        item(
            "import-pdf",
            icons::IMPORT,
            ui::t!(cx, canvas.insert.importPdf),
            |c, at, window, cx| {
                if let Some(g) = c.gpu.as_mut() {
                    g.pdf.import(at, window, cx);
                }
            },
        ),
        Item {
            tool: Some(Tool::Latex),
            ..item(
                "insert-latex",
                icons::SIGMA,
                ui::t!(cx, canvas.insert.latex.label),
                |c, at, _, _| c.session.insert(&mut c.doc, Tool::Latex, at),
            )
        },
        item(
            "insert-audio",
            icons::MIC,
            ui::t!(cx, canvas.insert.audio.label),
            |c, at, window, cx| audio::insert(c, at, centring_size(window, cx)),
        ),
    ]);
    items
}

impl Chrome {
    /// `at` is where on screen things go, if the menu was opened at a point.
    pub(super) fn insert_menu(
        &self,
        at: Option<[f32; 2]>,
        th: &Theme,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let entries = items(cx);
        let mut items: Vec<(ElementId, SharedString)> = entries
            .iter()
            .map(|e| (e.id.into(), e.label.clone()))
            .collect();
        let menu = ui::menu(th)
            .child(ui::menu_label(th, ui::t!(cx, canvas.insert.title)))
            .children(entries.into_iter().map(|e| {
                let key = TOOL_KEYS.iter().find(|k| Some(k.0) == e.tool).map(|k| {
                    th.text(div().ml_auto().pl_3(), &th.recipes.menu.shortcut)
                        .child(k.1)
                });
                ui::menu_item(e.id, e.glyph, e.label, th, cx)
                    .children(key)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.notify();
                        let Some(insert) = e.insert else {
                            this.popover = Some(Popover::Embed(at));
                            return;
                        };
                        this.close_popover(window, cx);
                        this.canvas.update(cx, |c, cx| {
                            insert(c, at, window, cx);
                            cx.notify();
                        });
                    }))
            }));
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
