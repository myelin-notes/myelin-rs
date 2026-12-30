//! Tabs dragged between panes, and out of the window.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, App, ColorExt as _, Context, IntoElement, Pixels, Point,
    SharedString, Window, div, linear_color_stop, linear_gradient, prelude::*, px,
};
use ui::Theme;

use super::{LibraryShell, layout::boxed};
use crate::{
    panes::{Axis, Drop, PaneId, drop_at},
    tab_strip::TabDrag,
};

/// A drag this near a window edge has left the window.
const WINDOW_EDGE: f32 = 8.;

pub(super) struct Dragging {
    pub(super) tab: TabDrag,
    pub(super) over: Option<Over>,
}

#[derive(Clone, Copy)]
pub(super) enum Over {
    Bar(PaneId, usize),
    Body(PaneId, Drop),
}

impl LibraryShell {
    fn target(&self, at: Point<Pixels>, cx: &App) -> Option<Over> {
        if self.drawer_open {
            return None;
        }
        let point = [at.x.as_f32(), at.y.as_f32()];
        if let Some(&(pane, _)) = self.bars.iter().find(|b| b.1.contains(point)) {
            let slot = self.views(pane)?.strip.read(cx).slot_at(at.x, cx);
            return Some(Over::Bar(pane, slot));
        }
        let &(pane, zone) = self.zones.iter().find(|z| z.1.contains(point))?;
        Some(Over::Body(pane, drop_at(zone, point)))
    }

    pub(super) fn drag_moved(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(tab) = self.drag.as_ref().map(|d| d.tab) else {
            return;
        };
        for views in &self.panes {
            views.strip.read(cx).drag_scroll(at);
        }
        let over = self.target(at, cx);
        for views in &self.panes {
            let marker = match over {
                Some(Over::Bar(pane, slot)) if pane == views.id => Some(slot),
                _ => None,
            };
            let dragged = (views.id == tab.from).then_some(tab.key);
            views.strip.update(cx, |s, cx| {
                (s.marker, s.dragged) = (marker, dragged);
                cx.notify();
            });
        }
        self.drag = Some(Dragging { tab, over });
        cx.notify();
    }

    pub(super) fn end_drag(&mut self, cx: &mut Context<Self>) -> Option<TabDrag> {
        let drag = self.drag.take()?;
        for views in &self.panes {
            views.strip.update(cx, |s, cx| {
                (s.marker, s.dragged) = (None, None);
                cx.notify();
            });
        }
        cx.notify();
        Some(drag.tab)
    }

    pub(super) fn drag_ended(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(TabDrag { key, from }) = self.end_drag(cx) else {
            return;
        };
        // Something else ended it.
        if !cx.stop_active_drag(window) {
            return;
        }
        let target = self.target(at, cx);
        let workspace = self.workspace.clone();
        let Some(target) = target else {
            let edge = px(WINDOW_EDGE);
            let v = window.viewport_size();
            if (at.x <= edge
                || at.y <= edge
                || at.x >= v.width - edge
                || at.y >= v.height - edge)
                && let Some(views) = self.views(from)
            {
                let at = window.bounds().origin + at;
                views
                    .strip
                    .clone()
                    .update(cx, |s, cx| s.tear_off(key, at, window, cx));
            }
            return;
        };
        workspace.update(cx, |w, cx| match target {
            Over::Bar(pane, slot) => w.move_tab(key, pane, slot, window, cx),
            Over::Body(pane, Drop::Center) => w.move_tab(key, pane, usize::MAX, window, cx),
            Over::Body(pane, Drop::Edge { axis, before }) => {
                w.split_with_tab(pane, axis, key, before, window, cx)
            }
        });
    }

    /// Where a release over a pane would put the tab. Nothing here takes the pointer.
    pub(super) fn drop_preview(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let Some(Over::Body(pane, drop)) = self.drag.as_ref()?.over else {
            return None;
        };
        let &(_, zone) = self.zones.iter().find(|z| z.0 == pane)?;
        let ink = Theme::get(cx).tokens.palette.signal_ink;
        let preview = boxed(zone);
        let preview = match drop {
            Drop::Center => preview
                .rounded(px(6.))
                .border_2()
                .border_color(ink.opacity(0.15)),
            Drop::Edge { axis, before } => {
                let row = axis == Axis::Row;
                let [w, h] = zone.size().map(|v| v / 2.);
                // Toward the far side, as CSS counts angles.
                let angle = match (row, before) {
                    (true, true) => 90.,
                    (true, false) => 270.,
                    (false, true) => 180.,
                    (false, false) => 0.,
                };
                let wash = div()
                    .absolute()
                    .map(|d| match (row, before) {
                        (true, true) => d.left_0().top_0().bottom_0().w(px(w)),
                        (true, false) => d.right_0().top_0().bottom_0().w(px(w)),
                        (false, true) => d.top_0().left_0().right_0().h(px(h)),
                        (false, false) => d.bottom_0().left_0().right_0().h(px(h)),
                    })
                    .bg(linear_gradient(
                        angle,
                        linear_color_stop(ink.opacity(0.12), 0.),
                        linear_color_stop(ink.opacity(0.), 1.),
                    ));
                // At the middle, on the dropped side of it.
                let off = if before { 0. } else { 2. };
                let line = div()
                    .absolute()
                    .rounded_full()
                    .bg(ink.opacity(0.4))
                    .map(|d| match row {
                        true => d.top_0().bottom_0().left(px(w - off)).w(px(2.)),
                        false => d.left_0().right_0().top(px(h - off)).h(px(2.)),
                    });
                preview.child(wash).child(line)
            }
        };
        let id = SharedString::from(format!("drop-preview-{}-{drop:?}", pane.0));
        Some(
            preview.with_animation(id, Animation::new(Duration::from_millis(100)), |el, t| {
                el.opacity(t)
            }),
        )
    }
}
