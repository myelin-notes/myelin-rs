pub mod color_picker;
pub mod controls;
pub mod env;
pub mod i18n;
mod hud;
mod layout;
mod presence;
mod track;
pub mod theme;
#[cfg(feature = "test-support")]
pub mod testing;

pub use hud::*;
pub use layout::{FormFactor, Layout};
pub use presence::{EnterAnimation, PresenceState, enter, presence};
pub use theme::{ButtonVariant, Theme};

use gpui::{Div, ElementId, Role, SharedString, Stateful, div, prelude::*};

/// Gives an interactive element its id, accessibility role and label; tests and screen readers find controls through these.
pub fn named(el: Div, role: Role, id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let id = id.into();
    el.id(id.clone()).role(role).accessibility_id(format!("{id}")).aria_label(label)
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, selected: bool, th: &Theme) -> Stateful<Div> {
    let v = th.recipes.button.variant(ButtonVariant::Outline);
    let label: SharedString = label.into();
    let (hover, active) = (v.hover.clone(), v.active.clone());
    Theme::fade(th.look(named(div(), Role::Button, id, label.clone()), if selected { &v.selected } else { &v.rest }), &th.tokens.motion.snappy)
        .px_2()
        .py_1()
        .cursor_pointer()
        .hover_style(move |s| Theme::state(s, &hover))
        .active_style(move |s| Theme::state(s, &active).scale(0.97))
        .child(label)
}
