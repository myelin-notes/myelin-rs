use std::rc::Rc;

use gpui::{App, ColorExt, Context, Window, div, prelude::*, px};
use myelin_core::{
    block::{BlockId, BlockKind},
    doc::ElementHandle,
    node::{MarkEdit, Marks},
};
use ui::{Theme, color_picker::srgb};

use super::CanvasView;
use crate::{
    blocks::text::controls::{BOX_COLORS, BOX_FONTS, Controls, TextEdit, button},
    keybinds::Action,
    palette::{self, Palette, SwatchTool},
    session::Tool,
};

/// Where the app keeps the text tool's options; the editor calls it after each change.
pub struct TextStore(pub fn(&serde_json::Value, &mut App));

impl gpui::Global for TextStore {}

impl CanvasView {
    /// The text box the bar styles: the one being edited, else the selected one.
    fn styled_box(&self) -> Option<BlockId> {
        let id = self.session.editing().or(match self.session.selected {
            Some(ElementHandle::Block(id)) => Some(id),
            _ => None,
        })?;
        let (_, el) = self.doc.find_block(id)?;
        let text = matches!(el.kind, BlockKind::Text { .. });
        (text && !self.doc.is_locked(&ElementHandle::Block(id))).then_some(id)
    }

    fn box_selection(&self, id: BlockId, cx: &App) -> Option<std::ops::Range<usize>> {
        self.edit.selection(id, cx)
    }

    /// Box values, overridden by those of the first selected run.
    fn box_marks(&self, id: BlockId, cx: &App) -> Marks {
        let face = self.doc.text_face(id);
        let mut marks = Marks::default();
        (marks.bold, marks.italic) = (face.bold, face.italic);
        let Some(range) = self.box_selection(id, cx) else {
            return marks;
        };
        let mut end = 0;
        let runs = self.doc.text_block_runs(id).unwrap_or_default();
        let Some((_, run)) = runs.into_iter().find(|(t, _)| {
            end += t.len();
            end > range.start
        }) else {
            return marks;
        };
        marks.bold = run.bold || face.bold && !run.unbold;
        marks.italic = run.italic || face.italic && !run.unitalic;
        marks.extra = run.extra;
        marks
    }

    fn style_box(&mut self, id: BlockId, edit: MarkEdit, cx: &mut Context<Self>) {
        self.doc.canvas_undo_boundary();
        match self.box_selection(id, cx) {
            Some(range) => self.doc.format_text_block(id, range, &edit),
            None => self.doc.style_text_block(id, &edit),
        };
        self.doc.canvas_undo_boundary();
        cx.notify();
    }

    pub(super) fn toggle_box(&mut self, action: Action, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.styled_box() else {
            return false;
        };
        let marks = self.box_marks(id, cx);
        let edit = match action {
            Action::Bold => MarkEdit::Bold(!marks.bold),
            _ => MarkEdit::Italic(!marks.italic),
        };
        self.style_box(id, edit, cx);
        true
    }

    fn apply_text_edit(&mut self, edit: TextEdit, cx: &mut Context<Self>) {
        if let Some(id) = self.styled_box() {
            let edit = match edit {
                TextEdit::Bold(on) => MarkEdit::Bold(on),
                TextEdit::Italic(on) => MarkEdit::Italic(on),
                TextEdit::Underline(_) => return,
                TextEdit::Family(f) => MarkEdit::Family(f.map(|f| f.to_string().into())),
                TextEdit::Size(s) => MarkEdit::Size(Some(s)),
                TextEdit::Color(rgb) => {
                    let slot = rgb.map(|rgb| palette::declare(&mut self.doc, rgb));
                    MarkEdit::Color(Some(slot.unwrap_or(0)))
                }
            };
            return self.style_box(id, edit, cx);
        }
        let style = &mut self.session.text_style;
        match edit {
            TextEdit::Family(Some(f)) => style.family = f.to_string(),
            TextEdit::Size(size) => style.size = size,
            TextEdit::Color(rgb) => style.color = rgb,
            _ => return,
        }
        let stored = style.to_json();
        if let Some(store) = cx.try_global::<TextStore>() {
            (store.0)(&stored, cx);
        }
        cx.notify();
    }

