use gpui::{
    App, AppContext as _, ClickEvent, ColorExt as _, Context, DragMoveEvent, Empty,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, Role,
    SharedString, Window, div, prelude::*, px,
};
use ui::Theme;

use super::LibraryShell;
use crate::panes::{Axis, Divider, MIN, SplitId};

const KEY_STEP: f32 = 0.05;

struct ResizeSplit(SplitId);

impl LibraryShell {
    pub(super) fn divider(
        &self,
        d: &Divider,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let th = Theme::get(cx);
        let p = &th.tokens.palette;
        let id = SharedString::from(format!("split-{}", d.split.0));
        let handle = ui::focus_handle(&id.clone().into(), cx);
        let lit = self.resizing.is_some_and(|r| r.0 == d.split)
            || (handle.is_focused(window) && window.last_input_was_keyboard());
        let (split, at, area) = (d.split, d.at, d.area);
        let row = d.axis == Axis::Row;
        let i = (!row) as usize;
        let (from, along) = (
            d.line.min[i],
            move |p: Point<Pixels>| {
                if row { p.x.as_f32() } else { p.y.as_f32() }
            },
        );
        let [w, h] = d.line.size();
        let hover = p.signal_ink.opacity(0.15);
        let tint = div()
            .size_full()
            .bg(if lit {
                p.signal_ink.opacity(0.2)
            } else {
                p.border
            })
            .group_hover_style(id.clone(), move |s| s.bg(hover));
        // Nothing else paints between two panes.
        let line = div().absolute().w(px(w)).h(px(h)).bg(p.page).child(tint);
        let workspace = self.workspace.clone();
        let resize = std::rc::Rc::new(move |to: f32, cx: &mut App| {
            workspace.update(cx, |w, cx| w.resize_split(split, to, cx));
        });
        let (set, step, reset, drag) = (resize.clone(), resize.clone(), resize.clone(), resize);
        let release = cx.listener(|this, _: &MouseUpEvent, _, cx| {
            if this.resizing.take().is_some() {
                cx.notify();
            }
        });
        let release = std::rc::Rc::new(release);
        let release_out = release.clone();
        ui::named(
            div(),
            Role::Splitter,
            id.clone(),
            ui::t!(cx, tabBar.resizeSplit),
        )
        .aria_numeric_value(f64::from(at * 100.))
        .aria_min_numeric_value(f64::from(MIN * 100.))
        .aria_max_numeric_value(f64::from((1. - MIN) * 100.))
        .track_focus(&handle)
        .tab_index(0)
        .group(id)
        .occlude()
        .absolute()
        .map(|el| match row {
            true => el
                .left(px(d.line.min[0] - 2.))
                .top(px(d.line.min[1]))
                .w(px(6.))
                .h(px(h))
                .cursor_col_resize()
                .child(line.left(px(2.))),
            false => el
                .left(px(d.line.min[0]))
                .top(px(d.line.min[1] - 2.))
                .w(px(w))
                .h(px(6.))
                .cursor_row_resize()
                .child(line.top(px(2.))),
        })
        .on_a11y_action(gpui::accesskit::Action::SetValue, move |data, _, cx| {
            if let Some(gpui::accesskit::ActionData::NumericValue(v)) = data {
                set(*v as f32 / 100., cx);
            }
        })
        .on_key_down(move |e: &KeyDownEvent, _, cx| {
            let to = match (e.keystroke.key.as_str(), row) {
                ("left", true) | ("up", false) => at - KEY_STEP,
                ("right", true) | ("down", false) => at + KEY_STEP,
                ("home", _) => MIN,
                ("end", _) => 1. - MIN,
                _ => return,
            };
            cx.stop_propagation();
            step(to, cx);
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                this.resizing = Some((split, along(e.position) - from));
                cx.notify();
            }),
        )
        .on_click(move |e: &ClickEvent, _, cx| {
            if e.click_count() == 2 {
                reset(0.5, cx);
            }
        })
        .on_drag(ResizeSplit(split), |_, _, _, cx| cx.new(|_| Empty))
        .on_drag_move::<ResizeSplit>(cx.listener(
            move |this, e: &DragMoveEvent<ResizeSplit>, _, cx| {
                let Some((_, grab)) = this
                    .resizing
                    .filter(|g| g.0 == split && e.drag(cx).0 == split)
                else {
                    return;
                };
                // Less the divider itself.
                let length = area.size()[i] - 1.;
                let to = (along(e.event.position) - grab - area.min[i]) / length;
                drag(to, cx);
            },
        ))
        .on_mouse_up(MouseButton::Left, move |e, window, cx| {
            release(e, window, cx)
        })
        .on_mouse_up_out(MouseButton::Left, move |e, window, cx| {
            release_out(e, window, cx)
        })
    }
}
