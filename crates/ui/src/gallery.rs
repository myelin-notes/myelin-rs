use crate::{
    Button, Card, Checkbox, Chip, Dialog, DialogAction, Icon, IconButton, Item, Kbd, Layout, ListRow, Menu, OverlayHost, Popover,
    RadioGroup, SearchField, Segmented, Separator, Sheet, Size, Slider, Switch, Tabs, Tag, TextInput, Tone, Toolbar, Variant,
    icon, overlay, scroll_area,
    theme::{self, Family, Theme},
};
use gpui::{AnyElement, Context, Entity, IntoElement, Render, Window, div, px, prelude::*};
use std::sync::Arc;

pub struct Gallery {
    dark: bool,
    host: Entity<OverlayHost>,
    open_on_start: Option<String>,
}

impl Gallery {
    pub fn new(dark: bool, open: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Theme::set(Arc::new(if dark { theme::dark() } else { theme::light() }), cx);
        Self { dark, host: OverlayHost::install(window, cx), open_on_start: open }
    }

    fn section(th: &Theme, title: &'static str, body: impl IntoElement) -> impl IntoElement {
        let sp = &th.tokens.space;
        div()
            .flex()
            .flex_col()
            .gap(sp.sm + px(2.))
            .child(
                th.text(div(), &crate::theme::TextStyle {
                    upper: true,
                    tracking: px(1.2),
                    ..crate::theme::TextStyle::new(Family::Mono, th.tokens.text.micro, gpui::FontWeight::MEDIUM, th.tokens.palette.muted)
                })
                .child(title),
            )
            .child(body)
    }

    fn row() -> gpui::Div {
        div().flex().flex_wrap().items_center().gap(px(8.))
    }

    fn menus(window: &Window, cx: &gpui::App) -> (Menu, Menu) {
        let new = Menu::new("gallery.menu.new")
            .label("Create")
            .item(Item::new("folder", "New Folder"))
            .item(Item::new("canvas", "New Canvas").shortcut("⌘N"))
            .item(Item::new("template", "From template").submenu(|m| {
                m.item(Item::new("blank", "Blank canvas")).item(Item::new("cornell", "Cornell notes")).item(Item::new("grid", "Grid paper"))
            }))
            .separator()
            .item(Item::new("import", "Import").icon(Icon::Import));
        let item = Menu::new("gallery.menu.item")
            .item(Item::new("rename", "Rename"))
            .item(Item::new("move", "Move to…"))
            .item(Item::new("grid", "Show grid").checkbox(true))
            .item(Item::new("snap", "Snap").checkbox(false))
            .item(Item::new("pen", "Pen").radio(true))
            .item(Item::new("disabled", "Disabled").disabled(true))
            .separator()
            .item(Item::new("remove", "Remove").destructive());
        let _ = (window, cx);
        (new, item)
    }
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        Layout::update(window, cx);
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let me = cx.entity();

        if let Some(spec) = self.open_on_start.take() {
            window.defer(cx, move |window, cx| {
                let (new, item) = Gallery::menus(window, cx);
                for what in spec.split(',') {
                    match what {
                        "menu" => new.open_at(gpui::point(px(40.), px(120.)), window, cx),
                        "menu-item" => item.open_at(gpui::point(px(40.), px(120.)), window, cx),
                        "dialog" => open_dialog(window, cx),
                        "alert" => open_alert(window, cx),
                        "sheet" => open_sheet(window, cx),
                        "toast" => open_toast(window, cx),
                        _ => {}
                    }
                }
            });
        }

        let (new_menu, item_menu) = Gallery::menus(window, cx);
        let theme_switch = {
            let me = me.clone();
            Segmented::new("gallery.theme", "Theme")
                .option("gallery.theme.light", "Light")
                .option("gallery.theme.dark", "Dark")
                .selected(self.dark as usize)
                .on_change(move |i, _, cx| {
                    me.update(cx, |g, cx| {
                        g.dark = i == 1;
                        Theme::set(Arc::new(if g.dark { theme::dark() } else { theme::light() }), cx);
                    })
                })
        };

