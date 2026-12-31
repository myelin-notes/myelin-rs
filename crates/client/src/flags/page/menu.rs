use super::*;

const MENU: &str = "flags-menu";
const TYPES_MENU: &str = "flags-menu-types";
const RENAME: &str = "flags-menu-rename";
const CHANGE_TYPE: &str = "flags-menu-type";
const DELETE: &str = "flags-menu-delete";
const BULK_TYPE: &str = "flags-bulk-type";

pub(super) enum Menu {
    Flag {
        flag: FlagRef,
        /// `None` opens it under the flag's row.
        at: Option<Point<Pixels>>,
        /// Whether the submenu of types is open.
        types: bool,
    },
    /// The types the selected flags can change to.
    Selected,
}

fn pick_id(kind: &flag::FlagType) -> SharedString {
    format!("flags-pick-{}", kind.id).into()
}

impl FlagsPage {
    pub(super) fn open_flag_menu(
        &mut self,
        flag: FlagRef,
        at: Option<Point<Pixels>>,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_rename(true, cx);
        self.menu = Some(Menu::Flag {
            flag,
            at,
            types: false,
        });
        focus_menu(MENU, keyboard.then(|| RENAME.into()), window);
        cx.notify();
    }

    fn open_bulk_menu(&mut self, keyboard: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.end_rename(true, cx);
        self.menu = Some(Menu::Selected);
        self.focus_types(None, keyboard, window);
        cx.notify();
    }

