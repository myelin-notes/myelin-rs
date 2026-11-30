use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gpui::{AnyElement, App, Div, IntoElement, ParentElement, SharedString, Styled, Window, div};
use ui::{
    Button, DetailRow, Icon, IconButton, Item, Layout, Lead, Menu, Segmented, Size, Slider, Stepper, Swatch, Switch, TextInput, Theme, Variant, section_label,
};

use super::{
    kit::labelled,
    sample,
    tools::{Opt, TOOLS},
};

/// Option values by `tool.key`, kept across opens of the options panel.
pub type Values = Rc<RefCell<HashMap<String, f32>>>;

fn get(values: &Values, tool: &str, key: &str, default: f32) -> f32 {
    values.borrow().get(&format!("{tool}.{key}")).copied().unwrap_or(default)
}

fn set(values: &Values, tool: &str, key: &str, v: f32, cx: &mut App) {
    values.borrow_mut().insert(format!("{tool}.{key}"), v);
    cx.refresh_windows();
}

pub fn options(tool: usize, values: &Values, window: &Window, th: &Theme, cx: &App) -> AnyElement {
    let def = &TOOLS[tool];
    let sp = th.space(Layout::get(cx));
    let mut col = div().flex().flex_col().gap(sp.lg).min_w(th.recipes.menu.min_width);
    for opt in def.options {
        col = col.child(match opt {
            Opt::Color { key, label, palette, custom } => {
                let cur = get(values, def.id, key, 0.) as usize;
                let mut row = div().flex().flex_wrap().items_center().gap(sp.sm);
                for (i, c) in palette.iter().enumerate() {
                    let v = values.clone();
                    row = row.child(
                        Swatch::new(format!("canvas.options.{}.{key}.{i}", def.id), format!("{label} {}", i + 1), *c)
                            .large()
                            .selected(cur == i)
                            .on_click(move |_, _, cx| set(&v, def.id, key, i as f32, cx)),
                    );
                }
                if *custom {
                    for (i, c) in sample::CUSTOM_COLORS.iter().enumerate() {
                        let n = palette.len() + i;
                        let v = values.clone();
                        row = row.child(
                            Swatch::new(format!("canvas.options.{}.{key}.custom.{i}", def.id), "Custom color", Some(*c))
                                .large()
                                .selected(cur == n)
                                .on_click(move |_, _, cx| set(&v, def.id, key, n as f32, cx)),
                        );
                    }
                    row = row.child(
                        IconButton::new(format!("canvas.options.{}.{key}.add", def.id), Icon::Plus, "Add custom color")
                            .size(Size::Sm)
                            .on_click(|_, w, cx| super::dialogs::color_picker("Custom color", w, cx)),
                    );
                }
                labelled(label, th, row)
            }
            Opt::Size { key, label, min, max, step, default, stepper } => {
                let cur = get(values, def.id, key, *default);
                let id = format!("canvas.options.{}.{key}", def.id);
                let v = values.clone();
                let body = if *stepper {
                    div().child(
                        Stepper::new(id, *label)
                            .value(cur as i32)
                            .range(*min as i32, *max as i32, *step as i32)
                            .on_change(move |n, _, cx| set(&v, def.id, key, n as f32, cx)),
                    )
                } else {
                    let v2 = values.clone();
                    div().flex().items_center().gap(sp.md).child(div().flex_1().child(
                        Slider::new(id.clone(), *label).range(*min, *max, *step).value(cur).on_change(move |n, _, cx| set(&v, def.id, key, n, cx)),
                    )).child(
                        Stepper::new(format!("{id}.value"), *label)
                            .value(cur as i32)
                            .range(*min as i32, *max as i32, *step as i32)
                            .on_change(move |n, _, cx| set(&v2, def.id, key, n as f32, cx)),
                    )
                };
                labelled(label, th, body)
            }
            Opt::Choice { key, label, choices } => {
                let v = values.clone();
                let mut seg = Segmented::new(format!("canvas.options.{}.{key}", def.id), *label)
                    .fill()
                    .selected(get(values, def.id, key, 0.) as usize)
                    .on_change(move |i, _, cx| set(&v, def.id, key, i as f32, cx));
                for (i, (name, ic)) in choices.iter().enumerate() {
                    let oid = format!("canvas.options.{}.{key}.{i}", def.id);
                    seg = match ic {
                        Some(ic) => seg.option_lead(oid, *name, Lead::Icon(*ic)),
                        None => seg.option(oid, *name),
                    };
                }
                labelled(label, th, seg)
            }
            Opt::Toggle { key, label, default } => {
                let v = values.clone();
                let on = get(values, def.id, key, if *default { 1. } else { 0. }) > 0.5;
                labelled(
                    label,
                    th,
                    Switch::new(format!("canvas.options.{}.{key}", def.id), *label).checked(on).on_change(move |b, _, cx| set(&v, def.id, key, f32::from(b), cx)),
                )
            }
            Opt::Font { key, label } => {
                let cur = get(values, def.id, key, 5.) as usize;
                let mut menu = Menu::new(format!("canvas.options.{}.{key}.menu", def.id));
                for (i, f) in sample::FONTS.iter().enumerate() {
                    let v = values.clone();
                    menu = menu.item(Item::new(format!("canvas.options.{}.{key}.menu.{i}", def.id), *f).radio(i == cur).on_select(move |_, cx| set(&v, def.id, key, i as f32, cx)));
                }
                labelled(
                    label,
                    th,
                    div().w_full().child(menu.dropdown(
                        Button::new(format!("canvas.options.{}.{key}", def.id), sample::FONTS[cur]).variant(Variant::Secondary).icon_end(Icon::ChevronDown).full_width(),
                        window,
                        cx,
                    )),
                )
            }
            Opt::Flag { key, label } => {
                let v = values.clone();
                let mut seg = Segmented::new(format!("canvas.options.{}.{key}", def.id), *label)
                    .fill()
                    .selected(get(values, def.id, key, 0.) as usize)
                    .on_change(move |i, _, cx| set(&v, def.id, key, i as f32, cx));
                for (i, t) in sample::FLAG_TYPES.iter().enumerate() {
                    seg = seg.option_lead(format!("canvas.options.{}.{key}.{i}", def.id), t.name, Lead::Swatch(sample::hsla(t.color)));
                }
                labelled(label, th, seg)
            }
        });
    }
    if matches!(def.id, "pen" | "highlighter") {
        col = col.child(Button::new("canvas.options.save-preset", "Save as preset").icon(Icon::Plus).variant(Variant::Secondary).full_width());
    }
    col.into_any_element()
}

