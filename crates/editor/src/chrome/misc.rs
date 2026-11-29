use gpui::{AnyElement, App, Bounds, Context, IntoElement, MouseButton, ParentElement, Pixels, Point, Styled, Window, div, point, prelude::*};
use ui::{
    Button, Icon, IconButton, Item, Layout, Menu, Size, Theme, Toolbar, Variant,
    overlay::{self, Kind, Overlay, Place},
    section_label,
};

use super::{Chrome, kit, panels, sample, tools::TOOLS};

pub fn template_bar(name: &str, th: &Theme, cx: &App) -> AnyElement {
    let _ = name;
    let sp = th.space(Layout::get(cx));
    let mut bar = Toolbar::new("canvas.template", "Template fields").child(div().px(sp.sm).child(section_label("Template fields", th)));
    for t in sample::TEMPLATE_TOKENS {
        bar = bar.child(Button::new(format!("canvas.template.{}", t.trim_matches(['{', '}'])), *t).variant(Variant::Secondary).size(Size::Xs).tooltip(
            "Click to insert at the cursor. Filled in when a canvas is created from this template.",
        ));
    }
    div().occlude().max_w_full().child(bar).into_any_element()
}

/// The right-click insert menu, held at `at` and nudged back onto the window.
pub fn context_insert(at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let id = "canvas.context-insert";
    overlay::open(
        window,
        cx,
        Overlay::new(id, Kind::Popover, Place::At(at), move |sheet, _, cx| {
            let th = Theme::get(cx);
            let body = panels::insert(
                "canvas.context-insert.item",
                |key, w, cx| {
                    overlay::close(w, cx, id);
                    if key == "photo" {
                        super::dialogs::camera(w, cx);
                    }
                },
                &th,
            );
            kit::frame(sheet, &id.into(), "Insert", body, cx)
        }),
    );
}

/// A page frame's menu, opened from its header.
pub fn frame_menu(anchor: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    Menu::new("canvas.frame-menu")
        .item(Item::new("rename", "Rename").icon(Icon::Pencil))
        .item(Item::new("add-page", "Add blank page").icon(Icon::FilePlusCorner))
        .item(Item::new("delete-page", "Delete page").icon(Icon::Trash2).destructive())
        .separator()
        .label("Layout")
        .item(Item::new("pages", "Pages").icon(Icon::Files).radio(true))
        .item(Item::new("continuous", "Continuous").icon(Icon::Rows2).radio(false))
        .item(Item::new("columns", "Columns").icon(Icon::Columns2).radio(false))
        .separator()
        .item(Item::new("page-setup", "Page setup").icon(Icon::Settings2).on_select(|w, cx| super::dialogs::page_setup(w, cx)))
        .item(Item::new("export", "Export").icon(Icon::Download).on_select(|w, cx| super::dialogs::export(w, cx)))
        .open_below(anchor, window, cx);
}

impl Chrome {
    /// Quote button under a text selection in an edited PDF; `None` hides it.
    pub fn set_pdf_quote(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        self.pdf_quote = at;
        cx.notify();
    }

    pub(super) fn floating(&mut self, th: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let sp = th.space(Layout::get(cx));
        let mut out = Vec::new();
        if let Some(at) = self.pdf_quote {
            out.push(
                div()
                    .absolute()
                    .left(at.x)
                    .top(at.y)
                    .occlude()
                    .child(Button::new("canvas.pdf-quote", "Quote").icon(Icon::TextQuote).variant(Variant::Default).size(Size::Sm))
                    .into_any_element(),
            );
        }
        if let Some(at) = self.wheel {
            let size = window.viewport_size();
            let r = sp.control_lg * 3.;
            let at = point(at.x.clamp(r + sp.control_lg, size.width - r - sp.control_lg), at.y.clamp(r + sp.control_lg, size.height - r - sp.control_lg));
            let half = sp.control_lg / 2.;
            let mut layer = div().absolute().size_full().occlude().id("canvas.wheel").on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.wheel = None;
                cx.notify();
            }));
            let n = TOOLS.len() as f32;
            for (i, t) in TOOLS.iter().enumerate() {
                let a = std::f32::consts::TAU * i as f32 / n - std::f32::consts::FRAC_PI_2;
                layer = layer.child(
                    div()
                        .absolute()
                        .left(at.x + r * a.cos() - half)
                        .top(at.y + r * a.sin() - half)
                        .child(
                            IconButton::new(format!("canvas.wheel.{}", t.id), t.icon, t.label)
                                .variant(Variant::Secondary)
                                .size(Size::Lg)
                                .selected(self.tool == i)
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.wheel = None;
                                    this.pick_tool(i, w, cx);
                                })),
                        ),
                );
            }
            layer = layer.child(
                div().absolute().left(at.x - half).top(at.y - half).child(IconButton::new("canvas.wheel.close", Icon::X, "Close").variant(Variant::Default).size(Size::Lg).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.wheel = None;
                        cx.notify();
                    },
                ))),
            );
            out.push(layer.into_any_element());
        }
        out
    }
}
