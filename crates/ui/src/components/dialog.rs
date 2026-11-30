use super::{Button, Handler, IconButton, Size};
use crate::{
    Icon, Layout,
    overlay::{self, Kind, Overlay, Place},
    theme::{Theme, Variant},
};
use gpui::{AnyElement, App, Role, SharedString, Window, div, px, prelude::*};
use std::rc::Rc;

type Body = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

#[derive(Clone)]
pub struct DialogAction {
    id: SharedString,
    label: SharedString,
    variant: Variant,
    on_click: Option<Handler>,
}

impl DialogAction {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), variant: Variant::Default, on_click: None }
    }

    pub fn variant(mut self, v: Variant) -> Self {
        self.variant = v;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

#[derive(Clone)]
pub struct Dialog {
    id: SharedString,
    title: SharedString,
    description: Option<SharedString>,
    body: Option<Body>,
    actions: Vec<DialogAction>,
    alert: bool,
}

impl Dialog {
    pub fn new(id: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self { id: id.into(), title: title.into(), description: None, body: None, actions: Vec::new(), alert: false }
    }

    pub fn description(mut self, d: impl Into<SharedString>) -> Self {
        self.description = Some(d.into());
        self
    }

    pub fn body(mut self, b: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.body = Some(Rc::new(b));
        self
    }

    /// Footer buttons, in order; each closes the dialog after its handler runs.
    pub fn actions(mut self, a: Vec<DialogAction>) -> Self {
        self.actions = a;
        self
    }

    /// Blocks until answered: no close button, and the scrim and click-outside do not dismiss.
    pub fn alert(mut self) -> Self {
        self.alert = true;
        self
    }

    pub fn open(&self, window: &mut Window, cx: &mut App) {
        let d = self.clone();
        let kind = if self.alert { Kind::AlertDialog } else { Kind::Dialog };
        overlay::open(
            window,
            cx,
            Overlay::new(self.id.clone(), kind, Place::Center, move |_, window, cx| d.render(window, cx)),
        );
    }

    fn render(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let r = &th.recipes.dialog;
        let id = self.id.clone();
        let mut el = Theme::surface(div().w(r.width.min(window.viewport_size().width * 0.92)).p(sp.xl).flex().flex_col().gap(sp.md), &r.surface)
            .id(gpui::ElementId::from(self.id.clone()))
            .role(if self.alert { Role::AlertDialog } else { Role::Dialog })
            .aria_modal(true)
            .aria_label(self.title.clone())
            .accessibility_id(self.id.clone())
            .relative()
            .child(th.text(div(), &r.title).child(self.title.clone()))
            .when_some(self.description.clone(), |e, d| e.child(th.text(div(), &r.description).child(d)));
        if let Some(b) = &self.body {
            el = el.child(b(window, cx));
        }
        if !self.alert {
            let close = id.clone();
            el = el.child(
                div().absolute().top(sp.md).right(sp.md).child(
                    IconButton::new(format!("{id}.close"), Icon::X, "Close")
                        .size(Size::Sm)
                        .on_click(move |_, w, cx| overlay::close(w, cx, &close)),
                ),
            );
        }
        if !self.actions.is_empty() {
            let mut row = div().flex().justify_end().gap(sp.sm).pt(sp.sm);
            for a in &self.actions {
                let (close, run) = (id.clone(), a.on_click.clone());
                row = row.child(
                    Button::new(format!("{id}.{}", a.id), a.label.clone()).variant(a.variant).on_click(move |_, w, cx| {
                        if !overlay::is_open(w, cx, &close) {
                            return;
                        }
                        if let Some(f) = &run {
                            f(w, cx);
                        }
                        overlay::close(w, cx, &close);
                    }),
                );
            }
            el = el.child(row);
        }
        el.into_any_element()
    }
}

#[derive(Clone)]
pub struct Sheet {
    id: SharedString,
    title: SharedString,
    body: Body,
}

impl Sheet {
    pub fn new(id: impl Into<SharedString>, title: impl Into<SharedString>, body: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        Self { id: id.into(), title: title.into(), body: Rc::new(body) }
    }

    pub fn open(&self, window: &mut Window, cx: &mut App) {
        let s = self.clone();
        overlay::open(
            window,
            cx,
            Overlay::new(self.id.clone(), Kind::Sheet, Place::Bottom, move |_, window, cx| {
                let th = Theme::get(cx);
                let sp = th.space(Layout::get(cx));
                Theme::surface(div().w_full().p(sp.lg).pb(sp.xl).flex().flex_col().gap(sp.md), &th.recipes.sheet.surface)
                    .id(gpui::ElementId::from(s.id.clone()))
                    .role(Role::Dialog)
                    .aria_modal(true)
                    .aria_label(s.title.clone())
                    .accessibility_id(s.id.clone())
                    .child(div().mx_auto().w(px(40.)).h(sp.xs).rounded_full().bg(th.recipes.sheet.handle))
                    .child(th.text(div(), &th.recipes.dialog.title).child(s.title.clone()))
                    .child((s.body)(window, cx))
                    .into_any_element()
            }),
        );
    }
}
