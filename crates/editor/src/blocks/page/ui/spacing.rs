use gpui::{
    App, ColorExt as _, Entity, Hsla, MouseButton, Role, SharedString, div, prelude::*, px,
};
use myelin_core::{block::LineSpacing, doc::Document};

use super::{PageEditor, panel};

pub(crate) const SPACINGS: [LineSpacing; 4] = [
    LineSpacing::Compact,
    LineSpacing::Normal,
    LineSpacing::Relaxed,
    LineSpacing::Double,
];

pub(crate) fn label(spacing: LineSpacing, cx: &App) -> SharedString {
    match spacing {
        LineSpacing::Compact => ui::t!(cx, canvas.textFormatting.lineSpacingCompact),
        LineSpacing::Normal => ui::t!(cx, canvas.textFormatting.lineSpacingNormal),
        LineSpacing::Relaxed => ui::t!(cx, canvas.textFormatting.lineSpacingRelaxed),
        LineSpacing::Double => ui::t!(cx, canvas.textFormatting.lineSpacingDouble),
    }
}

/// A text entry that leaves the page's focus and selection where they are.
fn entry(
    id: SharedString,
    label: SharedString,
    on: bool,
    ink: Hsla,
    run: impl Fn(&mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    ui::named(div(), Role::Button, id, label.clone())
        .aria_selected(on)
        .px(px(7.0))
        .py(px(3.0))
        .rounded(px(5.0))
        .text_size(px(13.0))
        .text_color(ink)
        .when(on, |b| b.bg(ink.opacity(0.15)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| run(cx))
        .child(label)
}

impl PageEditor {
    /// The selection toolbar's line spacing button and its choices.
    pub(super) fn spacing_control(
        &self,
        entity: &Entity<Self>,
        doc: &Document,
        ink: Hsla,
        paper: Hsla,
        cx: &App,
    ) -> gpui::Div {
        let toggle = entity.clone();
        let button = entry(
            "page-spacing".into(),
            ui::t!(cx, canvas.textFormatting.lineSpacing),
            self.spacing_open.get(),
            ink,
            move |cx| {
                toggle.update(cx, |s, cx| {
                    s.spacing_open.set(!s.spacing_open.get());
                    s.with_doc(cx, |_, _| {});
                });
            },
        );
        let current = self.ed.line_spacing(doc);
        let menu = self.spacing_open.get().then(|| {
            panel(ink, paper, 8.0)
                .top_full()
                .right_0()
                .mt(px(4.0))
                .p(px(4.0))
                .flex()
                .flex_col()
                .children(SPACINGS.map(|spacing| {
                    let e = entity.clone();
                    entry(
                        format!("page-spacing-{}", spacing.as_str()).into(),
                        label(spacing, cx),
                        current == Some(spacing),
                        ink,
                        move |cx| {
                            e.update(cx, |s, cx| {
                                s.spacing_open.set(false);
                                s.command(cx, |ed, doc| ed.set_line_spacing(doc, spacing));
                            });
                        },
                    )
                }))
        });
        div().relative().child(button).children(menu)
    }
}
