use super::{ClickHandler, IconButton, Size, ChangeHandler, commit, eid, value};
use crate::{Icon, Layout, icon, theme::Theme};
use gpui::{App, BoxShadow, ClickEvent, Div, Role, SharedString, Window, div, px, prelude::*};
use std::rc::Rc;

/// A palette colour dot; `None` is the adaptive ink, drawn in the theme's foreground.
#[derive(IntoElement)]
pub struct Swatch {
    id: SharedString,
    label: SharedString,
    color: Option<u32>,
    selected: bool,
    large: bool,
    on_click: Option<ClickHandler>,
}

impl Swatch {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, color: Option<u32>) -> Self {
        Self { id: id.into(), label: label.into(), color, selected: false, large: false, on_click: None }
    }

    pub fn selected(mut self, s: bool) -> Self {
        self.selected = s;
        self
    }

    /// The tool options panel's size; the selection toolbar uses the small one.
    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Swatch {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let p = &th.tokens.palette;
        let fill = self.color.map_or(p.fg, |c| gpui::rgb_to_hsla(gpui::rgb(c)));
        let side = if self.large { sp.icon + sp.xs } else { sp.icon };
        let ring = BoxShadow::new(px(0.), px(0.), p.primary).spread_radius(px(2.));
        let hover = p.border_strong;
        div()
            .id(eid(&self.id))
            .role(Role::Button)
            .aria_label(self.label)
            .accessibility_id(self.id)
            .aria_toggled(if self.selected { gpui::Toggled::True } else { gpui::Toggled::False })
            .flex_none()
            .size(side)
            .rounded_full()
            .bg(fill)
            .border_1()
            .border_color(p.border)
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .hover_style(move |s| s.border_color(hover))
            .when(self.selected, move |e| e.shadow(vec![ring]))
            .when_some(self.on_click, |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)))
    }
}

/// A number with minus and plus buttons, for sizes.
#[derive(IntoElement)]
pub struct Stepper {
    id: SharedString,
    label: SharedString,
    value: i32,
    min: i32,
    max: i32,
    step: i32,
    on_change: Option<ChangeHandler<i32>>,
}

