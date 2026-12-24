use super::*;

const GUIDE: f32 = 15.;

struct Resize;

#[derive(Clone, Copy)]
struct RowState {
    current: bool,
    selected: bool,
    tint: bool,
    cursor: bool,
    ring: bool,
    drop: bool,
    dragged: bool,
}

impl Sidebar {
    /// The desktop presentation: the folders and files as one tree.
    pub(super) fn render_column(
        &mut self,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &th.tokens.palette;
        let search = self.search_field(th, window, cx);
        let header = self.header(th, cx);
        let body = self.body(th, window, cx);
        let ready = self.store.read(cx).state(cx) == LibraryState::Ready;
        let root = self.drop_target() == Some(None);
        let bounds = self.tree_bounds.clone();
        let body = div()
            .id("sidebar-explorer")
            .flex_1()
            .min_h_0()
            .relative()
            .child(
                canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(body)
            // Laid over the tree, so showing it moves nothing.
            .when(root, |d| {
                d.child(
                    div()
                        .absolute()
                        .size_full()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.signal_ink)
                        .bg(p.accent.opacity(0.08)),
                )
            })
            .on_drag_move::<dnd::DragRows>(cx.listener(
                |this, e: &gpui::DragMoveEvent<dnd::DragRows>, _, cx| {
                    this.drag_moved(e.event.position, cx)
                },
            ))
            .on_drop::<dnd::DragRows>(cx.listener(|this, _, _, cx| this.drop_rows(cx)))
            .when(ready, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, e: &gpui::MouseDownEvent, window, cx| {
                        window.prevent_default();
                        let at = Some(e.position);
                        this.open_menu(menu::Target::Empty, at, false, window, cx);
                    }),
                )
            });
        let tags = ready.then(|| self.tags_panel(th, window, cx));
        // The header draws its own menu under its button.
        let menu = self
            .menu
            .as_ref()
            .is_some_and(|m| !matches!(m.target, menu::Target::Header))
            .then(|| self.menu_layer(th, cx))
            .flatten();
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(th.tokens.fonts.ui.clone())
            .text_size(px(13.))
            .text_color(p.fg)
            .child(search)
            .child(header)
            .child(body)
            .children(tags)
            .children(menu)
            .child(self.dialogs.clone())
            .into_any_element()
    }

    fn header(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let refresh = self.refresh_button(24., th, cx);
        let sort = self.sort_button(th, cx);
        let open = matches!(
            self.menu.as_ref().map(|m| &m.target),
            Some(menu::Target::Header)
        );
        let new = header_button(
            NEW,
            ui::t!(cx, library.createNew.button),
            icons::PLUS,
            th,
            cx,
        )
        .aria_expanded(open)
        .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
            this.open_menu(menu::Target::Header, None, e.is_keyboard(), window, cx)
        }));
        let explorer = ui::t!(cx, sidebar.explorer);
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .pl(px(14.))
            .pr(px(10.))
            .py(px(6.))
            .child(
                th.text(div(), &th.recipes.text.eyebrow)
                    .child(SharedString::from(explorer.to_uppercase())),
            )
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .children(refresh)
                    .child(sort)
                    .child(
                        div()
                            .child(new)
                            .children(open.then(|| self.menu_layer(th, cx)).flatten()),
                    ),
            )
    }

    fn body(&self, th: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(state) = self.not_ready(th, cx) {
            return state;
        }
        match self.nothing_listed() {
            true => {
                let filter = self.filter();
                let text = if !filter.query.is_empty() {
                    ui::t!(cx, library.explorerTree.emptySearch)
                } else if !filter.tags.is_empty() {
                    ui::t!(cx, library.explorerTree.emptyFilter)
                } else {
                    ui::t!(cx, library.explorerTree.emptyDefault)
                };
                let empty = ui::named(
                    message(th, text.clone()),
                    Role::Status,
                    "sidebar-empty",
                    text,
                );
                if self.tree.rows().is_empty() {
                    return empty.into_any_element();
                }
                // Under the templates placeholder.
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_none()
                            .h(px(ROW_HEIGHT + 2.))
                            .child(self.list(th, window, cx)),
                    )
                    .child(empty)
                    .into_any_element()
            }
            false => self.list(th, window, cx).into_any_element(),
        }
    }

    fn nothing_listed(&self) -> bool {
        let rows = self.tree.rows();
        rows.iter().all(|r| r.id.as_ref() == TEMPLATES_PLACEHOLDER)
    }

    fn list(&self, th: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let label = ui::t!(cx, sidebar.explorer);
        let ring = self.tree.cursor().is_none();
        let shadow = th.recipes.focus.color;
        let handle = self.scroll.0.borrow().base_handle.clone();
        let bar = ui::scrollbar::scrollbar(
            "sidebar-scrollbar",
            label.clone(),
            &handle,
            th,
            window,
            cx,
        );
        let rows = uniform_list(
            "sidebar-rows",
            self.tree.rows().len(),
            cx.processor(Self::render_rows),
        )
        .track_scroll(&self.scroll)
        .size_full();
        div()
            .size_full()
            .relative()
            .child(
                ui::named(div(), Role::Tree, TREE, label)
                    .track_focus(&self.focus)
                    .tab_index(0)
                    .when(ring, |d| {
                        d.focus_visible_style(move |s| s.border_color(shadow))
                    })
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .size_full()
                    .px(px(5.))
                    .pb(px(8.))
                    .on_key_down(cx.listener(Self::key_down))
                    .child(rows),
            )
            .children(bar)
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let th = Theme::get(cx);
        let workspace = self.workspace.read(cx);
        let current = match workspace.state() {
            OpenState::Loading(id) | OpenState::Failed(id, _) => Some(id.clone()),
            _ => workspace.current().map(str::to_owned),
        };
        let keyboard = self.focus.is_focused(window) && window.last_input_was_keyboard();
        let tint = self.shows_selection(window, cx);
        let drop_on = self.drop_target().flatten().map(str::to_owned);
        let dragged = self.drag.as_ref().map(|d| d.origin.clone());
        let terms = self.search_terms();
        let range = range.start..range.end.min(self.tree.rows().len());
        range
            .map(|at| {
                let row = &self.tree.rows()[at];
                let state = RowState {
                    current: current.as_deref() == Some(&*row.id),
                    selected: self.tree.is_selected(&row.id),
                    tint: tint && self.tree.is_selected(&row.id),
                    cursor: self.tree.cursor() == Some(&*row.id),
                    ring: keyboard,
                    drop: drop_on.as_deref() == Some(&*row.id),
                    dragged: dragged.as_deref() == Some(&*row.id),
                };
                let name = self.row_label(row, cx);
                let rename = self.renaming.as_ref().filter(|r| r.id == row.id);
                self.render_row(row, name, state, rename, &terms, &th, cx)
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_row(
        &self,
        row: &TreeRow,
        name: SharedString,
        state: RowState,
        rename: Option<&Renaming>,
        terms: &[String],
        th: &Theme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = &th.tokens.palette;
        let depth = f32::from(row.depth);
        let left = PADDING + depth * INDENT + if row.folder { 0. } else { CHEVRON + GAP };
        let label = match rename {
            Some(renaming) => self.rename_field(renaming, name.clone(), th, cx),
            None => marked_name(name.clone(), terms, th),
        }
        .flex_1()
        .min_w_0();
        let end = if state.current {
            Some(ui::controls::node(th).into_any_element())
        } else if row.folder && row.files > 0 {
            Some(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(row.files.to_string())
                    .into_any_element(),
            )
        } else {
            None
        };
        let id = row.id.clone();
        let renaming = rename.is_some();
        let drag = (!renaming && !row.templates_root).then(|| dnd::DragRows { id: id.clone() });
        let me = cx.entity();
        let menu_id = id.clone();
        let ring = th.recipes.focus.color;
        ui::named(
            div(),
            Role::TreeItem,
            SharedString::from(format!("sidebar-row-{}", row.id)),
            name,
        )
        .aria_level(usize::from(row.depth) + 1)
        .aria_selected(state.selected)
        .when(row.folder, |d| d.aria_expanded(row.expanded))
        .when(state.cursor, |d| d.aria_active_descendant())
        .relative()
        .flex()
        .items_center()
        .gap(px(GAP))
        .w_full()
        .h(px(ROW_HEIGHT))
        .pl(px(left))
        .pr(px(8.))
        .rounded(px(7.))
        .border_1()
        .border_color(if state.cursor && state.ring {
            ring
        } else {
            gpui::transparent_black()
        })
        .cursor_pointer()
        .text_color(if state.current { p.fg } else { p.fg_soft })
        .when(state.tint, |d| d.bg(p.press))
        .when(state.current, |d| {
            d.bg(p.card)
                .shadow(th.tokens.shadows.card.iter().map(|s| s.to_gpui()).collect())
        })
        .when(state.drop, |d| {
            d.bg(p.accent.opacity(0.18)).border_color(p.signal_ink)
        })
        .when(state.dragged, |d| d.opacity(0.4))
        .when(!state.current && !state.tint && !state.drop, |d| {
            let (hover, fg) = (p.hover, p.fg);
            d.hover_style(move |s| s.bg(hover).text_color(fg))
        })
        // The row's own border is 1 px of its padding.
        .children((0..row.depth).map(|level| {
            div()
                .absolute()
                .top(px(-1.))
                .bottom(px(-1.))
                .left(px(GUIDE - 1. + f32::from(level) * INDENT))
                .w(px(1.))
                .bg(p.border)
        }))
        .when(row.folder, |d| {
            let chevron = if row.expanded {
                icons::DOWN
            } else {
                icons::CHEVRON_RIGHT
            };
            d.child(icon(chevron, px(CHEVRON), p.muted))
        })
        .child(icon(row.glyph, px(15.), Self::glyph_color(row, th)))
        .child(label)
        .children(end)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                this.swallow_click = this.renaming.is_some();
                if renaming {
                    window.prevent_default();
                } else {
                    this.end_rename(true, cx);
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                window.prevent_default();
                let target = menu::Target::Row(menu_id.clone());
                this.open_menu(target, Some(e.position), false, window, cx);
            }),
        )
        .on_click(cx.listener(move |this, e, window, cx| this.row_clicked(&id, e, window, cx)))
        .when_some(drag, |d, drag| {
            d.on_drag(drag, move |drag, offset, _, cx| {
                me.update(cx, |this, cx| this.begin_drag(&drag.id, offset, cx))
            })
        })
        .into_any_element()
    }
}

