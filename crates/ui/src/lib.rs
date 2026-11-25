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
