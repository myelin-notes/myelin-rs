use gpui::{
    AnyElement, Context, Div, Entity, Focusable as _, KeyDownEvent, Role, Window, div,
    prelude::*, px,
};
use gpui_elements::editable_text::{
    EditableTextState, StringStorage,
    actions::{Enter, Escape},
    text_input,
};
use myelin_core::block::{Block, BlockId, BlockKind};
use ui::{Layout, Theme, icons};

use super::{Chrome, PANEL, Popover, STATUS_EDGE_PX, is_plain};
use crate::{blocks::flag, view::CanvasView};

pub(super) struct Rename {
    id: BlockId,
    state: Entity<EditableTextState>,
    was_focused: bool,
}

fn tint(types: &[flag::FlagType], id: &str) -> gpui::Hsla {
    let [r, g, b] = flag::color(types, id).map(|c| f32::from(c) / 255.0);
    gpui::rgb_to_hsla(gpui::Rgba::new(r, g, b, 1.0))
}

fn parts(block: &Block) -> (&str, &str) {
    match &block.kind {
        BlockKind::Flag { type_id, label } => (type_id, label),
        _ => ("", ""),
    }
}

fn size_of(window: &Window) -> [f32; 2] {
    let v = window.viewport_size();
    [v.width.as_f32(), v.height.as_f32()]
}

