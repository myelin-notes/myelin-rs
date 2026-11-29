use gpui::{App, Window, div, hsla, prelude::*};
use ui::{
    Dialog, DialogAction, Variant,
    theme::Theme,
};

use super::parts::{style_desc, style_label};

const FEATURES: [(&str, &str); 6] = [
    ("AI agents over MCP", "Let the AI app you already use read your notes and, when you allow it, write to them."),
    ("Run code blocks", "Run the code in a page and see its output right beside it."),
    ("Your own canvas background", "Use any image as the background behind your notes."),
    ("More accurate transcription", "Download larger on-device models that transcribe more accurately, especially outside English."),
    ("Search your handwriting", "Find words you wrote by hand with canvas search. Ink is recognized on your device."),
    ("Higher limits", "Up to 8 flag types, unlimited flags per note, and 16 pen presets."),
];

pub const AGENTS: usize = 0;
pub const CANVAS_IMAGE: usize = 2;
pub const TRANSCRIPTION: usize = 3;

pub fn upgrade(feature: usize, window: &mut Window, cx: &mut App) {
    let (title, desc) = FEATURES[feature];
    Dialog::new("settings.upgrade", "Upgrade to Myelin Notes Pro")
        .description("A one-time purchase, support the development and unlock some cool features!")
        .body(move |_, cx| {
            let th = Theme::get(cx);
            let sp = &th.tokens.space;
            div()
                .flex()
                .flex_col()
                .gap(sp.xs)
                .child(th.text(div(), &super::parts::style_label(&th)).child(title))
                .child(th.text(div(), &style_desc(&th)).child(desc))
                .into_any_element()
        })
        .actions(vec![
            DialogAction::new("license", "I have a license").variant(Variant::Ghost),
            DialogAction::new("upgrade", "Upgrade"),
        ])
        .open(window, cx);
}

pub fn color_picker(title: &'static str, window: &mut Window, cx: &mut App) {
    Dialog::new("settings.color-picker", title)
        .body(|_, cx| {
            let th = Theme::get(cx);
            let sp = &th.tokens.space;
            let p = &th.tokens.palette;
            let mut grid = div().flex().flex_wrap().gap(sp.sm);
            for i in 0..12 {
                grid = grid.child(div().size(sp.xl).rounded(th.tokens.radius.md).border_1().border_color(p.border_strong).bg(hsla(i as f32 / 12., 0.6, 0.6, 1.)));
            }
            div()
                .flex()
                .flex_col()
                .gap(sp.sm)
                .child(th.text(div(), &style_label(&th)).child("Colors"))
                .child(grid)
                .into_any_element()
        })
        .actions(vec![DialogAction::new("cancel", "Cancel").variant(Variant::Ghost), DialogAction::new("apply", "Apply")])
        .open(window, cx);
}
