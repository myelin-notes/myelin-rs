use super::{eid, marker_el};
use crate::{
    Icon, Layout, icon,
    theme::{Theme, Variant},
};
use gpui::{ClickEvent, Role, SharedString, UnderlineStyle, Window, App, div, prelude::*};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Xs,
    Sm,
    Md,
    Lg,
}

#[derive(IntoElement)]
pub struct Button {
    id: SharedString,
    label: SharedString,
    icon: Option<Icon>,
    icon_end: Option<Icon>,
    icon_only: bool,
    variant: Variant,
    size: Size,
    on_click: Option<super::ClickHandler>,
    disabled: bool,
    selected: bool,
    expanded: Option<bool>,
    tool: bool,
    tip: Option<SharedString>,
    full: bool,
    keep_focus: bool,
    shortcut: Option<&'static str>,
}

impl Button {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            icon_end: None,
            icon_only: false,
            variant: Variant::Default,
            size: Size::Md,
            on_click: None,
            disabled: false,
            selected: false,
            expanded: None,
            tool: false,
            tip: None,
            full: false,
            keep_focus: false,
            shortcut: None,
        }
    }

    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }

    pub fn icon_end(mut self, i: Icon) -> Self {
        self.icon_end = Some(i);
        self
    }

    pub fn variant(mut self, v: Variant) -> Self {
        self.variant = v;
        self
    }

    pub fn size(mut self, s: Size) -> Self {
        self.size = s;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    /// Toggle state, reported as pressed.
    pub fn selected(mut self, s: bool) -> Self {
        self.selected = s;
        self
    }

    /// Marks the button as the trigger of an open popup.
    pub fn expanded(mut self, e: bool) -> Self {
        self.expanded = Some(e);
        self
    }

    pub fn full_width(mut self) -> Self {
        self.full = true;
        self
    }

    pub fn tooltip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }

    /// Shown as a key cap in the tooltip.
    pub fn shortcut(mut self, k: &'static str) -> Self {
        self.shortcut = Some(k);
        self
    }

    /// Pressing it leaves focus where it was, for buttons floating over a text editor.
    pub fn keep_focus(mut self) -> Self {
        self.keep_focus = true;
        self
    }

    pub fn icon_only(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self.icon_only = true;
        self
    }

    pub(crate) fn tool(mut self, t: bool) -> Self {
        self.tool = t;
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let sp = th.space(layout);
        let states = if self.tool { &th.recipes.toolbar.item } else { th.recipes.button.variant(self.variant) };
        let on = self.selected || self.expanded == Some(true);
        let rest = if on { &states.selected } else { &states.rest };
        let height = match self.size {
            Size::Xs => sp.control_xs,
            Size::Sm => sp.control_sm,
            Size::Md => sp.control,
            Size::Lg => sp.control_lg,
        };
        let height = if self.tool { sp.control.max(th.recipes.toolbar.item_size) } else { height };
        let pad = match self.size {
            Size::Xs => sp.sm,
            Size::Sm => sp.md,
            Size::Md => sp.pad,
            Size::Lg => sp.pad + sp.xs,
        };
        let small = matches!(self.size, Size::Xs | Size::Sm);
        let icon_px = if small { sp.icon_sm } else { sp.icon };

        let color = rest.text.color;
        // Selected wins over hover and press: the icon colour is fixed to the selected text, so a lighter fill would wash it out.
        let hover = if on { states.selected.clone() } else { states.hover.clone() };
        let active = if on { states.selected.clone() } else { states.active.clone() };
        let ring = th.recipes.focus.clone();
        let mut el = div()
            .id(eid(&self.id))
            .role(Role::Button)
            .accessibility_id(self.id.clone())
            .aria_label(self.label.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(sp.gap)
            .h(height)
            .cursor_pointer()
            .focusable()
            .tab_stop(true);
        el = th.look(el, rest);
        if small {
            el = el.text_size(th.tokens.text.small);
        }
        el = if self.icon_only { el.w(height) } else { el.px(pad) };
        if self.full {
            el = el.w_full();
        }
        if self.variant == Variant::Link && !self.tool {
            el.text_style().underline =
                Some(UnderlineStyle { thickness: th.recipes.link.width, color: Some(th.recipes.link.color), wavy: false });
            el = el.px(sp.xs);
        }
        let el = el
            .hover_style(move |s| Theme::state(s, &hover))
            .active_style(move |s| Theme::state(s, &active))
            .focus_visible_style(move |s| s.shadow(vec![gpui::BoxShadow::new(gpui::px(0.), gpui::px(0.), ring.color).spread_radius(ring.width)]))
            .when(self.selected, |e| e.aria_toggled(gpui::Toggled::True))
            .when_some(self.expanded, |e, x| e.aria_expanded(x))
            .when(self.keep_focus, |e| e.on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default()))
            .when(self.disabled, |e| e.disabled(true).aria_disabled(true).opacity(0.5).cursor_not_allowed())
            .when_some(self.on_click.filter(|_| !self.disabled), |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)))
            .when_some(self.icon.filter(|_| true), |e, i| e.child(icon(i).size(icon_px).text_color(color)))
            .when(!self.icon_only, |e| e.child(self.label.clone()))
            .when_some(self.icon_end, |e, i| e.child(icon(i).size(icon_px).text_color(color)))
            .when(self.tool && self.selected, |e| {
                e.child(marker_el(&th.recipes.toolbar.marker).absolute().bottom(sp.xs - gpui::px(1.)))
            });
        match (&self.tip, self.icon_only) {
            (Some(t), _) => super::tooltip::attach(el, t.clone(), self.shortcut.map(Into::into), layout),
            (None, true) => super::tooltip::attach(el, self.label.clone(), self.shortcut.map(Into::into), layout),
            _ => el.into_any_element(),
        }
    }
}