        let variants = [
            (Variant::Default, "Default"),
            (Variant::Outline, "Outline"),
            (Variant::Secondary, "Secondary"),
            (Variant::Ghost, "Ghost"),
            (Variant::Destructive, "Destructive"),
            (Variant::Link, "Link"),
        ];
        let buttons = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(Self::row().children(variants.iter().map(|(v, l)| Button::new(format!("gallery.button.{l}"), *l).variant(*v))))
            .child(Self::row().children(variants.iter().map(|(v, l)| Button::new(format!("gallery.button.{l}.icon"), *l).variant(*v).icon(Icon::Plus))))
            .child(Self::row().children(variants.iter().map(|(v, l)| Button::new(format!("gallery.button.{l}.off"), *l).variant(*v).disabled(true))))
            .child(Self::row().children([Size::Xs, Size::Sm, Size::Md, Size::Lg].into_iter().enumerate().map(|(i, s)| {
                Button::new(format!("gallery.button.size.{i}"), ["Extra small", "Small", "Default", "Large"][i]).size(s)
            })))
            .child(
                Self::row()
                    .children([Size::Xs, Size::Sm, Size::Md, Size::Lg].into_iter().enumerate().map(|(i, s)| {
                        IconButton::new(format!("gallery.iconbutton.{i}"), Icon::Settings, "Settings").size(s).variant(Variant::Outline)
                    }))
                    .child(IconButton::new("gallery.iconbutton.sel", Icon::PanelLeft, "Sidebar").selected(true))
                    .child(IconButton::new("gallery.iconbutton.off", Icon::Trash2, "Delete").disabled(true)),
            );

        let toolbar = Toolbar::new("gallery.toolbar", "Tools")
            .child(IconButton::new("gallery.tool.pen", Icon::PenLine, "Pen").tool().selected(true))
            .child(IconButton::new("gallery.tool.select", Icon::MousePointer2, "Select").tool())
            .child(IconButton::new("gallery.tool.text", Icon::Type, "Text").tool())
            .child(IconButton::new("gallery.tool.latex", Icon::Sigma, "LaTeX").tool())
            .child(IconButton::new("gallery.tool.page", Icon::FileText, "Page").tool())
            .child(div().w(px(1.)).h(px(20.)).mx(px(4.)).bg(th.recipes.separator));

        let menus = Self::row()
            .child(new_menu.clone().dropdown(Button::new("gallery.menu.new.trigger", "New").variant(Variant::Outline).icon_end(Icon::ChevronDown), window, cx))
            .child(item_menu.clone().dropdown(IconButton::new("gallery.menu.item.trigger", Icon::Ellipsis, "More").variant(Variant::Outline).into_button(), window, cx))
            .child(item_menu.context(
                th.look(
                    div().id("gallery.context-target").flex().items_center().justify_center().h(sp.control_lg).px(sp.lg),
                    &th.recipes.button.variant(Variant::Secondary).rest,
                )
                .child("Right-click me"),
            ));

        let forms = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .w_full()
            .child(TextInput::new("gallery.input.name", "Name").show_label().value("L07 Substitution"))
            .child(SearchField::new("gallery.input.search", "Search").placeholder("Search notes"))
            .child(TextInput::new("gallery.input.off", "Disabled").placeholder("Disabled").disabled(true))
            .child(row_between(&th, "Pressure", Switch::new("gallery.switch.pressure", "Pressure").checked(true)))
            .child(row_between(&th, "Snap to grid", Switch::new("gallery.switch.snap", "Snap to grid")))
            .child(row_between(&th, "Disabled", Switch::new("gallery.switch.off", "Disabled").disabled(true)))
            .child(row_between(
                &th,
                "Drawing input",
                Segmented::new("gallery.segmented.input", "Drawing input").option("gallery.segmented.input.pen", "Pen").option("gallery.segmented.input.touch", "Touch"),
            ))
            .child(Self::row().child(Checkbox::new("gallery.check.a", "Checked").checked(true)).child(Checkbox::new("gallery.check.b", "Unchecked")).child(Checkbox::new("gallery.check.c", "Disabled").disabled(true)))
            .child(
                RadioGroup::new("gallery.radio.theme", "Theme")
                    .option("gallery.radio.theme.light", "Light")
                    .option("gallery.radio.theme.dark", "Dark")
                    .option("gallery.radio.theme.system", "System"),
            )
            .child(Slider::new("gallery.slider.size", "Size").value(0.4));

        let chips = Self::row()
            .child(Chip::new("Neutral"))
            .child(Chip::new("Accent").tone(Tone::Accent))
            .child(Chip::new("Error").tone(Tone::Destructive))
            .child(Chip::new("Saved").tone(Tone::Success).icon(Icon::Check))
            .child(Tag::new("gallery.tag.a", "physics"))
            .child(Tag::new("gallery.tag.b", "selected").selected(true))
            .child(Kbd::new("⌘Z"))
            .child(Kbd::new("⇧⌘P"));

        let rows = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .w_full()
            .child(ListRow::new("gallery.row.a", "Lecture notes").icon(Icon::FileText))
            .child(ListRow::new("gallery.row.b", "Selected note").icon(Icon::FileText).selected(true))
            .child(ListRow::new("gallery.row.c", "Projects").icon(Icon::Folder).trailing(Kbd::new("12")))
            .child(Separator::horizontal());

        let tabs = Tabs::new("gallery.tabs", "Sections").tab("gallery.tabs.general", "General").tab("gallery.tabs.appearance", "Appearance").tab("gallery.tabs.shortcuts", "Shortcuts");

