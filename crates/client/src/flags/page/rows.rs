use super::*;

/// The checkbox and the gap after it, so a row's checkbox starts under its group's chevron.
const INDENT: f32 = 26.;

pub(super) fn row_id(FlagRef { canvas, id }: &FlagRef) -> ElementId {
    SharedString::from(format!("flags-row-{canvas}/{id}")).into()
}

fn row_height(cx: &App) -> Pixels {
    px(if Layout::get(cx).comfortable() {
        44.
    } else {
        32.
    })
}

fn row_frame(depth: u16, selected: bool, th: &Theme, cx: &App) -> Div {
    let p = &th.tokens.palette;
    let hover = p.hover;
    div()
        .relative()
        .flex()
        .items_center()
        .gap(px(2.))
        .min_h(row_height(cx))
        .ml(px(INDENT * f32::from(depth)))
        .px(px(4.))
        .mb(px(1.))
        .rounded(px(8.))
        .when(selected, |d| d.bg(p.surface))
        .hover_style(move |s| s.bg(hover))
}

/// A row's own button, after its checkbox.
fn row_button(id: ElementId, label: SharedString, th: &Theme, cx: &App) -> Stateful<Div> {
    ui::focusable(ui::named(div(), Role::Button, id.clone(), label), th)
        .track_focus(&ui::focus_handle(&id, cx))
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h(row_height(cx))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(6.))
        .cursor_pointer()
}

impl FlagsPage {
    pub(super) fn start_rename(
        &mut self,
        at: &FlagRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_rename(true, cx);
        let Some(flag) = self.flags.get(at) else {
            return;
        };
        let (canvas, label) = (at.canvas.as_str().into(), flag.label.as_str().into());
        let field = Renaming::start(canvas, label, window, cx, |this: &mut Self, cx| {
            this.end_rename(true, cx)
        });
        self.renaming = Some((at.clone(), field));
        cx.notify();
    }

