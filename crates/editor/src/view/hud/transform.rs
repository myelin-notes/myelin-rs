use gpui::Role;
use gpui::{
    Bounds, CursorStyle, PathBuilder, Pixels, SharedString, Window, canvas, div, prelude::*, px,
};
use ui::{Layout, Theme};

use super::{Chrome, HANDLE_GRAB_PX, HANDLE_PX, OUTLINE_PX};
use crate::session::{LATEX_SIZE, LATEX_STEP, Outline, SELECT_PAD_PX};
use crate::view::CanvasView;

/// The dashed box, handles and rotate knob of the selection.
pub(super) fn selection(
    c: &CanvasView,
    outline: Outline,
    th: &Theme,
    cx: &gpui::App,
) -> Vec<gpui::AnyElement> {
    let (o, z) = (c.session.camera.offset, c.session.camera.zoom);
    let screen = move |p: [f32; 2]| [(p[0] + o[0]) * z, (p[1] + o[1]) * z];
    let selection = th.tokens.palette.selection;
    let card = th.tokens.palette.card;
    let pad = SELECT_PAD_PX / z;
    let mut out = Vec::new();
    let turned = outline.affine.filter(|a| {
        let [ax, ..] = a.linear();
        a.linear()[1] != 0.0 || ax < 0.0
    });
    if turned.is_some() {
        let quad = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
            .map(|f| screen(outline.point(f, pad)));
        out.push(line(quad.to_vec(), true, selection));
    } else {
        let [x, y, w, h] = outline
            .affine
            .map_or(outline.rect, |a| a.bounds(outline.rect));
        let [x, y] = screen([x, y]);
        out.push(
            div()
                .absolute()
                .left(px(x - SELECT_PAD_PX))
                .top(px(y - SELECT_PAD_PX))
                .w(px(w * z + 2.0 * SELECT_PAD_PX))
                .h(px(h * z + 2.0 * SELECT_PAD_PX))
                .rounded(px(6.))
                .border(px(OUTLINE_PX))
                .border_dashed()
                .border_color(selection)
                .into_any_element(),
        );
    }
    let dot = move |[x, y]: [f32; 2], cursor: CursorStyle, round: bool| {
        let dot = div()
            .size(px(HANDLE_PX))
            .bg(card)
            .border(px(OUTLINE_PX))
            .border_color(selection);
        div()
            .absolute()
            .left(px(x - HANDLE_GRAB_PX / 2.0))
            .top(px(y - HANDLE_GRAB_PX / 2.0))
            .size(px(HANDLE_GRAB_PX))
            .flex()
            .items_center()
            .justify_center()
            .cursor(cursor)
            .child(if round {
                dot.rounded_full()
            } else {
                dot.rounded(px(2.))
            })
    };
    for &h in c.session.handles(&c.doc) {
        let (at, inner) = (outline.handle(h, pad), outline.handle(h, 0.0));
        let cursor = cursor([at[0] - inner[0], at[1] - inner[1]]);
        out.push(dot(screen(at), cursor, false).into_any_element());
    }
    if let Some((stem, knob)) = c.session.rotate_knob(&c.doc) {
        out.push(line(vec![screen(stem), screen(knob)], false, selection));
        let [x, y] = screen(knob);
        out.push(
            ui::named(
                dot([x, y], CursorStyle::OpenHand, true),
                Role::Button,
                "rotate-handle",
                ui::t!(cx, canvas.selectionToolbar.rotate),
            )
            .into_any_element(),
        );
    }
    let points = c.session.point_handles(&c.doc).into_iter();
    out.extend(
        points.map(|p| dot(screen(p), CursorStyle::PointingHand, true).into_any_element()),
    );
    out
}

/// The resize cursor for a handle that pushes toward `out`.
fn cursor([x, y]: [f32; 2]) -> CursorStyle {
    let octant = (y.atan2(x) / std::f32::consts::FRAC_PI_4).round() as i32;
    match octant.rem_euclid(4) {
        0 => CursorStyle::ResizeLeftRight,
        1 => CursorStyle::ResizeUpLeftDownRight,
        2 => CursorStyle::ResizeUpDown,
        _ => CursorStyle::ResizeUpRightDownLeft,
    }
}

fn line(points: Vec<[f32; 2]>, closed: bool, color: gpui::Hsla) -> gpui::AnyElement {
    let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, _: &mut gpui::App| {
        let at =
            |p: &[f32; 2]| gpui::point(bounds.origin.x + px(p[0]), bounds.origin.y + px(p[1]));
        let mut path = PathBuilder::stroke(px(OUTLINE_PX)).dash_array(&[px(6.), px(4.)]);
        path.move_to(at(&points[0]));
        points[1..].iter().for_each(|p| path.line_to(at(p)));
        if closed {
            path.close();
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    };
    div()
        .absolute()
        .size_full()
        .child(canvas(|_, _, _| (), paint).absolute().size_full())
        .into_any_element()
}

impl Chrome {
    /// The font size stepper shown for a selected formula.
    pub(super) fn latex_controls(
        &self,
        c: &CanvasView,
        th: &Theme,
        layout: Layout,
        live: bool,
        cx: &gpui::App,
    ) -> Option<[gpui::AnyElement; 3]> {
        let size = c.session.latex_size(&c.doc)?;
        let locked = c.session.selected_lock(&c.doc).is_some_and(|(_, l)| l);
        let step = |id: &'static str, label: SharedString, glyph: &'static str, to: f32| {
            let disabled = !live || locked || !LATEX_SIZE.contains(&to);
            let button =
                ui::bar_button(id, label.clone(), None, false, disabled, None, th, layout)
                    .child(glyph)
                    .tooltip(ui::tip(label, None));
            if disabled {
                return button.into_any_element();
            }
            button
                .on_click(
                    self.act(move |this, _, _| this.session.set_latex_size(&mut this.doc, to)),
                )
                .into_any_element()
        };
        let label = ui::t!(cx, canvas.toolOptions.fontSize);
        let value = ui::named(div(), Role::Label, "latex-size", label)
            .child(ui::controls::value_readout(th, format!("{size:.0}")));
        Some([
            step(
                "latex-smaller",
                ui::t!(cx, canvas.toolOptions.decreaseFontSize),
                "\u{2212}",
                size - LATEX_STEP,
            ),
            value.into_any_element(),
            step(
                "latex-larger",
                ui::t!(cx, canvas.toolOptions.increaseFontSize),
                "+",
                size + LATEX_STEP,
            ),
        ])
    }
}