impl Stepper {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), value: 0, min: 0, max: 100, step: 1, on_change: None }
    }

    pub fn value(mut self, v: i32) -> Self {
        self.value = v;
        self
    }

    pub fn range(mut self, min: i32, max: i32, step: i32) -> Self {
        (self.min, self.max, self.step) = (min, max, step);
        self
    }

    pub fn on_change(mut self, f: impl Fn(i32, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Stepper {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let r = &th.recipes.segmented;
        let controlled = self.on_change.is_some();
        let (cur, state) = value(&self.id, self.value, controlled, window, cx);
        let (min, max, step) = (self.min, self.max, self.step);
        let nudge = |dir: i32| {
            let (state, handler) = (state.clone(), self.on_change.clone());
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| commit(&state, controlled, (cur + dir * step).clamp(min, max), &handler, w, cx)
        };
        let readout = th.text(div().min_w(sp.xl + sp.md).flex().justify_center(), &th.recipes.kbd.text).child(cur.to_string());
        Theme::surface(
            div()
                .id(eid(&self.id))
                .role(Role::SpinButton)
                .aria_label(self.label.clone())
                .accessibility_id(self.id.clone())
                .flex()
                .flex_none()
                .items_center()
                .p(r.pad),
            &r.track,
        )
        .child(
            IconButton::new(format!("{}.decrease", self.id), Icon::Minus, format!("Decrease {}", self.label))
                .size(Size::Sm)
                .disabled(cur <= min)
                .on_click(nudge(-1)),
        )
        .child(readout)
        .child(
            IconButton::new(format!("{}.increase", self.id), Icon::Plus, format!("Increase {}", self.label))
                .size(Size::Sm)
                .disabled(cur >= max)
                .on_click(nudge(1)),
        )
    }
}

/// The small mono caption above a group of controls.
pub fn section_label(text: impl Into<SharedString>, th: &Theme) -> Div {
    th.text(div(), &th.recipes.menu.label).child(text.into())
}

/// A two-line selectable row: title, optional description, icon and trailing key cap.
#[derive(IntoElement)]
pub struct DetailRow {
    id: SharedString,
    title: SharedString,
    description: Option<SharedString>,
    icon: Option<Icon>,
    keys: Option<SharedString>,
    body: Option<gpui::AnyElement>,
    selected: bool,
    on_click: Option<ClickHandler>,
}

impl DetailRow {
    pub fn new(id: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self { id: id.into(), title: title.into(), description: None, icon: None, keys: None, body: None, selected: false, on_click: None }
    }

    /// Replaces the title and description, for text with its own styling.
    pub fn body(mut self, e: impl IntoElement) -> Self {
        self.body = Some(e.into_any_element());
        self
    }

    pub fn description(mut self, d: impl Into<SharedString>) -> Self {
        self.description = Some(d.into());
        self
    }

    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }

    pub fn keys(mut self, k: impl Into<SharedString>) -> Self {
        self.keys = Some(k.into());
        self
    }

    pub fn selected(mut self, s: bool) -> Self {
        self.selected = s;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for DetailRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let r = &th.recipes.row;
        let hover = r.item.hover.clone();
        let look = if self.selected { &r.item.selected } else { &r.item.rest };
        let muted = th.tokens.palette.muted;
        let (has_body, title) = (self.body.is_some(), self.title.clone());
        let el = div()
            .id(eid(&self.id))
            .role(Role::ListBoxOption)
            .aria_label(self.title.clone())
            .accessibility_id(self.id)
            .aria_selected(self.selected)
            .relative()
            .flex()
            .items_center()
            .gap(sp.md)
            .min_h(sp.row)
            .px(sp.md)
            .py(sp.sm)
            .w_full()
            .cursor_pointer()
            .focusable()
            .tab_stop(true);
        th.look(el, look)
            .when(!self.selected, |e| e.hover_style(move |s| Theme::state(s, &hover)))
            .when_some(self.on_click, |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)))
            .when(self.selected, |e| e.child(super::marker_el(&r.marker).absolute().left(sp.xs)))
            .when_some(self.icon, |e, i| e.child(icon(i).size(sp.icon).text_color(look.text.color)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .when_some(self.body, |e, b| e.child(b))
                    .when(!has_body, |e| e.child(div().truncate().child(title)))
                    .when_some(self.description, |e, d| {
                        e.child(th.text(div(), &th.recipes.text.caption).whitespace_normal().text_color(muted).child(d))
                    }),
            )
            .when_some(self.keys, |e, k| e.child(super::Kbd::new(k)))
    }
}

/// A toolbar item that holds any glyph, for presets and other marks that are not icons.
#[derive(IntoElement)]
pub struct ToolItem {
    id: SharedString,
    label: SharedString,
    glyph: gpui::AnyElement,
    selected: bool,
    on_click: Option<ClickHandler>,
}

impl ToolItem {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, glyph: impl IntoElement) -> Self {
        Self { id: id.into(), label: label.into(), glyph: glyph.into_any_element(), selected: false, on_click: None }
    }

    pub fn selected(mut self, s: bool) -> Self {
        self.selected = s;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for ToolItem {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let r = &th.recipes.toolbar;
        let size = sp.control.max(r.item_size);
        let states = &r.item;
        let (hover, active) = (states.hover.clone(), states.active.clone());
        let el = div()
            .id(eid(&self.id))
            .role(Role::Button)
            .aria_label(self.label.clone())
            .accessibility_id(self.id)
            .aria_toggled(if self.selected { gpui::Toggled::True } else { gpui::Toggled::False })
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(size)
            .cursor_pointer()
            .focusable()
            .tab_stop(true);
        th.look(el, if self.selected { &states.selected } else { &states.rest })
            .hover_style(move |s| Theme::state(s, &hover))
            .active_style(move |s| Theme::state(s, &active))
            .when_some(self.on_click, |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)))
            .child(self.glyph)
            .when(self.selected, |e| e.child(super::marker_el(&r.marker).absolute().bottom(sp.xs - px(1.))))
    }
}
