//! Toolbar choices kept in this device's preferences.
use editor::Editor;
use gpui::{App, Entity};
use serde_json::Value;

use crate::prefs::Prefs;

/// The text tool's options, stored as the pin's `toolOptions.text` preference.
pub fn bind_text_style(editor: &Entity<Editor>, cx: &mut App) {
    cx.set_global(editor::TextStore(|style, cx| {
        let prefs = cx.global_mut::<Prefs>();
        let mut options: Value = prefs.get("toolOptions").unwrap_or_default();
        // Indexing panics on anything else, and the stored value may be damaged.
        if !options.is_object() {
            options = serde_json::json!({});
        }
        options["text"] = style.clone();
        prefs.set("toolOptions", options);
    }));
    let stored: Option<Value> = cx.global::<Prefs>().get("toolOptions");
    if let Some(options) = stored {
        editor.update(cx, |editor, cx| editor.set_text_style(&options["text"], cx));
    }
}

/// Saved swatches on web, which has no repository: the pin's web app kept them in local storage.
pub fn bind_web_swatches(editor: &Entity<Editor>, cx: &mut App) {
    cx.set_global(editor::SwatchStore(|colors, cx| {
        cx.global_mut::<Prefs>().set("colors", colors);
    }));
    let stored: Option<Value> = cx.global::<Prefs>().get("colors");
    if let Some(colors) = stored.filter(Value::is_object) {
        editor.update(cx, |editor, cx| editor.set_swatches(colors, cx));
    }
}
