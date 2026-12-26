use gpui::{AppContext, Context, Entity, Focusable, Subscription, Window};
use gpui_elements::editable_text::{EditableTextState, StringStorage};
use myelin_core::{block::BlockId, doc::Document};

use crate::{session::Session, view::CanvasView};

struct Live {
    id: BlockId,
    state: Entity<EditableTextState>,
    was_focused: bool,
    _observe: Subscription,
}

/// The open edit of a block whose content is a string: its input state, typed text into the document, blur.
#[derive(Default)]
pub struct Edit(Option<Live>);

impl Edit {
    pub fn input(&self) -> Option<Entity<EditableTextState>> {
        self.0.as_ref().map(|l| l.state.clone())
    }

    /// The bytes selected in the open input, if it edits `id`.
    pub fn selection(&self, id: BlockId, cx: &gpui::App) -> Option<std::ops::Range<usize>> {
        let live = self.0.as_ref().filter(|l| l.id == id)?;
        Some(live.state.read(cx).selected_byte_range()).filter(|r| !r.is_empty())
    }

    pub fn frame(
        &mut self,
        doc: &mut Document,
        session: &mut Session,
        window: &mut Window,
        cx: &mut Context<CanvasView>,
    ) -> Option<(BlockId, Entity<EditableTextState>)> {
        let want = session.editing().filter(|id| {
            doc.find_block(*id)
                .is_some_and(|(_, e)| Session::edit_text(&e.kind).is_some())
        });
        if self.0.as_ref().map(|l| l.id) != want {
            self.0 = None;
            if let Some(id) = want {
                let text = Session::edit_text(&doc.find_block(id)?.1.kind)?;
                let (len, state) = (
                    text.len(),
                    cx.new(|cx| EditableTextState::new(StringStorage::from(text), cx)),
                );
                let _observe = cx.observe(&state, |_, _, cx| cx.notify());
                state.update(cx, |s, cx| s.move_to(len, cx));
                window.focus(&state.read(cx).focus_handle(cx), cx);
                self.0 = Some(Live {
                    id,
                    state,
                    was_focused: false,
                    _observe,
                });
                cx.notify();
            }
        }
        let live = self.0.as_mut()?;
        session.commit_text(doc, live.state.read(cx).as_str());
        // The input's Escape binding blurs it and stops propagation, so the canvas never sees that Escape; blur is the only signal.
        let focused = live.state.read(cx).focus_handle(cx).is_focused(window);
        if focused {
            live.was_focused = true;
        } else if live.was_focused {
            session.set_editing(doc, None);
            return None;
        }
        Some((live.id, live.state.clone()))
    }
}