    pub(super) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.menu.take() {
            Some(Menu::Flag { flag, .. }) => ui::focus(&row_id(&flag), window, cx),
            Some(Menu::Selected) => ui::focus(&BULK_TYPE.into(), window, cx),
            None => return,
        }
        cx.notify();
    }

    fn set_submenu(
        &mut self,
        open: bool,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Menu::Flag { flag, types, .. }) = &mut self.menu else {
            return;
        };
        if std::mem::replace(types, open) == open {
            return;
        }
        let flag = flag.clone();
        match (keyboard, open) {
            (true, true) => self.focus_types(self.flags.type_of(&flag), true, window),
            (true, false) => ui::focus(&CHANGE_TYPE.into(), window, cx),
            _ => {}
        }
        cx.notify();
    }

    /// Focuses the menu of types, or for the keyboard the first a flag of type `current` can change to.
    fn focus_types(
        &self,
        current: Option<&flag::FlagType>,
        keyboard: bool,
        window: &mut Window,
    ) {
        let first = self.flags.types().iter().find(|t| Some(*t) != current);
        focus_menu(TYPES_MENU, first.filter(|_| keyboard).map(pick_id), window);
    }

    /// The types that `flag`, or without one the selected flags, can change to.
    fn types_menu(
        &self,
        flag: Option<&FlagRef>,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = flag.and_then(|f| self.flags.type_of(f));
        let mut items = Vec::new();
        let mut rows = Vec::new();
        for t in self.flags.types() {
            let glyph = icon(icons::FLAG_FILLED, th.tokens.space.icon_sm, t.tint());
            let item = ui::menu_item_with(pick_id(t), glyph, t.name.clone(), th, cx);
            if current == Some(t) {
                rows.push(item.aria_disabled(true).opacity(0.5).cursor_default());
                continue;
            }
            items.push((pick_id(t).into(), t.name.clone().into()));
            let (id, flag) = (t.id.clone(), flag.cloned());
            rows.push(item.on_click(cx.listener(move |this, _, window, cx| {
                let flags = match &flag {
                    Some(flag) => vec![flag.clone()],
                    None => this.flags.selection(),
                };
                this.close_menu(window, cx);
                this.edit(flags, FlagEdit::SetType(id.clone()), cx);
            })));
        }
        let me = cx.entity();
        let submenu = flag.is_some();
        let label = ui::t!(cx, flagsPage.changeType);
        let menu = ui::named(ui::menu(th), Role::Menu, TYPES_MENU, label)
            .max_w(px(260.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .children(rows);
        ui::menu_nav(menu, TYPES_MENU.into(), items, cx, move |window, cx| {
            me.update(cx, |this, cx| match submenu {
                true => this.set_submenu(false, true, window, cx),
                false => this.close_menu(window, cx),
            })
        })
        .when(submenu, |d| {
            d.on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "left" {
                    cx.stop_propagation();
                    this.set_submenu(false, true, window, cx);
                }
            }))
        })
        .into_any_element()
    }

    pub(super) fn flag_popup(&self, th: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let Some(Menu::Flag { flag, at, types }) = &self.menu else {
            return None;
        };
        let (renamed, deleted) = (flag.clone(), flag.clone());
        let rename = ui::t!(cx, library.itemMenu.rename);
        let change = ui::t!(cx, flagsPage.changeType);
        let delete = ui::t!(cx, flagsPage.delete);
        let items = vec![
            (RENAME.into(), rename.clone()),
            (CHANGE_TYPE.into(), change.clone()),
            (DELETE.into(), delete.clone()),
        ];
        // Moving to another item closes the submenu.
        let submenu = |open| {
            cx.listener(move |this: &mut Self, _: &MouseMoveEvent, window, cx| {
                this.set_submenu(open, false, window, cx)
            })
        };
        let rename = ui::menu_item(RENAME, icons::PENCIL, rename, th, cx)
            .on_mouse_move(submenu(false))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.close_menu(window, cx);
                this.start_rename(&renamed, window, cx);
            }));
        let change = ui::menu_item(CHANGE_TYPE, icons::FLAG, change, th, cx);
        let change = opens_submenu(change, *types, th)
            .on_mouse_move(submenu(true))
            .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                this.set_submenu(true, e.is_keyboard(), window, cx)
            }));
        let delete = ui::menu_item_danger(DELETE, icons::TRASH, delete, th, cx)
            .on_mouse_move(submenu(false))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.close_menu(window, cx);
                this.ask_delete(vec![deleted.clone()], cx);
            }));
        let flyout = types.then(|| flyout(self.types_menu(Some(flag), th, cx), 0));
        let change = div().flex().flex_col().relative().child(change);
        let label = ui::t!(cx, canvas.flags.title);
        let menu = ui::named(ui::menu(th), Role::Menu, MENU, label)
            .child(rename)
            .child(change.children(flyout))
            .child(menu_separator(th))
            .child(delete);
        let (by_key, by_press) = (cx.entity(), cx.entity());
        let menu = ui::menu_nav(menu, MENU.into(), items, cx, move |window, cx| {
            by_key.update(cx, |this, cx| this.close_menu(window, cx))
        })
        .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
            let on_type = ui::focus_handle(&CHANGE_TYPE.into(), cx).is_focused(window);
            if e.keystroke.key == "right" && on_type {
                cx.stop_propagation();
                this.set_submenu(true, true, window, cx);
            }
        }));
        Some(popup(*at, menu.into_any_element(), move |window, cx| {
            by_press.update(cx, |this, cx| this.close_menu(window, cx))
        }))
    }

    /// What can be done with the selected flags.
    pub(super) fn bulk_bar(
        &self,
        count: usize,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = &th.tokens.palette;
        let hover = p.on_deep.opacity(0.12);
        let height = px(if Layout::get(cx).comfortable() {
            40.
        } else {
            32.
        });
        let button = |id: &'static str, label: SharedString, glyph, text: bool| {
            ui::focusable(ui::named(div(), Role::Button, id, label.clone()), th)
                .track_focus(&ui::focus_handle(&id.into(), cx))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(7.))
                .h(height)
                .rounded(px(8.))
                .cursor_pointer()
                .hover_style(move |s| s.bg(hover))
                .child(icon(glyph, px(14.), p.on_deep))
                .map(|d| match text {
                    true => d.px(px(10.)).child(label),
                    false => d.w(height),
                })
        };
        let picking = matches!(self.menu, Some(Menu::Selected));
        let change = button(
            BULK_TYPE,
            ui::t!(cx, flagsPage.changeType),
            icons::FLAG,
            true,
        )
        .aria_expanded(picking)
        .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
            this.open_bulk_menu(e.is_keyboard(), window, cx)
        }));
        let delete = button(
            "flags-bulk-delete",
            ui::t!(cx, flagsPage.delete),
            icons::TRASH,
            true,
        )
        .on_click(cx.listener(|this, _, _, cx| this.ask_delete(this.flags.selection(), cx)));
        let clear_label = ui::t!(cx, common.clear);
        let clear = button("flags-bulk-clear", clear_label.clone(), icons::CLOSE, false)
            .tooltip(ui::tip(clear_label, None))
            .on_click(cx.listener(|this, _, _, cx| {
                this.flags.clear_selection();
                cx.notify();
            }));
        let menu = picking.then(|| {
            let me = cx.entity();
            let placed = anchored()
                .anchor(Anchor::BottomLeft)
                .offset(point(px(0.), px(-8.)));
            popup_at(placed, self.types_menu(None, th, cx), move |window, cx| {
                me.update(cx, |this, cx| this.close_menu(window, cx))
            })
        });
        let label = ui::t!(cx, flagsPage.selected, count = count);
        let bar = ui::named(div(), Role::Toolbar, "flags-bulk", label.clone())
            .occlude()
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(4.))
            .pl(px(16.))
            .pr(px(6.))
            .py(px(6.))
            .rounded(px(12.))
            .bg(p.deep)
            .text_color(p.on_deep)
            .shadow(
                th.tokens
                    .shadows
                    .elevated
                    .iter()
                    .map(ui::theme::Shadow::to_gpui)
                    .collect(),
            )
            .child(
                div()
                    .mr(px(6.))
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label),
            )
            .child(div().flex().flex_col().children(menu).child(change))
            .child(delete)
            .child(clear);
        let rise = ui::EnterAnimation::Rise;
        div()
            .absolute()
            .bottom(px(20.))
            .left_0()
            .right_0()
            .px(px(12.))
            .flex()
            .justify_center()
            .child(ui::enter(bar, "flags-bulk-enter", rise, th, window, cx))
    }
}
