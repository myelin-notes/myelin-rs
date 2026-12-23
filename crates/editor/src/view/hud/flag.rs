use std::collections::HashSet;

use gpui::{
    AnyElement, App, Context, Div, Entity, Focusable as _, KeyDownEvent, Role, SharedString,
    Stateful, Task, Window, div, prelude::*, px,
};
use gpui_elements::editable_text::{
    EditableTextState, StringStorage,
    actions::{Enter, Escape},
    text_input,
};
use myelin_core::{
    block::{Block, BlockId, BlockKind},
    doc::FlagEdit,
    repository::new_uuid,
};
use ui::{Layout, Theme, icons};

use super::{Chrome, PANEL, Popover, STATUS_EDGE_PX, is_plain};
use crate::{
    Gate,
    blocks::flag,
    view::{CanvasView, centring_size},
};

#[derive(Default)]
pub(super) struct State {
    /// The flag whose label is being typed.
    rename: Option<Rename>,
    /// The flag whose type choices are showing in the list.
    picking: Option<BlockId>,
    /// The type being renamed or recoloured, and its name field.
    editing: Option<(String, Entity<EditableTextState>)>,
    removal: Option<Removal>,
    removal_open: bool,
    notice: Option<SharedString>,
}

/// A type whose deletion waits for consent because flags use it.
struct Removal {
    id: String,
    name: String,
    saved: Vec<(String, BlockId)>,
    count: usize,
}

struct Rename {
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

fn save_type_name(id: &str, name: &str, cx: &mut Context<Chrome>) {
    let name = name.trim().to_owned();
    let mut types = flag::types(cx);
    let Some(t) = types.iter_mut().find(|t| t.id == id) else {
        return;
    };
    if name.is_empty() || name == t.name {
        return;
    }
    t.name = name;
    // Deferred because settling runs inside render.
    cx.defer(move |cx| flag::save_types(&types, cx));
}

/// Flags of the open canvas that resolve to type `id`.
fn open_flags(c: &CanvasView, types: &[flag::FlagType], id: &str) -> HashSet<BlockId> {
    c.doc
        .flag_blocks()
        .filter(|(_, of, _)| flag::resolve(types, of).is_some_and(|t| t.id == id))
        .map(|(block, ..)| block)
        .collect()
}

impl Chrome {
    pub(super) fn settle_types(&mut self, cx: &mut Context<Self>) {
        if self.popover != Some(Popover::Flags) {
            self.flag.picking = None;
        }
        if self.popover != Some(Popover::Flag) {
            self.commit_type_edit(cx);
            self.flag.notice = None;
        }
    }

    fn commit_type_edit(&mut self, cx: &mut Context<Self>) {
        if let Some((id, state)) = self.flag.editing.take() {
            let name = state.read(cx).as_str().to_owned();
            save_type_name(&id, &name, cx);
            cx.notify();
        }
    }

    fn start_type_edit(
        &mut self,
        id: String,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_type_edit(cx);
        let state = cx.new(|cx| EditableTextState::new(StringStorage::from(name), cx));
        window.focus(&state.read(cx).focus_handle(cx), cx);
        self.flag.editing = Some((id, state));
        cx.notify();
    }

    fn add_type(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_type_edit(cx);
        let mut types = flag::types(cx);
        if types.len() >= flag::MAX_TYPES {
            return;
        }
        // ponytail: a short notice stands in for Tauri's upgrade dialog; builds without a gate allow it.
        if types.len() >= flag::FREE_TYPES
            && cx.try_global::<Gate>().is_some_and(|g| !(g.0)(cx))
        {
            self.flag.notice = Some(ui::t!(cx, plan.features.limits.description));
            return cx.notify();
        }
        let color = flag::COLORS
            .into_iter()
            .find(|c| types.iter().all(|t| t.color != *c))
            .unwrap_or(flag::COLORS[0]);
        let name = ui::t!(cx, canvas.flagTypes.newFlag).to_string();
        let id = new_uuid();
        types.push(flag::FlagType {
            id: id.clone(),
            name: name.clone(),
            color: color.into(),
        });
        flag::save_types(&types, cx);
        let chosen = id.clone();
        self.canvas.update(cx, |c, cx| {
            c.session.flag_type = chosen;
            cx.notify();
        });
        self.start_type_edit(id, &name, window, cx);
    }

