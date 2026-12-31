pub mod color_picker;
pub mod controls;
pub mod env;
mod focus;
mod hud;
pub mod i18n;
mod layout;
mod presence;
pub mod scrollbar;
#[cfg(feature = "test-support")]
pub mod testing;
pub mod theme;
mod toast;
mod track;

pub use focus::{
    OnSelect, drop_focus_scope, focus, focus_handle, focus_scope, focusable, menu_nav,
    menu_step, opens_menu, radio, radio_step, swap_focus_scope,
};
pub use hud::*;
pub use layout::{ForceLayout, FormFactor, Layout};
pub use presence::{EnterAnimation, PresenceState, enter, enter_after, presence};
pub use theme::{ButtonVariant, Theme};
pub use toast::{dismiss_toast, toast, toast_action, toast_error, toasts};

use gpui::{Div, ElementId, Role, SharedString, Stateful, div, prelude::*};

/// Gives an interactive element its id, accessibility role and label; tests and screen readers find controls through these.
pub fn named(
    el: Div,
    role: Role,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let id = id.into();
    el.id(id.clone())
        .role(role)
        .accessibility_id(format!("{id}"))
        .aria_label(label)
}

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    th: &Theme,
) -> Stateful<Div> {
    button_with_icon(id, label, None, selected, th)
}

pub fn button_with_icon(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    glyph: Option<&'static str>,
    selected: bool,
    th: &Theme,
) -> Stateful<Div> {
    let v = th.recipes.button.variant(ButtonVariant::Outline);
    let label: SharedString = label.into();
    let (hover, active, tint) = (v.hover.clone(), v.active.clone(), v.rest.text.color);
    focusable(
        Theme::fade(
            th.look(
                named(div(), Role::Button, id, label.clone()),
                if selected { &v.selected } else { &v.rest },
            ),
            &th.tokens.motion.snappy,
        ),
        th,
    )
    .px_2()
    .py_1()
    .cursor_pointer()
    .hover_style(move |s| Theme::state(s, &hover))
    .active_style(move |s| Theme::state(s, &active).scale(0.97))
    .when(glyph.is_some(), |b| b.flex().items_center().gap_1p5())
    .children(glyph.map(|g| icon(g, th.tokens.space.icon_sm, tint)))
    .child(label)
}

pub fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    glyph: &'static str,
    disabled: bool,
    th: &Theme,
) -> Stateful<Div> {
    let b = button_with_icon(id, label, Some(glyph), false, th);
    if disabled {
        b.aria_disabled(true)
            .tab_stop(false)
            .opacity(0.4)
            .cursor_default()
    } else {
        b
    }
}
