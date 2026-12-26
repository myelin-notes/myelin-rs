use std::rc::Rc;

use gpui::{ClipboardItem, Context, Global, Window};

use super::CanvasView;
use crate::session::Clipboard;

/// The system clipboard's text while a canvas selection is on it.
const LABEL: &str = "[Myelin canvas selection]";

/// Shared by every window of the app; the system clipboard only carries the label.
// shortcut: another process cannot paste the selection; serialise it onto the clipboard when it must.
struct Copied(Rc<Clipboard>);

impl Global for Copied {}

impl CanvasView {
    pub(super) fn copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        let copied = if cut {
            self.session.cut(&mut self.doc)
        } else {
            self.session.copy(&self.doc)
        };
        let Some(copied) = copied else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(LABEL.into()));
        cx.set_global(Copied(copied));
        if !cut {
            ui::toast(
                ui::t!(cx, canvas.selectionToolbar.copied),
                ui::icons::COPY,
                cx,
            );
        }
    }

    /// Pastes a canvas selection, or else the clipboard's images, or else its text.
    pub(super) fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        let ours = text.as_deref() == Some(LABEL);
        let size = window.viewport_size();
        let center = [size.width.as_f32() / 2.0, size.height.as_f32() / 2.0];
        if let Some(copied) = cx
            .try_global::<Copied>()
            .filter(|_| ours)
            .map(|c| c.0.clone())
        {
            self.session.paste(&mut self.doc, &copied, center);
        } else if !self.paste_images(window, cx)
            && !ours
            && let Some(text) = text
        {
            self.session.paste_text(&mut self.doc, &text, center);
        }
    }
}
