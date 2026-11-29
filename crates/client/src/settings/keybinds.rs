use super::parts::{eid, icon_box, panel, row_surface, style_desc, style_eyebrow, style_label};
use gpui::{App, ColorExt as _, Role, SharedString, Window, div, prelude::*};
use ui::{Button, Icon, Kbd, Layout, Size, Variant, theme::Theme};

const APPLE: bool = cfg!(target_vendor = "apple");

// (action, label, description, icon, keys); "mod" and "shift" expand per platform.
type Bind = (&'static str, &'static str, &'static str, Icon, &'static [&'static str]);

const APP: [Bind; 1] = [("app:command-palette", "Command Palette", "Open app commands and note navigation", Icon::Command, &["mod", "P"])];

const CANVAS: [Bind; 14] = [
    ("canvas:find", "Find in Canvas", "Search text and handwriting on this canvas", Icon::Search, &["mod", "F"]),
    ("canvas:pan", "Pan", "Hold to drag the canvas", Icon::Hand, &["Space"]),
    ("canvas:delete", "Delete", "Remove selected elements", Icon::Trash2, &["Backspace"]),
    ("canvas:tool-select", "Select Tool", "Select and move elements", Icon::MousePointer2, &["V"]),
    ("canvas:tool-pen", "Pen Tool", "Draw with the pen", Icon::PenTool, &["P"]),
    ("canvas:tool-highlighter", "Highlighter Tool", "Highlight with translucent ink", Icon::Highlighter, &["H"]),
    ("canvas:tool-eraser", "Eraser Tool", "Erase strokes", Icon::Eraser, &["E"]),
    ("canvas:tool-text", "Text Tool", "Create a new text node", Icon::Type, &["T"]),
    ("canvas:tool-flag", "Flag Tool", "Place a flag", Icon::Flag, &["B"]),
    ("canvas:tool-wheel", "Tool Wheel", "Open the tool wheel at the cursor", Icon::CircleDot, &["Right Click"]),
    ("canvas:flag-previous", "Previous Flag", "Jump to the previous flag in this canvas", Icon::Keyboard, &["["]),
    ("canvas:flag-next", "Next Flag", "Jump to the next flag in this canvas", Icon::Keyboard, &["]"]),
    ("canvas:insert-frame", "Insert Page Frame", "Place a new page frame on the canvas", Icon::Square, &["F"]),
    ("canvas:insert-embed", "Insert Media", "Insert an image, PDF, or file", Icon::ImagePlus, &["M"]),
];

const EDITOR: [Bind; 5] = [
    ("editor:bold", "Bold", "Toggle bold formatting", Icon::Bold, &["mod", "B"]),
    ("editor:italic", "Italic", "Toggle italic formatting", Icon::Italic, &["mod", "I"]),
    ("editor:underline", "Underline", "Toggle underline formatting", Icon::Underline, &["mod", "U"]),
    ("editor:strikethrough", "Strikethrough", "Toggle strikethrough formatting", Icon::Strikethrough, &["mod", "shift", "S"]),
    ("editor:code", "Code", "Toggle inline code formatting", Icon::Code, &["mod", "E"]),
];

fn part(key: &'static str) -> &'static str {
    match (key, APPLE) {
        ("mod", true) => "⌘",
        ("mod", false) => "Ctrl",
        ("shift", true) => "⇧",
        ("shift", false) => "Shift",
        _ => key,
    }
}

#[derive(IntoElement)]
struct Row(&'static Bind);

impl RenderOnce for Row {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (action, label, desc, ic, keys) = *self.0;
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let id = SharedString::from(format!("settings.keybinds.{}", action.replace(':', ".")));
        let capturing = window.use_keyed_state((eid(&id), "capturing"), cx, |_, _| false);
        let on = *capturing.read(cx);
        let hover = row_surface(&th, true);
        panel(&th)
            .id(eid(&id))
            .role(Role::Button)
            .aria_label(label)
            .accessibility_id(id.clone())
            .flex()
            .items_center()
            .gap(sp.md)
            .px(sp.md)
            .py(sp.sm)
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .hover_style(move |s| Theme::paint(s, &hover))
            .on_click(move |_, _, cx| {
                capturing.update(cx, |v, cx| {
                    *v = !*v;
                    cx.notify();
                })
            })
            .child(icon_box(&th, sp, ic))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(th.text(div(), &style_label(&th)).child(label))
                    .child(th.text(div(), &style_desc(&th)).child(desc)),
            )
            .child(if on {
                div().flex_none().child(Button::new(format!("{id}.capture"), "Press a key...").size(Size::Sm)).into_any_element()
            } else {
                div().flex().flex_none().flex_wrap().justify_end().gap(sp.xs).children(keys.iter().map(|k| Kbd::new(part(k)))).into_any_element()
            })
    }
}

fn group(th: &Theme, title: &'static str, binds: &'static [Bind]) -> impl IntoElement {
    let sp = &th.tokens.space;
    div()
        .flex()
        .flex_col()
        .gap(sp.sm)
        .child(
            div()
                .flex()
                .items_center()
                .gap(sp.sm)
                .px(sp.lg)
                .child(div().w(sp.md).h(gpui::px(1.)).bg(th.tokens.palette.muted.opacity(0.5)))
                .child(th.text(div(), &style_eyebrow(th)).child(title)),
        )
        .children(binds.iter().map(Row))
}

#[derive(IntoElement)]
pub struct Keybinds;

impl RenderOnce for Keybinds {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = &th.tokens.space;
        let title = th.text(div(), &super::parts::style_title(&th)).child("Keybinds");
        div()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mb(sp.xl)
                    .child(title)
                    .child(Button::new("settings.keybinds.reset-all", "Reset all").variant(Variant::Outline).size(Size::Sm).icon(Icon::RotateCcw).disabled(true)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp.xl + sp.md)
                    .child(group(&th, "App", &APP))
                    .child(group(&th, "Canvas", &CANVAS))
                    .child(group(&th, "Editor", &EDITOR)),
            )
    }
}
