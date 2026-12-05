pub mod controls;
pub mod env;
mod hud;
mod layout;
pub mod theme;
#[cfg(feature = "test-support")]
pub mod testing;

pub use hud::*;
pub use layout::{FormFactor, Layout};
pub use theme::Theme;

use gpui::{Div, ElementId, IntoElement, Role, SharedString, Stateful, colors::Colors, div, prelude::*};

/// Gives an interactive element its id, accessibility role and label; tests and screen readers find controls through these.
pub fn named(el: Div, role: Role, id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let id = id.into();
    el.id(id.clone()).role(role).accessibility_id(format!("{id}")).aria_label(label)
}

pub fn button(id: impl Into<ElementId>, label: impl IntoElement, colors: &Colors) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(colors.border)
        .cursor_pointer()
        .child(label)
}

pub fn panel(id: impl Into<ElementId>, colors: &Colors) -> Stateful<Div> {
    div().id(id).occlude().flex().flex_col().gap_1().p_2().rounded_md().border_1().border_color(colors.border).bg(colors.container).text_color(colors.text).text_xs()
}
