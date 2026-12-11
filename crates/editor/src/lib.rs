pub mod blocks;
mod gpu;
pub mod ink;
pub mod palette;
pub mod pen;
pub mod ruler;
mod render;
pub mod session;
pub mod textures;
mod view;

pub use view::Editor;

pub fn bind_text_input_keys(cx: &mut gpui::App) {
    use gpui_elements::editable_text::actions::{DEFAULT_INPUT_CONTEXT, default_bindings};
    cx.bind_keys(default_bindings().as_keybindings(Some(DEFAULT_INPUT_CONTEXT)));
}