#[derive(IntoElement)]
pub struct IconButton(Button);

impl IconButton {
    pub fn new(id: impl Into<SharedString>, icon: Icon, label: impl Into<SharedString>) -> Self {
        Self(Button::new(id, label).icon_only(icon).variant(Variant::Ghost))
    }

    pub fn variant(mut self, v: Variant) -> Self {
        self.0 = self.0.variant(v);
        self
    }

    pub fn size(mut self, s: Size) -> Self {
        self.0 = self.0.size(s);
        self
    }

    pub fn selected(mut self, s: bool) -> Self {
        self.0 = self.0.selected(s);
        self
    }

    pub fn expanded(mut self, e: bool) -> Self {
        self.0 = self.0.expanded(e);
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.0 = self.0.disabled(d);
        self
    }

    pub fn tooltip(mut self, tip: impl Into<SharedString>) -> Self {
        self.0 = self.0.tooltip(tip);
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.0 = self.0.on_click(f);
        self
    }

    pub fn keep_focus(mut self) -> Self {
        self.0 = self.0.keep_focus();
        self
    }

    pub fn shortcut(mut self, k: &'static str) -> Self {
        self.0 = self.0.shortcut(k);
        self
    }

    pub fn button(self) -> Button {
        self.0
    }

    /// Canvas tool look: filled when selected with the theme's active mark.
    pub fn tool(mut self) -> Self {
        self.0 = self.0.tool(true);
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.0.render(window, cx)
    }
}

#[derive(IntoElement)]
pub struct Toolbar {
    id: SharedString,
    label: SharedString,
    vertical: bool,
    children: Vec<gpui::AnyElement>,
}

impl Toolbar {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), vertical: false, children: Vec::new() }
    }

    pub fn vertical(mut self) -> Self {
        self.vertical = true;
        self
    }
}

impl ParentElement for Toolbar {
    fn extend(&mut self, elements: impl IntoIterator<Item = gpui::AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Toolbar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let r = &th.recipes.toolbar;
        let el = div()
            .id(eid(&self.id))
            .role(Role::Toolbar)
            .accessibility_id(self.id)
            .aria_label(self.label)
            .flex()
            .self_start()
            .when(self.vertical, |e| e.flex_col())
            .items_center()
            .gap(th.tokens.space.xs / 2.)
            .p(r.pad);
        Theme::surface(el, &r.surface).children(self.children)
    }
}
