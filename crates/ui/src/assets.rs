use crate::icon::ICONS;
use gpui_elements::editable_text::actions::{DEFAULT_INPUT_CONTEXT, default_bindings};
use gpui::{App, AssetSource, SharedString};
use std::borrow::Cow;

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS.iter().find(|(p, _)| *p == path).map(|(_, b)| Cow::Borrowed(*b)))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS.iter().map(|(p, _)| (*p).into()).collect())
    }
}

const FONTS: [&[u8]; 5] = [
    include_bytes!("../assets/fonts/HankenGrotesk.ttf"),
    include_bytes!("../assets/fonts/HankenGrotesk-Italic.ttf"),
    include_bytes!("../assets/fonts/Newsreader.ttf"),
    include_bytes!("../assets/fonts/Newsreader-Italic.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono.ttf"),
];

/// Registers the UI fonts and the default theme; call once from the app's run closure.
pub fn init(cx: &mut App) {
    cx.text_system()
        .add_fonts(FONTS.iter().map(|f| Cow::Borrowed(*f)).collect())
        .expect("load bundled UI fonts");
    cx.bind_keys(default_bindings().as_keybindings(Some(DEFAULT_INPUT_CONTEXT)));
    crate::theme::Theme::install(cx);
    crate::overlay::init(cx);
}
