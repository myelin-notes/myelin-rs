use std::{cell::Cell, rc::Rc};

use gpui::{accesskit::ActionData, canvas, prelude::*, AccessibleAction, App, Bounds, Div, ElementId, Empty, IntoElement, MouseButton, Pixels, Point, Stateful, Window};

struct TrackDrag(ElementId);

/// The measured bounds of a draggable control's track.
#[derive(Clone, Default)]
pub(crate) struct Track(Rc<Cell<Bounds<Pixels>>>);

impl Track {
    /// Fill the box that pointer positions are measured against with this.
    pub fn measure(&self) -> impl IntoElement {
        let bounds = self.0.clone();
        canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().size_full()
    }

    fn at(&self, p: Point<Pixels>) -> [f32; 2] {
        let b = self.0.get();
        let frac = |pos: Pixels, start: Pixels, len: Pixels| {
            if len > Pixels::ZERO {
                ((pos - start) / len).clamp(0., 1.)
            } else {
                0.
            }
        };
        [frac(p.x, b.left(), b.size.width), frac(p.y, b.top(), b.size.height)]
    }
}

/// Calls `on_pos` with the pointer's position in the track (each axis 0..=1) on press and while dragging.
pub(crate) fn pointer_track(el: Stateful<Div>, id: ElementId, track: &Track, on_pos: impl Fn([f32; 2], &mut Window, &mut App) + 'static) -> Stateful<Div> {
    let on_pos = Rc::new(on_pos);
    let (down, drag) = (on_pos.clone(), on_pos);
    let (down_track, drag_track, drag_id) = (track.clone(), track.clone(), id.clone());
    el.on_mouse_down(MouseButton::Left, move |e, w, cx| down(down_track.at(e.position), w, cx)).on_drag(TrackDrag(id), |_, _, _, cx| cx.new(|_| Empty)).on_drag_move::<TrackDrag>(move |e, w, cx| {
        if e.drag(cx).0 == drag_id {
            drag(drag_track.at(e.event.position), w, cx);
        }
    })
}

pub(crate) fn on_set_value(el: Stateful<Div>, set: impl Fn(f64, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    el.on_a11y_action(AccessibleAction::SetValue, move |data, w, cx| {
        if let Some(ActionData::NumericValue(v)) = data {
            set(*v, w, cx);
        }
    })
}
