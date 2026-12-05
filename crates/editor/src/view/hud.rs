use std::{cell::RefCell, rc::Rc};

use gpui::{Bounds, ColorExt as _, Context, CursorStyle, Div, Pixels, Stateful, Window, canvas, div, prelude::*, px};
use ui::{Layout, Theme, icons};

mod insert;
mod layers;
mod pen;

pub(super) use pen::PenUi;

use super::CanvasView;
use crate::session::{Handle, SELECT_PAD_PX, Tool};

const HANDLE_PX: f32 = 8.0;
const HANDLE_GRAB_PX: f32 = 20.0;
const OUTLINE_PX: f32 = 1.5;
pub(super) const PANEL_WIDTH: f32 = 208.0;
const RAIL_EDGE_PX: f32 = 24.0;
const STATUS_EDGE_PX: f32 = 16.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Popover {
    Insert,
    Layers,
    Pen,
}

/// Screen rects of the HUD groups, so pen and touch samples that land on them don't draw.
#[derive(Clone, Default)]
pub(super) struct Rects(Rc<RefCell<Vec<Bounds<Pixels>>>>);

impl Rects {
    pub(super) fn begin_frame(&self) {
        self.0.borrow_mut().clear();
    }

    pub(super) fn hit(&self, p: [f32; 2]) -> bool {
        let at = gpui::point(px(p[0]), px(p[1]));
        self.0.borrow().iter().any(|b| b.contains(&at))
    }

    fn track(&self, group: Div) -> Div {
        let rects = self.0.clone();
        group.child(canvas(move |bounds, _, _| rects.borrow_mut().push(bounds), |_, _, _, _| {}).absolute().size_full())
    }
}

fn cursor(h: Handle) -> CursorStyle {
    match h {
        Handle::TopLeft | Handle::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        Handle::TopRight | Handle::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
        Handle::Left | Handle::Right => CursorStyle::ResizeLeftRight,
        Handle::Top | Handle::Bottom => CursorStyle::ResizeUpDown,
    }
}

impl CanvasView {
    pub(super) fn selection(&self, th: &Theme) -> Option<Div> {
        let (_, r) = self.session.selected_rect(&self.doc)?;
        let (o, z) = (self.session.camera.offset, self.session.camera.zoom);
        let rect = [(r[0] + o[0]) * z, (r[1] + o[1]) * z, r[2] * z, r[3] * z];
        let p = &th.tokens.palette;
        let pad = SELECT_PAD_PX;
        let mut outline = div()
            .absolute()
            .left(px(rect[0] - pad))
            .top(px(rect[1] - pad))
            .w(px(rect[2] + 2.0 * pad))
            .h(px(rect[3] + 2.0 * pad))
            .rounded(th.tokens.radius.xs)
            .border(px(OUTLINE_PX))
            .border_color(p.selection);
        if self.session.editing().is_none() {
            outline = outline.bg(p.tag.opacity(if th.dark { 0.2 } else { 0.15 }));
        }
        let handles = self.session.handles(&self.doc).iter().map(|&h| {
            let [x, y] = h.position(rect, pad);
            let grab = HANDLE_GRAB_PX;
            div().absolute().left(px(x - grab / 2.0)).top(px(y - grab / 2.0)).size(px(grab)).flex().items_center().justify_center().cursor(cursor(h)).child(
                div().size(px(HANDLE_PX)).rounded(px(2.)).bg(p.card).border(px(OUTLINE_PX)).border_color(p.selection),
            )
        });
        Some(div().absolute().size_full().child(outline).children(handles))
    }

    pub(super) fn selection_bar(&self, th: &Theme, layout: Layout, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let ui = self.session.anchor_ui(&self.doc)?;
        let (_, r) = self.session.selected_rect(&self.doc)?;
        let (o, z) = (self.session.camera.offset, self.session.camera.zoom);
        let (x, below, above) = ((r[0] + o[0]) * z, (r[1] + r[3] + o[1]) * z + SELECT_PAD_PX + 8.0, (r[1] + o[1]) * z - SELECT_PAD_PX - 8.0);
        let bar_h = th.space(layout).control.as_f32() + th.recipes.toolbar.pad.as_f32() * 2.0;
        let flip = below + bar_h > window.viewport_size().height.as_f32() && above > bar_h;
        let anchor = ui::label_button("anchor", if ui.anchored { "Unlink" } else { "Anchor" }, ui.anchored, th, layout)
            .when(!ui.anchored && !ui.can_anchor, |b| b.opacity(0.4))
            .on_click(cx.listener(|this, _, _, cx| {
                this.session.toggle_anchor(&mut this.doc);
                cx.notify();
            }));
        let space = ui::label_button("anchor-space", if ui.makes_space { "Space: on" } else { "Space: off" }, ui.makes_space, th, layout).on_click(cx.listener(|this, _, _, cx| {
            this.session.toggle_space(&mut this.doc);
            cx.notify();
        }));
        let bar = ui::bar(th, false).relative().child(anchor).when(ui.anchored, |b| b.child(space));
        let bar = self.hud.track(bar);
        let at = div().absolute().left(px(x));
        Some(if flip { at.bottom(px(window.viewport_size().height.as_f32() - above)).child(bar) } else { at.top(px(below)).child(bar) })
    }

