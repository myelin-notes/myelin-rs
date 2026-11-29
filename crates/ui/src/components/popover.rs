use super::Button;
use crate::{
    Layout,
    overlay::{self, Kind, Overlay, Place},
    theme::Theme,
};
use gpui::{AnyElement, App, Bounds, Pixels, Role, SharedString, Window, div, prelude::*};
use std::{cell::Cell, rc::Rc};

type Body = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

#[derive(Clone)]
pub struct Popover {
    id: SharedString,
    label: SharedString,
    body: Body,
}

impl Popover {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, body: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        Self { id: id.into(), label: label.into(), body: Rc::new(body) }
    }

    pub fn open_below(&self, trigger: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let (id, label, body) = (self.id.clone(), self.label.clone(), self.body.clone());
        overlay::open(
            window,
            cx,
            Overlay::new(self.id.clone(), Kind::Popover, Place::Below(trigger), move |sheet, window, cx| {
                let th = Theme::get(cx);
                let sp = th.space(Layout::get(cx));
                let surface = if sheet { &th.recipes.sheet.surface } else { &th.recipes.popover };
                let el = Theme::surface(div().p(sp.lg).flex().flex_col(), surface)
                    .id(gpui::ElementId::from(id.clone()))
                    .role(Role::Dialog)
                    .aria_label(label.clone())
                    .accessibility_id(id.clone());
                (if sheet { el.w_full() } else { el }).child(body(window, cx)).into_any_element()
            }),
        );
    }

    /// Wraps `trigger` so it toggles this popover below itself.
    pub fn trigger(self, trigger: Button, window: &Window, cx: &App) -> impl IntoElement {
        let open = overlay::is_open(window, cx, &self.id);
        let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let b = bounds.clone();
        div()
            .flex_none()
            .on_children_prepainted(move |c, _, _| {
                if let Some(c) = c.first() {
                    b.set(*c)
                }
            })
            .child(trigger.expanded(open).on_click(move |_, window, cx| {
                if overlay::is_open(window, cx, &self.id) {
                    overlay::close(window, cx, &self.id);
                } else {
                    self.open_below(bounds.get(), window, cx);
                }
            }))
    }
}