/// The drag strip on the panel's right edge. It reaches over the canvas, so it never covers the tree's scrollbar.
pub fn resize_handle(sidebar: &Entity<Sidebar>, window: &Window, cx: &App) -> impl IntoElement {
    let th = Theme::get(cx);
    let width = sidebar.read(cx).width;
    let dragging = sidebar.read(cx).grab.is_some();
    let id = "sidebar-resize";
    let handle = ui::focus_handle(&id.into(), cx);
    let focused = handle.is_focused(window) && window.last_input_was_keyboard();
    let line = th.tokens.palette.signal_ink;
    let update = |f: fn(&mut Sidebar, f32, &mut Context<Sidebar>)| {
        let sidebar = sidebar.clone();
        move |x: f32, cx: &mut App| sidebar.update(cx, |s, cx| f(s, x, cx))
    };
    let press = update(|s, x, cx| {
        s.grab = Some((x, s.width));
        cx.notify();
    });
    let drag = update(|s, x, cx| {
        if let Some((from, start)) = s.grab {
            s.resize(start + x - from, cx);
        }
    });
    let release = update(|s, _, cx| {
        if s.grab.take().is_some() {
            s.store_width(cx);
            cx.notify();
        }
    });
    let release_out = release.clone();
    let set = update(|s, x, cx| {
        s.resize(x, cx);
        s.store_width(cx);
    });
    let step = update(|s, by, cx| {
        s.resize(s.width + by, cx);
        s.store_width(cx);
    });
    ui::named(div(), Role::Splitter, id, ui::t!(cx, sidebar.resize))
        .aria_numeric_value(f64::from(width))
        .aria_min_numeric_value(f64::from(MIN_WIDTH))
        .aria_max_numeric_value(f64::from(MAX_WIDTH))
        .track_focus(&handle)
        .tab_index(0)
        .group(id)
        .occlude()
        .w(px(6.))
        .h_full()
        .cursor_col_resize()
        .child(
            div()
                .w(px(1.))
                .h_full()
                .when(dragging || focused, |d| d.bg(line))
                .group_hover_style(id, move |s| s.bg(line)),
        )
        .on_a11y_action(AccessibleAction::SetValue, move |data, _, cx| {
            if let Some(ActionData::NumericValue(v)) = data {
                set(*v as f32, cx);
            }
        })
        .on_key_down(move |e, _, cx| {
            let by = match e.keystroke.key.as_str() {
                "left" => -KEY_STEP,
                "right" => KEY_STEP,
                _ => return,
            };
            cx.stop_propagation();
            step(by, cx);
        })
        .on_mouse_down(MouseButton::Left, move |e, _, cx| {
            press(e.position.x.as_f32(), cx)
        })
        .on_drag(Resize, |_, _, _, cx| cx.new(|_| Empty))
        .on_drag_move::<Resize>(move |e, _, cx| drag(e.event.position.x.as_f32(), cx))
        .on_mouse_up(MouseButton::Left, move |_, _, cx| release(0., cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| release_out(0., cx))
}

/// The panel as the shell shows it: the tree, repainted only when it changes, over the sync line.
pub fn column(
    sidebar: &Entity<Sidebar>,
    sync_line: &Entity<SyncLine>,
    window: &Window,
    cx: &App,
) -> Div {
    let th = Theme::get(cx);
    let view = gpui::AnyView::from(sidebar.clone());
    // A reused view leaves its nodes out of the accessibility tree, and a field's own changes don't redraw it.
    let view = if window.is_a11y_active() || sidebar.read(cx).typing(window, cx) {
        view.into_any_element()
    } else {
        view.cached(StyleRefinement::default().size_full())
            .into_any_element()
    };
    div()
        .occlude()
        .flex()
        .flex_col()
        .bg(th.tokens.palette.sidebar)
        .child(div().flex_1().min_h_0().child(view))
        .child(sync_line.clone())
}