    fn tool_button(&self, th: &Theme, layout: Layout, tool: Tool, glyph: &'static str, label: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        ui::tool_button(("tool", tool as usize), label, glyph, self.session.tool == tool, th, layout)
            .tooltip(ui::tip(label, None))
            .on_click(cx.listener(move |this, _, _, cx| {
                if tool == Tool::Pen && this.session.tool == Tool::Pen {
                    return this.toggle_popover(Popover::Pen, cx);
                }
                this.popover = None;
                this.session.set_tool(tool);
                cx.notify();
            }))
    }

    fn toggle_popover(&mut self, p: Popover, cx: &mut Context<Self>) {
        self.popover = if self.popover == Some(p) { None } else { Some(p) };
        cx.notify();
    }

    /// The tool rail with its popovers: a column on the left, a row along the bottom on phones.
    pub(super) fn rail(&self, th: &Theme, layout: Layout, window: &Window, cx: &mut Context<Self>) -> Div {
        let vertical = !layout.phone();
        let insert = ui::tool_button("insert", "Insert", icons::PLUS, self.popover == Some(Popover::Insert), th, layout)
            .tooltip(ui::tip("Insert", None))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_popover(Popover::Insert, cx)));
        let layers = ui::tool_button("layers-toggle", "Layers", icons::LAYERS, self.popover == Some(Popover::Layers), th, layout)
            .tooltip(ui::tip("Layers", None))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_popover(Popover::Layers, cx)));
        let bar = ui::bar(th, vertical)
            .child(insert)
            .child(ui::divider(th, vertical))
            .child(self.tool_button(th, layout, Tool::Select, icons::POINTER, "Select", cx))
            .child(self.tool_button(th, layout, Tool::Pen, icons::PEN, "Pen", cx))
            .child(self.tool_button(th, layout, Tool::Text, icons::TEXT, "Text", cx))
            .child(self.tool_button(th, layout, Tool::Latex, icons::SIGMA, "LaTeX", cx))
            .child(self.tool_button(th, layout, Tool::Page, icons::PAGE, "Page", cx))
            .child(ui::divider(th, vertical))
            .child(layers);
        let panel = self.popover.map(|p| {
            let panel = match p {
                Popover::Insert => self.insert_menu(th, cx),
                Popover::Layers => self.layers_panel(th, layout, cx),
                Popover::Pen => div().child(self.pen_panel(th, layout, window, cx)),
            };
            let anchor = div().absolute().child(self.hud.track(panel));
            if vertical { anchor.top_0().left_full().ml_2() } else { anchor.bottom_full().left_0().mb_2() }
        });
        let rail = div().relative().child(self.hud.track(bar)).children(panel);
        let insets = self.insets.effective();
        if vertical {
            div().absolute().top(insets.top).bottom(insets.bottom).left(px(RAIL_EDGE_PX)).flex().items_center().child(rail)
        } else {
            div().absolute().left_0().right_0().bottom(insets.bottom + px(12.)).flex().justify_center().child(rail)
        }
    }
    pub(super) fn status(&self, th: &Theme, layout: Layout, window: &Window, cx: &mut Context<Self>) -> Div {
        let locked = self.session.zoom_locked;
        let zoom = th.text(div(), &th.recipes.text.caption).child(format!("{:.0}%", self.session.camera.zoom * 100.0));
        let pill = ui::bar(th, false)
            .gap_1()
            .pr_3()
            .child(
                ui::mini_button("fit", "Fit content", icons::CROSSHAIR, false, th, layout).tooltip(ui::tip("Fit content", None)).on_click(cx.listener(|this, _, window, cx| {
                    let v = window.viewport_size();
                    this.session.fit_content(&this.doc, [v.width.as_f32(), v.height.as_f32()]);
                    cx.notify();
                })),
            )
            .child(
                ui::mini_button("zoom-lock", "Lock zoom", if locked { icons::LOCK } else { icons::UNLOCK }, locked, th, layout)
                    .tooltip(ui::tip(if locked { "Unlock zoom" } else { "Lock zoom" }, None))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session.zoom_locked = !this.session.zoom_locked;
                        cx.notify();
                    })),
            )
            .child(zoom.when(locked, |d| d.opacity(0.6)));
        let dev = cfg!(debug_assertions).then(|| {
            let mono = th.text(div(), &th.recipes.text.mono).text_size(th.tokens.text.caption);
            ui::float(th).px_3().py_2().max_w(px((window.viewport_size().width.as_f32() - 2.0 * STATUS_EDGE_PX).max(120.0))).child(mono.child(self.stats_text()))
        });
        // On phones the bottom edge is the rail's, so the status moves to the top corner.
        let col = div().flex().flex_col().items_end().gap_2().children(dev).child(self.hud.track(pill));
        let insets = self.insets.effective();
        let at = div().absolute().right(px(STATUS_EDGE_PX));
        if layout.phone() { at.top(insets.top + px(12.)).child(col) } else { at.bottom(insets.bottom + px(12.)).child(col) }
    }
}