    /// Above the styled box, or at the top of the view for the text tool's defaults.
    pub(super) fn text_bar(
        &self,
        th: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let target = self.styled_box();
        if target.is_none() && self.session.tool != Tool::Text {
            return None;
        }
        let ink_rgb = palette::ink(th);
        let (ink, paper) = (th.tokens.palette.fg, th.tokens.palette.page);
        let style = &self.session.text_style;
        let (family, size, shown, marks) = match target.and_then(|id| {
            let (_, el) = self.doc.find_block(id)?;
            let BlockKind::Text { size, color, .. } = el.kind else {
                return None;
            };
            Some((id, size, color, self.session.block_rect(el)))
        }) {
            Some((id, size, color, _)) => {
                let marks = self.box_marks(id, cx);
                let extra = marks.extra();
                let face = self.doc.text_face(id);
                let family = extra.family.clone().or(face.family);
                let color = extra.color.map_or(color, u32::from);
                let rgb = Palette::of(&self.doc).rgb(color as u8, ink_rgb);
                let size = extra.size.unwrap_or(size.round() as u16);
                (family.map(|f| f.to_string()), size, srgb(rgb), Some(marks))
            }
            None => (
                Some(style.family.clone()),
                style.size,
                srgb(style.color.unwrap_or(ink_rgb)),
                None,
            ),
        };
        let view = cx.entity();
        let run: Rc<dyn Fn(TextEdit, &mut Window, &mut App)> = Rc::new(move |edit, _, cx| {
            view.update(cx, |view, cx| view.apply_text_edit(edit, cx))
        });
        let mut bar = div()
            .id("text-bar")
            .occlude()
            .flex()
            .gap(px(2.0))
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(paper)
            .border_1()
            .border_color(ink.opacity(0.15));
        if let Some(marks) = marks {
            let toggle = |id: &'static str, text: &'static str, label, on, edit: TextEdit| {
                let run = run.clone();
                button(id, label, text, on, ink, move |w, cx| {
                    run(edit.clone(), w, cx)
                })
            };
            let bold = ui::t!(cx, canvas.textFormatting.bold);
            let italic = ui::t!(cx, canvas.textFormatting.italic);
            bar = bar
                .child(toggle(
                    "text-bold",
                    "B",
                    bold,
                    marks.bold,
                    TextEdit::Bold(!marks.bold),
                ))
                .child(toggle(
                    "text-italic",
                    "I",
                    italic,
                    marks.italic,
                    TextEdit::Italic(!marks.italic),
                ));
        }
        let saved = self.session.swatches.list(SwatchTool::Text);
        let colors = std::iter::once((None, srgb(ink_rgb)))
            .chain(
                BOX_COLORS
                    .into_iter()
                    .chain(saved)
                    .map(|c| (Some(c), srgb(c))),
            )
            .collect();
        let controls = Controls {
            family: family.unwrap_or_else(|| "sans-serif".into()).into(),
            fonts: BOX_FONTS
                .iter()
                .map(|f| ((*f).into(), Some((*f).into())))
                .collect(),
            size,
            sizes: (12, 72, 2),
            color: shown,
            colors,
            menu: self.text_menu.clone(),
            ink,
            paper,
        };
        let bar = controls.append_to(bar, cx, run);
        let z = self.session.camera.zoom;
        let o = self.session.camera.offset;
        let at = target.and_then(|id| {
            let block = self.doc.find_block(id)?.1;
            let rect = self.session.block_rect(block);
            let affine = self.session.block_affine(block);
            let rect = affine.map_or(rect, |a| a.bounds(rect));
            Some([(rect[0] + o[0]) * z, (rect[1] + o[1]) * z])
        });
        let area = self.area(window).shown;
        Some(match at {
            Some([x, y]) => div()
                .absolute()
                .left(px(x.max(area.min[0] + 4.0)))
                .top(px((y - 40.0).max(area.min[1] + 4.0)))
                .child(bar),
            None => div()
                .absolute()
                .top(px(area.min[1] + 8.0))
                .left(px(area.min[0]))
                .w(px(area.size()[0]))
                .flex()
                .justify_center()
                .child(bar),
        })
    }
}