pub fn shelf(window: &mut Window, th: &Theme, cx: &mut App) -> AnyElement {
    let sp = th.space(Layout::get(cx));
    let mut col = div().flex().flex_col().gap(sp.xs).min_w(th.recipes.menu.min_width);
    let head = div()
        .flex()
        .items_center()
        .justify_between()
        .child(section_label("Tools & presets", th))
        .child(IconButton::new("canvas.shelf.close", Icon::X, "Close").size(Size::Sm).on_click(|_, w, cx| ui::overlay::close(w, cx, super::Panel::Shelf.id())));
    col = col.child(head).child(div().pt(sp.sm).child(section_label("Tools", th)));
    for t in TOOLS {
        let on = t.id != "flag";
        col = col.child(shelf_row(format!("canvas.shelf.tool.{}", t.id), t.label, th, on, window, cx, icon_el(t.icon, th, sp.icon)));
    }
    col = col.child(div().pt(sp.sm).child(section_label("Presets", th)));
    for p in sample::PRESETS {
        let label = format!("{} · {}px", p.name, p.size);
        let mark = super::presets::mark(p, th, false);
        col = col.child(shelf_row(format!("canvas.shelf.preset.{}", p.id), label, th, p.id != "mark-green", window, cx, mark));
    }
    col.child(Button::new("canvas.shelf.save-preset", "Save current pen as preset").icon(Icon::Plus).variant(Variant::Ghost).full_width())
        .into_any_element()
}

