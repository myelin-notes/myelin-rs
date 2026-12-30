pub mod blocks;
mod canvas_style;
mod gpu;
pub mod ink;
pub mod keybinds;
pub mod palette;
pub use myelin_core::pen;
mod render;
pub mod ruler;
pub mod session;
pub mod textures;
mod view;

pub use blocks::audio::PeerId;
#[cfg(not(target_family = "wasm"))]
pub use blocks::audio::transcribe::set_model as set_transcription_model;
pub use blocks::code::runs::Gate;
pub use blocks::flag::{FlagError, FlagHost, TypeTest, Used, set_flag_types};
pub use blocks::image::{Fetched, ImageFetcher, MAX_URL_BYTES};
pub use canvas_style::{CanvasAppearance, CanvasImage, CanvasTileSource, DeviceCanvasStyle};
pub use keybinds::Keybinds;
pub use myelin_core::camera::Rect;
pub use myelin_core::doc::{CanvasColorMode, CanvasPattern};
pub use myelin_core::repository::new_uuid;
#[cfg(not(target_family = "wasm"))]
pub use view::thumbnail::Shot;
pub use view::{
    Area, CanvasStyleEditor, Editor, Insets, NoteView, Pressed, SwatchStore, TextStore,
    over_window, thumbnail,
};

pub fn bind_text_input_keys(cx: &mut gpui::App) {
    use gpui_elements::editable_text::actions::{DEFAULT_INPUT_CONTEXT, default_bindings};
    cx.bind_keys(default_bindings().as_keybindings(Some(DEFAULT_INPUT_CONTEXT)));
}
