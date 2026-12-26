//! The resize handle of a figure's picture.

use gpui::{
    App, ColorExt, Context, Entity, MouseButton, Role, SharedString, div, prelude::*, px,
};
use myelin_core::{doc::Document, node::MIN_FIGURE_WIDTH};

use super::{
    input::PageEdit,
    layout::{Laid, ObjKind},
    para::Widget,
    ui::PageEditor,
};

#[derive(Clone, Copy)]
pub(super) struct Resize {
    node: myelin_core::block::Id,
    /// The picture's centre and the column width, in frame units.
    center: f32,
    column: f32,
    /// Height over width of the picture.
    ratio: f32,
    pub width: f32,
}

/// The pin's `widthFromPointer`: the picture stays centred, so its edge is half its width out.
fn width_at(x: f32, center: f32, column: f32) -> f32 {
    let width = (2.0 * (x - center).abs() / column).clamp(MIN_FIGURE_WIDTH, 1.0);
    (width * 1000.0).round() / 1000.0
}

/// Every figure picture as (node, rect, column width).
fn pictures(laid: &Laid, margin: f32) -> impl Iterator<Item = (usize, [f32; 4], f32)> {
    laid.objects.iter().filter_map(move |o| {
        let p = laid.paras.get(o.node)?;
        let figure = matches!(p.widget, Some(Widget::Figure { .. }));
        let shown = o.at.is_none() && matches!(o.kind, ObjKind::Image(_));
        let column = laid.width - 2.0 * margin - p.indent;
        (figure && shown && o.sized && column > 0.0).then_some((o.node, o.rect, column))
    })
}

impl PageEdit {
    fn margin(&self, doc: &Document) -> f32 {
        match doc.find_block(self.id).map(|(_, b)| &b.kind) {
            Some(myelin_core::block::BlockKind::Page(p)) => p.margin,
            _ => 0.0,
        }
    }

    /// Writes the dragged width as one undo step.
    fn end_figure(&mut self, doc: &mut Document, drag: Resize) {
        let Some(node) = self.nodes(doc).iter().position(|n| n.id == drag.node) else {
            return;
        };
        doc.page_undo_boundary(self.id);
        doc.set_figure_width(self.id, node, Some(drag.width));
        doc.page_undo_boundary(self.id);
        self.seen = doc.blocks_rev();
    }
}

impl PageEditor {
    pub(super) fn drag_figure(&mut self, x: f32, cx: &mut Context<Self>) {
        if let Some(r) = &mut self.figure {
            r.width = width_at(x, r.center, r.column);
            cx.notify();
        }
    }

    pub(super) fn drop_figure(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.figure.take() {
            self.command(cx, |ed, doc| ed.end_figure(doc, drag));
        }
    }

    /// A handle at each picture's lower right corner, with the new size outlined while it is dragged.
    pub(super) fn figure_handles(
        &self,
        entity: &Entity<Self>,
        doc: &Document,
        ink: gpui::Hsla,
        cx: &App,
    ) -> Vec<gpui::AnyElement> {
        let Some(laid) = self.ed.laid.as_ref() else {
            return Vec::new();
        };
        let z = self.zoom;
        let mut out = Vec::new();
        for (node, rect, column) in pictures(laid, self.ed.margin(doc)) {
            let Some(id) = self.ed.nodes(doc).get(node).map(|n| n.id) else {
                continue;
            };
            let [x, y, w, h] = rect;
            let drag = Resize {
                node: id,
                center: x + w / 2.0,
                column,
                ratio: h / w.max(1.0),
                width: (w / column).min(1.0),
            };
            if let Some(r) = self.figure.filter(|r| r.node == id) {
                let w = r.width * r.column;
                let at = self.to_window([r.center - w / 2.0, y]);
                out.push(
                    div()
                        .absolute()
                        .left(at.x)
                        .top(at.y)
                        .w(px(w * z))
                        .h(px(w * r.ratio * z))
                        .border_1()
                        .border_color(ink.opacity(0.6))
                        .into_any_element(),
                );
            }
            let at = self.to_window([x + w, y + h]);
            let e = entity.clone();
            out.push(
                ui::named(
                    div(),
                    Role::Splitter,
                    SharedString::from(format!("figure-resize-{node}")),
                    ui::t!(cx, canvas.selectionToolbar.resizeImage),
                )
                .absolute()
                .left(at.x - px(7.0))
                .top(at.y - px(7.0))
                .size(px(14.0))
                .rounded(px(3.0))
                .bg(ink.opacity(0.5))
                .cursor_nwse_resize()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    e.update(cx, |s, cx| {
                        s.figure = Some(drag);
                        cx.notify();
                    });
                })
                .into_any_element(),
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_width_is_twice_the_pointers_distance_from_the_centre_within_bounds() {
        assert_eq!(width_at(350.0, 200.0, 400.0), 0.75);
        assert_eq!(width_at(50.0, 200.0, 400.0), 0.75);
        assert_eq!(width_at(200.0, 200.0, 400.0), MIN_FIGURE_WIDTH);
        assert_eq!(width_at(900.0, 200.0, 400.0), 1.0);
    }
}
