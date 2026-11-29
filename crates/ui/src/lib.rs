mod assets;
pub mod components;
pub mod gallery;
mod icon;
mod layout;
mod motion;
pub mod overlay;
pub mod theme;

pub use assets::{Assets, init};
pub use components::*;
pub use icon::{Icon, icon};
pub use layout::{Input, Layout, Width};
pub use overlay::OverlayHost;
pub use theme::{Theme, Variant};

use gpui::{Div, ElementId, IntoElement, Stateful, colors::Colors, div, prelude::*};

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
