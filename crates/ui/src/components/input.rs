use super::eid;
use crate::{Icon, Layout, icon, theme::Theme};
use gpui::{App, Role, SharedString, Window, div, px, prelude::*};
use gpui_elements::editable_text::{EditableTextState, StringStorage, text_input};

/// Text lives in an `EditableTextState` keyed by `id`; read it with `EditableTextState::use_keyed(id, ..)`.
#[derive(IntoElement)]
pub struct TextInput {
    id: SharedString,
    label: SharedString,
    show_label: bool,
    placeholder: Option<SharedString>,
    value: SharedString,
    disabled: bool,
    leading: Option<Icon>,
    state: Option<gpui::Entity<EditableTextState>>,
}

impl TextInput {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), show_label: false, placeholder: None, value: "".into(), disabled: false, leading: None, state: None }
    }

    /// Shows the label above the field (it is always the accessible name).
    pub fn show_label(mut self) -> Self {
        self.show_label = true;
        self
    }

    pub fn placeholder(mut self, p: impl Into<SharedString>) -> Self {
        self.placeholder = Some(p.into());
        self
    }

    pub fn value(mut self, v: impl Into<SharedString>) -> Self {
        self.value = v.into();
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    /// Uses a caller-owned text state instead of one keyed by `id`, so the owner can read and observe it.
    pub fn state(mut self, s: gpui::Entity<EditableTextState>) -> Self {
        self.state = Some(s);
        self
    }

    fn leading(mut self, i: Icon) -> Self {
        self.leading = Some(i);
        self
    }
}

impl RenderOnce for TextInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let r = &th.recipes.field;
        let eid = eid(&self.id);
        let init = self.value.to_string();
        let state = match self.state.clone() {
            Some(s) => s,
            None => EditableTextState::use_keyed_init(eid.clone(), window, cx, move |_, _| StringStorage::from(init)),
        };
        let focus = r.surface.focus.clone();
        let hover = r.surface.hover.clone();
        let inset = if self.leading.is_some() { sp.xl + sp.sm } else { sp.md };
        let mut input = text_input(eid)
            .state(state.downgrade())
            .role(Role::TextInput)
            .aria_label(self.label.clone())
            .accessibility_id(self.id.clone())
            .aria_placeholder(self.placeholder.clone().unwrap_or_default())
            .accepts_input(!self.disabled)
            .placeholder_color(r.placeholder)
            .caret_color(r.caret)
            .selection_color(r.selection)
            .caret_blink_interval_500ms()
            .w_full()
            .py(sp.sm)
            .min_h_auto()
            .pl(inset)
            .pr(sp.md)
            .flex()
            .items_center()
            .whitespace_nowrap()
            .overflow_x_hidden()
            .cursor_text();
        if let Some(p) = &self.placeholder {
            input = input.placeholder(p.clone());
        }
        let input = th
            .text(Theme::surface(input, &r.surface.rest), &r.text)
                        .hover_style(move |s| Theme::paint(s, &hover))
            .focus_style(move |s| Theme::paint(s, &focus))
            .when(self.disabled, |e| e.opacity(0.5));
        let field = div().relative().w_full().child(input).when_some(self.leading, |e, i| {
            e.child(
                icon(i)
                    .absolute()
                    .left(sp.md)
                    .top((sp.field - sp.icon) / 2.)
                    .size(sp.icon)
                    .text_color(th.recipes.field.placeholder),
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(sp.sm - px(2.))
            .w_full()
            .when(self.show_label, |e| e.child(th.text(div(), &r.label).child(self.label.clone())))
            .child(field)
    }
}

#[derive(IntoElement)]
pub struct SearchField(TextInput);

impl SearchField {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self(TextInput::new(id, label).leading(Icon::Search))
    }

    pub fn placeholder(mut self, p: impl Into<SharedString>) -> Self {
        self.0 = self.0.placeholder(p);
        self
    }

    pub fn state(mut self, s: gpui::Entity<EditableTextState>) -> Self {
        self.0 = self.0.state(s);
        self
    }
}

impl RenderOnce for SearchField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.0.render(window, cx)
    }
}