    fn recolor_type(&mut self, id: &str, color: &str, cx: &mut Context<Self>) {
        let mut types = flag::types(cx);
        if let Some(t) = types.iter_mut().find(|t| t.id == id) {
            t.color = color.into();
            flag::save_types(&types, cx);
        }
    }

    /// Asks which saved flags use the type, and asks the user before taking any with it.
    fn remove_type(&mut self, id: String, cx: &mut Context<Self>) {
        self.commit_type_edit(cx);
        self.flag.notice = None;
        let (types, target) = (flag::types(cx), id.clone());
        let used = match cx.try_global::<flag::FlagHost>().copied() {
            Some(host) => (host.used)(
                Box::new(move |of| flag::resolve(&types, of).is_some_and(|t| t.id == target)),
                cx,
            ),
            None => Task::ready(Ok(Vec::new())),
        };
        cx.spawn(async move |this, cx| {
            let saved = used.await;
            let _ = this.update(cx, |this, cx| this.ask_removal(id, saved, cx));
        })
        .detach();
    }

    fn ask_removal(
        &mut self,
        id: String,
        saved: Result<Vec<(String, BlockId)>, String>,
        cx: &mut Context<Self>,
    ) {
        let Ok(saved) = saved else {
            self.flag.notice = Some(ui::t!(cx, flagsPage.editFailed));
            return cx.notify();
        };
        let types = flag::types(cx);
        let Some(name) = types.iter().find(|t| t.id == id).map(|t| t.name.clone()) else {
            return;
        };
        let mut open = open_flags(self.canvas.read(cx), &types, &id);
        for (_, block) in &saved {
            open.remove(block);
        }
        let count = saved.len() + open.len();
        if count == 0 {
            return self.drop_type(&id, cx);
        }
        self.flag.removal = Some(Removal {
            id,
            name,
            saved,
            count,
        });
        self.flag.removal_open = true;
        cx.notify();
    }

    fn drop_type(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut types = flag::types(cx);
        types.retain(|t| t.id != id);
        flag::save_types(&types, cx);
        cx.notify();
    }