impl Chrome {
    /// Commits the typed label once its field has lost focus or its flag is gone.
    pub(super) fn settle_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.rename.as_mut() else {
            return;
        };
        let focused = r.state.read(cx).focus_handle(cx).is_focused(window);
        r.was_focused |= focused;
        if focused || !r.was_focused && self.canvas.read(cx).doc.find_block(r.id).is_some() {
            return;
        }
        let (id, text) = (r.id, r.state.read(cx).as_str().to_owned());
        self.rename = None;
        self.canvas.update(cx, |c, cx| {
            c.session.set_flag(&mut c.doc, id, None, Some(&text));
            cx.notify();
        });
    }

    fn start_rename(&mut self, id: BlockId, window: &mut Window, cx: &mut Context<Self>) {
        let canvas = self.canvas.read(cx);
        let Some((_, block)) = canvas.doc.find_block(id) else {
            return;
        };
        let label = parts(block).1.to_owned();
        let state = cx.new(|cx| EditableTextState::new(StringStorage::from(&*label), cx));
        window.focus(&state.read(cx).focus_handle(cx), cx);
        self.rename = Some(Rename {
            id,
            state,
            was_focused: false,
        });
        cx.notify();
    }

    fn label_field(&self, r: &Rename, th: &Theme, cx: &Context<Self>) -> Div {
        div()
            .w(px(180.0))
            .px_2()
            .capture_action(cx.listener(|_, _: &Enter, window, cx| {
                cx.stop_propagation();
                window.blur(cx);
                cx.notify();
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                this.rename = None;
                window.blur(cx);
                cx.notify();
            }))
            .child(
                text_input("flag-label-input")
                    .state(r.state.downgrade())
                    .placeholder(ui::t!(cx, canvas.flags.untitled))
                    .caret_color(th.recipes.field.caret)
                    .w_full(),
            )
    }

    /// What the selection bar adds for a single image or flag.
    pub(super) fn kind_controls(
        &self,
        c: &CanvasView,
        th: &Theme,
        layout: Layout,
        live: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if let Some(on) = c.session.crop_ui(&c.doc) {
            let label = if on {
                ui::t!(cx, canvas.selectionToolbar.applyCrop)
            } else {
                ui::t!(cx, canvas.selectionToolbar.crop)
            };
            out.push(
                self.bar_button(
                    th,
                    layout,
                    "crop",
                    label,
                    icons::CROP,
                    on,
                    !live,
                    None,
                    |t| t.session.toggle_crop(&mut t.doc),
                )
                .aria_selected(on)
                .into_any_element(),
            );
        }
        if let Some(url) = c.session.source_url(&c.doc) {
            let label = ui::t!(cx, canvas.selectionToolbar.openSource);
            let b = ui::bar_button(
                "open-source",
                label.clone(),
                Some(icons::EXTERNAL_LINK),
                false,
                !live,
                None,
                th,
                layout,
            )
            .tooltip(ui::tip(label, None))
            .when(live, |b| b.on_click(move |_, _, cx| cx.open_url(&url)));
            out.push(b.into_any_element());
        }
        if let Some(block) = c.session.selected_flag(&c.doc) {
            let id = block.id;
            if let Some(r) = self.rename.as_ref().filter(|r| r.id == id) {
                out.push(self.label_field(r, th, cx).into_any_element());
            } else {
                let (_, label) = parts(block);
                let shown = if label.is_empty() {
                    ui::t!(cx, canvas.flags.untitled)
                } else {
                    label.to_owned().into()
                };
                let b = ui::label_button("flag-label", shown, false, th, layout)
                    .aria_label(ui::t!(cx, canvas.flags.rename))
                    .max_w(px(192.0))
                    .truncate()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_rename(id, window, cx)
                    }));
                out.push(b.into_any_element());
            }
        }
        out
    }

    fn type_rows(
        &self,
        prefix: &'static str,
        c: &CanvasView,
        active: &str,
        th: &Theme,
        cx: &Context<Self>,
        pick: impl Fn(&mut CanvasView, &str) + Clone + 'static,
    ) -> Vec<AnyElement> {
        let types = &c.session.flag_types;
        let active = flag::resolve(types, active).map(|t| t.id.as_str());
        types
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let (id, pick) = (t.id.clone(), pick.clone());
                let glyph = ui::icon(icons::FLAG, th.tokens.space.icon_sm, tint(types, &t.id));
                ui::menu_item_with((prefix, i), glyph, t.name.clone(), th, cx)
                    .aria_selected(active == Some(t.id.as_str()))
                    .when(active == Some(t.id.as_str()), |d| {
                        d.bg(th.tokens.palette.border)
                    })
                    .on_click(self.act(move |this, _, _| pick(this, &id)))
                    .into_any_element()
            })
            .collect()
    }

    pub(super) fn flag_tool_panel(
        &self,
        c: &CanvasView,
        th: &Theme,
        cx: &Context<Self>,
    ) -> Div {
        let rows = self.type_rows("flag-type", c, &c.session.flag_type, th, cx, |t, id| {
            t.session.flag_type = id.to_owned()
        });
        ui::controls::panel(th).child(ui::controls::panel_section(
            th,
            ui::t!(cx, canvas.toolOptions.flagType),
            div().flex().flex_col().children(rows),
        ))
    }

    /// The flag count in the corner and, when open, every flag grouped by type.
    pub(super) fn flags_chip(
        &self,
        c: &CanvasView,
        th: &Theme,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let flags = c.session.flags(&c.doc);
        if flags.is_empty() {
            return None;
        }
        let open = self.popover == Some(Popover::Flags);
        let title = ui::t!(cx, canvas.flags.title);
        let chip = ui::bar_button(
            "flags-chip",
            title.clone(),
            None,
            open,
            false,
            None,
            th,
            layout,
        )
        .w_auto()
        .px_2()
        .gap_1()
        .child(ui::icon(
            icons::FLAG,
            th.space(layout).icon_sm,
            th.tokens.palette.fg_soft,
        ))
        .child(flags.len().to_string())
        .track_focus(&ui::focus_handle(&"flags-chip".into(), cx))
        .on_click(cx.listener(|this, e: &gpui::ClickEvent, window, cx| {
            this.toggle_popover(Popover::Flags, e.is_keyboard(), window, cx)
        }));
        let panel = open.then(|| self.flags_panel(c, &flags, th, layout, cx));
        let insets = c.insets.effective();
        let at = div()
            .absolute()
            .top(insets.top + px(14.0))
            .flex()
            .flex_col()
            .gap_2()
            .child(ui::bar(th, false).child(chip))
            .children(panel);
        Some(if layout.phone() {
            at.left(px(STATUS_EDGE_PX)).items_start()
        } else {
            at.right(px(STATUS_EDGE_PX)).items_end()
        })
    }

    fn flags_panel(
        &self,
        c: &CanvasView,
        flags: &[&Block],
        th: &Theme,
        layout: Layout,
        cx: &Context<Self>,
    ) -> AnyElement {
        let button = |id: gpui::ElementId, label: gpui::SharedString, glyph| {
            ui::mini_button(id, label.clone(), glyph, false, th, layout)
                .tooltip(ui::tip(label, None))
        };
        let step = |forward: bool| {
            self.act(move |this, window, _| {
                this.session.step_flag(&this.doc, forward, size_of(window))
            })
        };
        let head = div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_1().child(ui::t!(cx, canvas.flags.title)))
            .child(
                button(
                    "flag-previous".into(),
                    ui::t!(cx, canvas.flags.previous),
                    icons::UP,
                )
                .on_click(step(false)),
            )
            .child(
                button(
                    "flag-next".into(),
                    ui::t!(cx, canvas.flags.next),
                    icons::DOWN,
                )
                .on_click(step(true)),
            );
        let types = &c.session.flag_types;
        let mut rows = Vec::new();
        let mut i = 0;
        for t in types {
            let group: Vec<_> = flags
                .iter()
                .filter(|b| flag::resolve(types, parts(b).0).is_some_and(|r| r.id == t.id))
                .collect();
            if group.is_empty() {
                continue;
            }
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ui::icon(
                        icons::FLAG,
                        th.tokens.space.icon_sm,
                        tint(types, &t.id),
                    ))
                    .child(div().flex_1().truncate().child(t.name.clone()))
                    .child(group.len().to_string())
                    .into_any_element(),
            );
            for block in group {
                rows.push(self.flag_row(i, c, block, th, layout, cx));
                i += 1;
            }
        }
        ui::controls::panel(th)
            .id("flags-panel")
            .role(Role::Dialog)
            .aria_label(ui::t!(cx, canvas.flags.title))
            .track_focus(&ui::focus_handle(&PANEL.into(), cx).tab_stop(false))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if is_plain(e, "escape") {
                    cx.stop_propagation();
                    this.close_popover(window, cx);
                }
            }))
            .max_h(px(360.0))
            .overflow_y_scroll()
            .child(head)
            .children(rows)
            .into_any_element()
    }

    fn flag_row(
        &self,
        i: usize,
        c: &CanvasView,
        block: &Block,
        th: &Theme,
        layout: Layout,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = block.id;
        if let Some(r) = self
            .rename
            .as_ref()
            .filter(|r| r.id == id && c.session.selected_flag(&c.doc).is_none())
        {
            return self.label_field(r, th, cx).into_any_element();
        }
        let (type_id, label) = parts(block);
        let shown = if label.is_empty() {
            ui::t!(cx, canvas.flags.untitled)
        } else {
            label.to_owned().into()
        };
        let types = &c.session.flag_types;
        // The type button steps through the definitions.
        let next = types
            .iter()
            .position(|t| flag::resolve(types, type_id).is_some_and(|r| r.id == t.id))
            .and_then(|at| types.get((at + 1) % types.len()))
            .map(|t| t.id.clone());
        let change = ui::t!(cx, canvas.flags.changeType);
        let rename = ui::t!(cx, canvas.flags.rename);
        let remove = ui::t!(cx, canvas.flags.remove);
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div().flex_1().min_w_0().child(
                    ui::label_button(("flag-row", i), shown, false, th, layout)
                        .truncate()
                        .on_click(self.act(move |this, window, _| {
                            this.session.focus_flag(&this.doc, id, size_of(window))
                        })),
                ),
            )
            .child(
                ui::mini_button(
                    ("flag-change", i),
                    change.clone(),
                    icons::FLAG,
                    false,
                    th,
                    layout,
                )
                .tooltip(ui::tip(change, None))
                .on_click(self.act(move |this, _, _| {
                    this.session
                        .set_flag(&mut this.doc, id, next.as_deref(), None)
                })),
            )
            .child(
                ui::mini_button(
                    ("flag-rename", i),
                    rename.clone(),
                    icons::PEN,
                    false,
                    th,
                    layout,
                )
                .tooltip(ui::tip(rename, None))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.canvas.update(cx, |c, cx| {
                        c.session.selected = None;
                        cx.notify();
                    });
                    this.start_rename(id, window, cx)
                })),
            )
            .child(
                ui::mini_button(
                    ("flag-remove", i),
                    remove.clone(),
                    icons::TRASH,
                    false,
                    th,
                    layout,
                )
                .tooltip(ui::tip(remove, None))
                .on_click(self.act(move |this, _, _| {
                    this.doc.canvas_undo_boundary();
                    this.doc.remove_block(id);
                    this.doc.canvas_undo_boundary();
                })),
            )
            .into_any_element()
    }
}
