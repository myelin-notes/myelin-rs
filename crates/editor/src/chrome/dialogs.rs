use gpui::{App, IntoElement, ParentElement, Styled, Window, div, hsla};
use ui::{Dialog, DialogAction, Icon, Layout, Segmented, Slider, Switch, TextInput, Theme, Variant};

use super::kit::labelled;

pub fn color_picker(title: &'static str, window: &mut Window, cx: &mut App) {
    Dialog::new("canvas.color-picker", title)
        .body(|window, cx| {
            let th = Theme::get(cx);
            let sp = th.space(Layout::get(cx));
            let hue = window.use_keyed_state("canvas.color-picker.hue-state", cx, |_, _| 0.58f32);
            let lightness = window.use_keyed_state("canvas.color-picker.light-state", cx, |_, _| 0.5f32);
            let (h, l) = (*hue.read(cx), *lightness.read(cx));
            let (hs, ls) = (hue.clone(), lightness.clone());
            div()
                .flex()
                .flex_col()
                .gap(sp.md)
                .child(div().h(sp.control_lg).w_full().rounded(th.tokens.radius.lg).border_1().border_color(th.tokens.palette.border).bg(hsla(h, 0.7, l, 1.)))
                .child(labelled("Hue", &th, Slider::new("canvas.color-picker.hue", "Hue").range(0., 1., 0.01).value(h).on_change(move |v, _, cx| hs.update(cx, |s, cx| {
                    *s = v;
                    cx.notify();
                }))))
                .child(labelled("Lightness", &th, Slider::new("canvas.color-picker.lightness", "Lightness").range(0.1, 0.9, 0.01).value(l).on_change(move |v, _, cx| ls.update(cx, |s, cx| {
                    *s = v;
                    cx.notify();
                }))))
                .child(TextInput::new("canvas.color-picker.hex", "Hex").show_label().value("#3b82f6"))
                .into_any_element()
        })
        .actions(vec![DialogAction::new("cancel", "Cancel").variant(Variant::Outline), DialogAction::new("add", "Add color")])
        .open(window, cx);
}

pub fn export(window: &mut Window, cx: &mut App) {
    Dialog::new("canvas.export", "Export")
        .description("L07 Substitution")
        .body(|_, cx| {
            let th = Theme::get(cx);
            let sp = th.space(Layout::get(cx));
            let mut formats = Segmented::new("canvas.export.format", "Format").fill();
            for f in super::sample::SHEET_FORMATS {
                formats = formats.option(format!("canvas.export.format.{}", f.to_lowercase()), *f);
            }
            div()
                .flex()
                .flex_col()
                .gap(sp.lg)
                .child(labelled("Format", &th, formats))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(sp.md)
                        .child(div().flex().flex_col().child("Include annotations").child(th.text(div(), &th.recipes.menu.shortcut).child("Drawings and notes on the page")))
                        .child(Switch::new("canvas.export.annotations", "Include annotations").checked(true)),
                )
                .into_any_element()
        })
        .actions(vec![DialogAction::new("cancel", "Cancel").variant(Variant::Outline), DialogAction::new("export", "Export")])
        .open(window, cx);
}

pub fn page_setup(window: &mut Window, cx: &mut App) {
    Dialog::new("canvas.page-setup", "Page setup")
        .body(|_, cx| {
            let th = Theme::get(cx);
            let sp = th.space(Layout::get(cx));
            let size = Segmented::new("canvas.page-setup.size", "Size")
                .fill()
                .option("canvas.page-setup.size.letter", "Letter")
                .option("canvas.page-setup.size.a4", "A4")
                .option("canvas.page-setup.size.custom", "Custom");
            div()
                .flex()
                .flex_col()
                .gap(sp.lg)
                .child(labelled("Size", &th, div().flex().flex_col().gap(sp.sm).child(size).child(th.text(div(), &th.recipes.menu.shortcut).child("Drag the page's side edges to set its width."))))
                .child(labelled(
                    "Margins",
                    &th,
                    div().flex().items_center().gap(sp.sm).child(div().w(th.recipes.menu.min_width).child(TextInput::new("canvas.page-setup.margin", "Margins").value("1"))).child("in"),
                ))
                .child(div().flex().items_center().justify_between().child("Page numbers").child(Switch::new("canvas.page-setup.numbers", "Page numbers")))
                .into_any_element()
        })
        .actions(vec![DialogAction::new("cancel", "Cancel").variant(Variant::Outline), DialogAction::new("save", "Save")])
        .open(window, cx);
}

pub fn camera(window: &mut Window, cx: &mut App) {
    Dialog::new("canvas.camera", "Take photo")
        .body(|_, cx| {
            let th = Theme::get(cx);
            let sp = th.space(Layout::get(cx));
            Theme::surface(div().flex().flex_col().items_center().justify_center().gap(sp.md).h(th.recipes.dialog.width / 2.), &th.recipes.tooltip.look.surface)
                .child(ui::icon(Icon::Camera).size(sp.icon * 2.).text_color(th.recipes.tooltip.look.text.color))
                .child(th.text(div(), &th.recipes.tooltip.look.text).child("Opening camera..."))
                .into_any_element()
        })
        .actions(vec![DialogAction::new("cancel", "Cancel").variant(Variant::Outline), DialogAction::new("capture", "Take photo")])
        .open(window, cx);
}