    fn confirm_removal(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.flag.removal_open) {
            return;
        }
        let Some((id, saved)) = self
            .flag
            .removal
            .as_ref()
            .map(|r| (r.id.clone(), r.saved.clone()))
        else {
            return;
        };
        let removed = match cx.try_global::<flag::FlagHost>().copied() {
            Some(host) => (host.remove)(saved, cx),
            None => Task::ready(Ok(())),
        };
        cx.spawn(async move |this, cx| {
            let done = removed.await;
            let _ = this.update(cx, |this, cx| {
                if done.is_err() {
                    this.flag.notice = Some(ui::t!(cx, flagsPage.editFailed));
                    return cx.notify();
                }
                let types = flag::types(cx);
                this.canvas.update(cx, |c, cx| {
                    let gone = open_flags(c, &types, &id);
                    c.doc.edit_flags(&gone, &FlagEdit::Remove);
                    cx.notify();
                });
                this.drop_type(&id, cx);
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn flag_removal_modal(
        &self,
        th: &Theme,
        layout: Layout,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        // The dialog outlives its close so there is content to fade out.
        let r = self.flag.removal.as_ref()?;
        let title = ui::t!(cx, canvas.flagTypes.removeTitle, name = r.name);
        let description = ui::t!(cx, canvas.flagTypes.removeDescription, count = r.count);
        let me = cx.entity();
        let cancel = ui::label_button(
            "flag-type-remove-cancel",
            ui::t!(cx, common.cancel),
            false,
            th,
            layout,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.flag.removal_open = false;
            cx.notify();
        }));
        let confirm = ui::label_button(
            "flag-type-remove-confirm",
            ui::t!(cx, canvas.flagTypes.removeConfirm),
            false,
            th,
            layout,
        )
        .on_click(cx.listener(|this, _, _, cx| this.confirm_removal(cx)));
        let body = div()
            .flex()
            .flex_col()
            .gap(th.tokens.space.md)
            .child(description)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(th.tokens.space.sm)
                    .child(cancel)
                    .child(confirm),
            );
        let dismiss = {
            let me = me.clone();
            move |_: &mut Window, cx: &mut App| {
                me.update(cx, |this, cx| {
                    this.flag.removal_open = false;
                    cx.notify();
                })
            }
        };
        let enter = move |_: &mut Window, cx: &mut App| {
            me.update(cx, |this, cx| this.confirm_removal(cx))
        };
        ui::presence(
            "flag-type-remove-presence",
            self.flag.removal_open,
            th,
            window,
            cx,
            |phase| {
                ui::controls::modal(
                    th,
                    "flag-type-remove",
                    title,
                    body,
                    dismiss,
                    enter,
                    &phase,
                    cx,
                )
                .into_any_element()
            },
        )
    }

    /// Commits the typed label once its field has lost focus or its flag is gone.
    pub(super) fn settle_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.flag.rename.as_mut() else {
            return;
        };
        let focused = r.state.read(cx).focus_handle(cx).is_focused(window);
        r.was_focused |= focused;
        if focused || !r.was_focused && self.canvas.read(cx).doc.find_block(r.id).is_some() {
            return;
        }
        let (id, text) = (r.id, r.state.read(cx).as_str().to_owned());
        self.flag.rename = None;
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
        self.flag.rename = Some(Rename {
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
                this.flag.rename = None;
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
            if let Some(r) = self.flag.rename.as_ref().filter(|r| r.id == id) {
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

    fn type_editor(
        &self,
        id: &str,
        color: &str,
        state: &Entity<EditableTextState>,
        th: &Theme,
        layout: Layout,
        cx: &Context<Self>,
    ) -> AnyElement {
        let name = div()
            .px_2()
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                cx.stop_propagation();
                this.commit_type_edit(cx);
                this.focus_popover(Popover::Flag, window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                this.flag.editing = None;
                this.focus_popover(Popover::Flag, window, cx);
                cx.notify();
            }))
            .child(
                text_input("flag-type-name")
                    .state(state.downgrade())
                    .placeholder(ui::t!(cx, canvas.flagTypes.name))
                    .caret_color(th.recipes.field.caret)
                    .w_full(),
            );
        let swatches = flag::COLORS.into_iter().enumerate().map(|(i, hex)| {
            let [r, g, b] = ui::color_picker::parse_hex(hex)
                .unwrap_or_default()
                .map(|c| f32::from(c) / 255.0);
            let target = id.to_owned();
            ui::controls::swatch(
                ("flag-color", i),
                hex,
                gpui::rgb_to_hsla(gpui::Rgba::new(r, g, b, 1.0)),
                color == hex,
                th,
                layout,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.recolor_type(&target, hex, cx)))
        });
        let done =
            ui::label_button("flag-type-done", ui::t!(cx, common.done), false, th, layout)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.commit_type_edit(cx);
                    this.focus_popover(Popover::Flag, window, cx);
                }));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(name)
            .child(div().flex().flex_wrap().gap_1().children(swatches))
            .child(done)
            .into_any_element()
    }

    pub(super) fn flag_tool_panel(
        &self,
        c: &CanvasView,
        th: &Theme,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Div {
        let types = &c.session.flag_types;
        let active = flag::resolve(types, &c.session.flag_type).map(|t| t.id.as_str());
        let mut rows = Vec::new();
        for (i, t) in types.iter().enumerate() {
            if let Some((_, state)) = self.flag.editing.as_ref().filter(|(id, _)| *id == t.id) {
                rows.push(self.type_editor(&t.id, &t.color, state, th, layout, cx));
                continue;
            }
            let glyph = ui::icon(icons::FLAG, th.tokens.space.icon_sm, tint(types, &t.id));
            let (id, edited, removed) = (t.id.clone(), t.id.clone(), t.id.clone());
            let name = t.name.clone();
            let pick = ui::menu_item_with(("flag-type", i), glyph, t.name.clone(), th, cx)
                .flex_1()
                .aria_selected(active == Some(t.id.as_str()))
                .when(active == Some(t.id.as_str()), |d| {
                    d.bg(th.tokens.palette.border)
                })
                .on_click(self.act(move |this, _, _| this.session.flag_type = id.clone()));
            let label = ui::t!(cx, canvas.flagTypes.edit);
            let edit = ui::mini_button(
                ("flag-type-edit", i),
                label.clone(),
                icons::PEN,
                false,
                th,
                layout,
            )
            .tooltip(ui::tip(label, None))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.start_type_edit(edited.clone(), &name, window, cx)
            }));
            let remove = (types.len() > 1).then(|| {
                let label = ui::t!(cx, canvas.flagTypes.remove);
                ui::mini_button(
                    ("flag-type-remove", i),
                    label.clone(),
                    icons::TRASH,
                    false,
                    th,
                    layout,
                )
                .tooltip(ui::tip(label, None))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.remove_type(removed.clone(), cx)),
                )
            });
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(pick)
                    .child(edit)
                    .children(remove)
                    .into_any_element(),
            );
        }
        let add = (types.len() < flag::MAX_TYPES).then(|| {
            ui::label_button(
                "flag-type-add",
                ui::t!(cx, canvas.flagTypes.newFlag),
                false,
                th,
                layout,
            )
            .aria_label(ui::t!(cx, canvas.flagTypes.addType))
            .on_click(cx.listener(|this, _, window, cx| this.add_type(window, cx)))
        });
        ui::controls::panel(th)
            .child(ui::controls::panel_section(
                th,
                ui::t!(cx, canvas.toolOptions.flagType),
                div().flex().flex_col().children(rows),
            ))
            .children(add)
            .children(self.flag.notice.clone())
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
            self.act(move |this, window, cx| {
                let size = centring_size(window, cx);
                this.session.step_flag(&this.doc, forward, size)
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
            .flag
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
        let change = ui::t!(cx, canvas.flags.changeType);
        let rename = ui::t!(cx, canvas.flags.rename);
        let remove = ui::t!(cx, canvas.flags.remove);
        let picking = self.flag.picking == Some(id);
        let choices = picking.then(|| {
            let types = &c.session.flag_types;
            let active = flag::resolve(types, type_id).map(|t| t.id.as_str());
            let chips = types.iter().enumerate().map(|(j, t)| {
                let picked = t.id.clone();
                ui::label_button(
                    ("flag-pick", j),
                    t.name.clone(),
                    active == Some(t.id.as_str()),
                    th,
                    layout,
                )
                .aria_selected(active == Some(t.id.as_str()))
                .child(ui::icon(
                    icons::FLAG,
                    th.tokens.space.icon_sm,
                    tint(types, &t.id),
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.flag.picking = None;
                    this.canvas.update(cx, |c, cx| {
                        c.session.set_flag(&mut c.doc, id, Some(&picked), None);
                        cx.notify();
                    });
                    cx.notify();
                }))
            });
            div().flex().flex_wrap().gap_1().pl_4().children(chips)
        });
        let row = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div().flex_1().min_w_0().child(
                    ui::label_button(("flag-row", i), shown, false, th, layout)
                        .truncate()
                        .on_click(self.act(move |this, window, cx| {
                            let size = centring_size(window, cx);
                            this.session.focus_flag(&this.doc, id, size)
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
                .aria_selected(picking)
                .tooltip(ui::tip(change, None))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.flag.picking = (!picking).then_some(id);
                    cx.notify();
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
            );
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(row)
            .children(choices)
            .into_any_element()
    }
}