        let popover = Popover::new("gallery.popover", "Rename", |_, _| {
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .w(px(240.))
                .child(TextInput::new("gallery.popover.name", "Name").show_label().value("Untitled"))
                .child(Switch::new("gallery.popover.pin", "Pin to top").checked(true))
                .into_any_element()
        });

        let overlays = Self::row()
            .child(popover.trigger(Button::new("gallery.popover.trigger", "Popover").variant(Variant::Outline), window, cx))
            .child(Button::new("gallery.dialog.open", "Dialog").variant(Variant::Outline).on_click(|_, w, cx| open_dialog(w, cx)))
            .child(Button::new("gallery.alert.open", "Alert dialog").variant(Variant::Outline).on_click(|_, w, cx| open_alert(w, cx)))
            .child(Button::new("gallery.sheet.open", "Bottom sheet").variant(Variant::Outline).on_click(|_, w, cx| open_sheet(w, cx)))
            .child(Button::new("gallery.toast.open", "Toast").variant(Variant::Outline).on_click(|_, w, cx| overlay::toast(w, cx, overlay::Toast::new("gallery.toast.info", "Saved to Projects.", overlay::Tone::Success))))
            .child(Button::new("gallery.toast.error", "Error toast").variant(Variant::Outline).on_click(|_, w, cx| open_toast(w, cx)));

        let icons = Self::row().gap(px(6.)).children(Icon::ALL.iter().map(|i| {
            div().flex().items_center().justify_center().size(sp.control).child(icon(*i).size(sp.icon).text_color(th.tokens.palette.fg_soft))
        }));

        let scroller = scroll_area("gallery.scroll")
            .h(px(96.))
            .w_full()
            .child(div().flex().flex_col().children((0..12).map(|i| div().h(px(24.)).flex_none().child(format!("Scrollable row {i}")))));

        let cell = |w: f32| div().flex().flex_col().gap(px(24.)).w(px(w)).max_w_full().flex_none();
        let body = div()
            .flex()
            .flex_wrap()
            .gap(px(40.))
            .items_start()
            .child(
                cell(560.)
                    .child(Self::section(&th, "Button · variants, icons, disabled, sizes", buttons))
                    .child(Self::section(&th, "Canvas toolbar · active tool carries a myelin segment", toolbar))
                    .child(Self::section(&th, "Menus · dropdown, more, context", menus))
                    .child(Self::section(&th, "Overlays · popover, dialog, alert, sheet, toast", overlays))
                    .child(Self::section(&th, "Chips · tags · keys", chips)),
            )
            .child(
                cell(440.)
                    .child(Self::section(&th, "Input · switch · segmented · check · radio · slider", forms))
                    .child(Self::section(&th, "List rows · separator", rows))
                    .child(Self::section(&th, "Tabs", tabs))
                    .child(Self::section(&th, "Card", Card::new().child("Card content")))
                    .child(Self::section(&th, "Scroll area", scroller)),
            )
            .child(cell(520.).child(Self::section(&th, "Icons", icons)));

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(th.text(div(), &th.recipes.dialog.title).child("Myelin components"))
            .child(theme_switch);

        th.look(div().id("gallery").size_full().flex().flex_col().relative(), &th.recipes.app).child(
            scroll_area("gallery.page").flex_1().p(px(32.)).child(div().flex().flex_col().gap(px(28.)).child(header).child(body)),
        )
        .child(self.host.clone())
    }
}

fn row_between(th: &Theme, label: &'static str, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(th.text(div(), &th.recipes.app.text).child(label))
        .child(control)
        .into_any_element()
}

fn open_dialog(window: &mut Window, cx: &mut gpui::App) {
    Dialog::new("gallery.dialog", "Page setup")
        .description("Paper size and margins apply to every page in this frame.")
        .actions(vec![DialogAction::new("cancel", "Cancel").variant(Variant::Secondary), DialogAction::new("apply", "Apply")])
        .open(window, cx);
}

fn open_alert(window: &mut Window, cx: &mut gpui::App) {
    Dialog::new("gallery.alert", "Remove this canvas?")
        .description("This cannot be undone.")
        .alert()
        .actions(vec![DialogAction::new("cancel", "Cancel").variant(Variant::Secondary), DialogAction::new("remove", "Remove").variant(Variant::Destructive)])
        .open(window, cx);
}

fn open_sheet(window: &mut Window, cx: &mut gpui::App) {
    Sheet::new("gallery.sheet", "Share", |_, _| div().child("Anything can go in a sheet.").into_any_element()).open(window, cx);
}

fn open_toast(window: &mut Window, cx: &mut gpui::App) {
    overlay::toast(window, cx, overlay::Toast::new("gallery.toast", "Could not import the template.", overlay::Tone::Error).action("Retry", |_, _| {}));
}

trait IntoButton {
    fn into_button(self) -> Button;
}

impl IntoButton for IconButton {
    fn into_button(self) -> Button {
        self.button()
    }
}