fn icon_el(i: Icon, th: &Theme, size: gpui::Pixels) -> AnyElement {
    ui::icon(i).size(size).text_color(th.tokens.palette.fg_soft).into_any_element()
}

fn shelf_row(id: String, label: impl Into<SharedString>, th: &Theme, on: bool, _: &mut Window, cx: &App, glyph: AnyElement) -> Div {
    let sp = th.space(Layout::get(cx));
    let label: SharedString = label.into();
    div()
        .flex()
        .items_center()
        .gap(sp.md)
        .py(sp.xs)
        .child(div().w(sp.icon).flex().justify_center().child(glyph))
        .child(div().flex_1().child(label.clone()))
        .child(Switch::new(id, label).checked(on))
}

const INSERT: &[(&str, &str, &str, Icon, Option<&str>)] = &[
    ("paste", "Paste", "Paste from the clipboard", Icon::ClipboardPaste, Some("⌘V")),
    ("frame", "Page frame", "A new page to write in", Icon::FilePlusCorner, Some("F")),
    ("embed", "Image or PDF", "Drop in files or paste a URL", Icon::ImagePlus, Some("M")),
    ("photo", "Take photo", "Capture and insert a photo", Icon::Camera, None),
    ("latex", "LaTeX", "A math block you can write equations in", Icon::Sigma, None),
    ("audio", "Audio", "Record or import a voice memo", Icon::Mic, None),
];

/// `on_pick` gets the picked item's key; the caller closes the popover.
pub fn insert(prefix: &str, on_pick: impl Fn(&str, &mut Window, &mut App) + 'static, th: &Theme) -> AnyElement {
    let _ = th;
    let on_pick = Rc::new(on_pick);
    let mut col = div().flex().flex_col().min_w(th.recipes.menu.min_width * 1.5);
    for (key, title, desc, icon, hotkey) in INSERT {
        let f = on_pick.clone();
        let row = DetailRow::new(format!("{prefix}.{key}"), *title).description(*desc).icon(*icon).on_click(move |_, w, cx| f(key, w, cx));
        col = col.child(match hotkey {
            Some(k) => row.keys(*k),
            None => row,
        });
    }
    col.into_any_element()
}

pub fn embed(th: &Theme, cx: &App) -> AnyElement {
    let sp = th.space(Layout::get(cx));
    let drop = Theme::surface(div().flex().flex_col().items_center().gap(sp.sm).p(sp.xl), &th.recipes.card)
        .border_dashed()
        .child(ui::icon(Icon::ImagePlus).size(sp.icon + sp.sm).text_color(th.tokens.palette.muted))
        .child(Button::new("canvas.embed.browse", "Click to browse").variant(Variant::Link))
        .child(th.text(div(), &th.recipes.menu.shortcut).child("or drop files here"));
    div()
        .flex()
        .flex_col()
        .gap(sp.md)
        .min_w(th.recipes.menu.min_width * 1.5)
        .child(div().flex().flex_col().child(th.text(div(), &th.recipes.dialog.description).child("Add media")).child(th.text(div(), &th.recipes.text.caption).child("Paste, drop, or pick an image or PDF.")))
        .child(drop)
        .child(div().flex().items_center().gap(sp.sm).child(div().flex_1().child(TextInput::new("canvas.embed.url", "URL").placeholder("Paste a URL"))).child(Button::new("canvas.embed.fetch", "Fetch").variant(Variant::Secondary)))
        .child(div().flex().justify_center().child(Button::new("canvas.embed.paste", "paste from clipboard").icon(Icon::ClipboardPaste).variant(Variant::Ghost).size(Size::Sm)))
        .into_any_element()
}