    /// Unlike a note's name, a label may be blank.
    pub(super) fn end_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some((flag, field)) = self.renaming.take() else {
            return;
        };
        let typed = field.input.read(cx).as_str().trim().to_owned();
        if commit && typed != *field.name {
            self.edit(vec![flag], FlagEdit::Rename(typed), cx);
        }
        cx.notify();
    }

    fn end_rename_from_keys(
        &mut self,
        commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = self.renaming.as_ref().map(|(flag, _)| row_id(flag));
        self.end_rename(commit, cx);
        if let Some(row) = row {
            ui::focus(&row, window, cx);
        }
    }

    pub(super) fn group_row(
        &self,
        slot: Slot,
        depth: u16,
        open: bool,
        flags: Range<usize>,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = &th.tokens.palette;
        let library = self.store.read(cx).library()?;
        let (item, (id, name)) = (library.get(slot)?, library.handles(slot)?);
        let name: SharedString = match item.is_templates_root {
            true => ui::t!(cx, library.templates.title),
            false => name.clone().into(),
        };
        let color = item.color.and_then(ui::color_picker::parse_hex);
        let (glyph, color) = match item.kind {
            _ if item.is_templates_root => (icons::TEMPLATE, p.signal_ink),
            myelin_core::repository::NodeKind::Folder => (
                icons::FOLDER,
                color.map_or(p.folder[0], ui::color_picker::srgb),
            ),
            myelin_core::repository::NodeKind::File => (icons::PAGE, p.muted),
        };
        let (count, id) = (flags.len(), id.clone());
        let check = ui::controls::checkbox(
            SharedString::from(format!("flags-group-check-{id}")),
            name.clone(),
            toggled(self.flags.selected_in(flags), count),
            th,
            Layout::get(cx),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_all(Some(slot), cx)));
        let chevron = if open {
            icons::DOWN
        } else {
            icons::CHEVRON_RIGHT
        };
        let button = row_button(
            SharedString::from(format!("flags-group-{id}")).into(),
            name.clone(),
            th,
            cx,
        )
        .aria_expanded(open)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.flags.toggle_closed(&id);
            cx.notify();
        }))
        .child(icon(chevron, px(13.), p.muted))
        .child(icon(glyph, px(15.), color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.fg)
                .child(name),
        )
        .child(
            th.text(div(), &th.recipes.text.mono)
                .flex_none()
                .px(px(6.))
                .text_size(px(11.))
                .text_color(p.muted)
                .child(count.to_string()),
        );
        let row = row_frame(depth, false, th, cx);
        Some(row.child(check).child(button).into_any_element())
    }

    /// A flag's label, or the field it is renamed in.
    fn flag_button(
        &self,
        key: &FlagRef,
        label: SharedString,
        glyph: gpui::Svg,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let renaming = self.renaming.as_ref().filter(|(at, _)| at == key);
        if let Some((_, field)) = renaming {
            let untitled = ui::t!(cx, canvas.flags.untitled);
            let label = ui::t!(cx, library.itemMenu.rename);
            let field = field.field("flags-rename", "flags-rename-text", label, untitled, th);
            return div()
                .id("flags-renaming")
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                    cx.stop_propagation();
                    this.end_rename_from_keys(true, window, cx);
                }))
                .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                    cx.stop_propagation();
                    this.end_rename_from_keys(false, window, cx);
                }))
                // A press in the field doesn't end the rename.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(glyph)
                .child(field.flex_1().min_w_0());
        }
        let (open, menu) = (key.clone(), key.clone());
        row_button(row_id(key), label.clone(), th, cx)
            .on_click(cx.listener(move |this, _, window, cx| this.open(&open, window, cx)))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                if ui::opens_menu(&e.keystroke) {
                    cx.stop_propagation();
                    this.open_flag_menu(menu.clone(), None, true, window, cx);
                }
            }))
            .child(glyph)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(th.tokens.palette.fg_soft)
                    .child(label),
            )
    }

    pub(super) fn flag_row(
        &self,
        at: usize,
        depth: u16,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = &th.tokens.palette;
        let flag = self.flags.shown(at..at + 1).next()?;
        let kind = flag::resolve(self.flags.types(), &flag.type_id)?;
        let key = flag.at.clone();
        let label: SharedString = match flag.label.is_empty() {
            true => ui::t!(cx, canvas.flags.untitled),
            false => flag.label.clone().into(),
        };
        let selected = self.flags.is_selected(&key);
        let toggle = key.clone();
        let check = ui::controls::checkbox(
            SharedString::from(format!("flags-check-{}/{}", key.canvas, key.id)),
            label.clone(),
            Toggled::from(selected),
            th,
            Layout::get(cx),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.flags.select([toggle.clone()], !selected);
            cx.notify();
        }));
        let glyph = icon(icons::FLAG_FILLED, px(14.), kind.tint());
        let body = self.flag_button(&key, label, glyph, th, cx);
        let tag = div()
            .flex_none()
            .max_w(px(140.))
            .truncate()
            .px(px(8.))
            .py(px(2.))
            .rounded(px(6.))
            .bg(kind.tint().opacity(0.12))
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.fg_soft)
            .child(kind.name.clone());
        let (right, held) = (key.clone(), key.clone());
        let me = cx.entity();
        let row = row_frame(depth, selected, th, cx)
            .id(SharedString::from(format!(
                "flags-item-{}/{}",
                key.canvas, key.id
            )))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    this.open_flag_menu(right.clone(), Some(e.position), false, window, cx);
                }),
            )
            .child(check)
            .child(body)
            .child(tag);
        let row = ui::controls::long_press(row, move |at, window, cx| {
            me.update(cx, |this, cx| {
                this.open_flag_menu(held.clone(), Some(at), false, window, cx);
            });
        });
        // Opened by the keyboard, it goes under its row.
        let below = matches!(
            &self.menu,
            Some(Menu::Flag { flag: of, at: None, .. }) if *of == key
        )
        .then(|| self.flag_popup(th, cx))
        .flatten();
        let item = div().flex().flex_col().child(row).children(below);
        Some(item.into_any_element())
    }
}
