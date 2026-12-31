use super::*;

pub(super) fn type_chip_id(id: &str) -> SharedString {
    format!("flags-type-{id}").into()
}

pub(super) fn chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    pressed: bool,
    th: &Theme,
    cx: &App,
) -> Stateful<Div> {
    let p = &th.tokens.palette;
    let id: ElementId = id.into();
    let hover = p.hover;
    Theme::fade(
        ui::focusable(ui::named(div(), Role::Button, id.clone(), label), th),
        &th.tokens.motion.snappy,
    )
    .track_focus(&ui::focus_handle(&id, cx))
    .flex_none()
    .flex()
    .items_center()
    .gap(px(6.))
    .h(px(if Layout::get(cx).comfortable() {
        36.
    } else {
        30.
    }))
    .px(px(12.))
    .rounded_full()
    .border_1()
    .text_size(px(12.))
    .font_weight(FontWeight::SEMIBOLD)
    .cursor_pointer()
    .map(|d| match pressed {
        true => d.bg(p.deep).border_color(p.deep).text_color(p.on_deep),
        false => d
            .border_color(p.border)
            .text_color(p.fg_soft)
            .hover_style(move |s| s.bg(hover)),
    })
}

impl FlagsPage {
    /// The types to show, which are also added and deleted here.
    pub(super) fn type_filter(
        &self,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = &th.tokens.palette;
        let filter = cx.global::<FlagsFilter>().clone();
        let active: HashSet<&str> = filter.active(self.flags.types()).collect();
        let all_label = ui::t!(cx, flagsPage.allTypes);
        let every = active.is_empty();
        let all = chip("flags-type-all", all_label.clone(), every, th, cx)
            .aria_toggled(Toggled::from(every))
            .on_click(cx.listener(|this, _, _, cx| this.filter(cx, |f| f.types.clear())))
            .child(all_label)
            .child(
                div()
                    .opacity(0.7)
                    .child(self.flags.tree().matched().to_string()),
            );
        let chips: Vec<_> = (0..self.flags.types().len())
            .map(|at| {
                let pressed = active.contains(&*self.flags.types()[at].id);
                self.type_chip(at, pressed, th, window, cx)
            })
            .collect();
        let add = (self.flags.types().len() < flag::MAX_TYPES).then(|| {
            let label = ui::t!(cx, canvas.flagTypes.addType);
            chip("flags-type-add", label.clone(), false, th, cx)
                .border_dashed()
                .on_click(cx.listener(|this, _, window, cx| {
                    let editor = &this.type_editor;
                    editor.update(cx, |t, cx| t.add(window, cx));
                }))
                .child(icon(icons::PLUS, px(14.), p.fg_soft))
                .child(label)
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .mt(px(10.))
            .child(all)
            .children(chips)
            .children(add)
    }

    fn type_chip(
        &self,
        at: usize,
        pressed: bool,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &th.tokens.palette;
        let kind = &self.flags.types()[at];
        let count = self.flags.tree().counts.get(at).copied().unwrap_or(0);
        let (id, removed) = (kind.id.clone(), kind.id.clone());
        let group = SharedString::from(format!("flags-type-group-{id}"));
        let chip = chip(type_chip_id(&id), kind.name.clone(), pressed, th, cx)
            .aria_toggled(Toggled::from(pressed))
            .on_click(cx.listener(move |this, _, _, cx| {
                let types = this.flags.types().to_vec();
                this.filter(cx, |f| f.toggle_type(&id, &types));
            }))
            .child(icon(icons::FLAG_FILLED, px(13.), kind.tint()))
            .child(div().max_w(px(160.)).truncate().child(kind.name.clone()))
            .child(div().opacity(0.7).child(count.to_string()));
        let remove = (self.flags.types().len() > 1).then(|| {
            let touch = Layout::get(cx).comfortable();
            let label = ui::t!(cx, canvas.flagTypes.remove);
            let badge = Theme::surface(
                ui::focusable(
                    ui::named(
                        div(),
                        Role::Button,
                        SharedString::from(format!("flags-type-remove-{removed}")),
                        format!("{label} {}", kind.name),
                    ),
                    th,
                ),
                &th.recipes.card,
            )
            .absolute()
            .top(px(-6.))
            .right(px(-6.))
            .size(px(if touch { 20. } else { 16. }))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tooltip(ui::tip(label, None))
            .on_click(cx.listener(move |this, _, _, cx| {
                let editor = &this.type_editor;
                editor.update(cx, |t, cx| t.remove(removed.clone(), cx))
            }))
            .child(icon(icons::CLOSE, px(10.), p.fg_soft));
            // Without a pointer there is no hover to reveal it.
            match touch {
                true => badge,
                false => badge
                    .opacity(0.)
                    .group_hover_style(group.clone(), |s| s.opacity(1.))
                    .focus_visible_style(|s| s.opacity(1.)),
            }
        });
        let editing = self.type_editor.read(cx).is_editing(&kind.id);
        let popover = editing.then(|| self.type_popover(kind, th, window, cx));
        div()
            .group(group)
            .relative()
            .flex()
            .flex_col()
            .child(chip)
            .children(remove)
            .children(popover)
            .into_any_element()
    }

    fn type_popover(
        &self,
        kind: &flag::FlagType,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = &th.tokens.palette;
        let layout = Layout::get(cx);
        let editor = &self.type_editor;
        let label = ui::t!(cx, canvas.flagTypes.name);
        let field = ui::named(div(), Role::TextInput, "flags-type-name", label)
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(36.))
            .px(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.border)
            .bg(p.card)
            .child(icon(icons::FLAG_FILLED, px(14.), kind.tint()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .children(editor.read(cx).field(th, cx)),
            );
        let done = editor.clone();
        let done = solid_button("flags-type-done", ui::t!(cx, common.done), None, th, cx)
            .h(px(32.))
            .justify_center()
            .text_size(px(12.))
            .on_click(move |_, _, cx| done.update(cx, |t, cx| t.finish(true, cx)));
        let body = flag::editing_keys(ui::controls::panel(th), editor)
            .id("flags-type-popover")
            .role(Role::Dialog)
            .aria_label(ui::t!(cx, canvas.flagTypes.edit))
            // Seven swatches, larger for a finger.
            .w(px(if layout.comfortable() { 320. } else { 256. }))
            .tab_group()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(field)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .children(flag::swatches(kind, th, layout)),
            )
            .child(done);
        let pop = ui::EnterAnimation::Pop;
        let body = ui::enter(body, "flags-type-popover-enter", pop, th, window, cx);
        let editor = editor.clone();
        popup(None, body.into_any_element(), move |_, cx| {
            editor.update(cx, |t, cx| t.finish(true, cx))
        })
    }
}
