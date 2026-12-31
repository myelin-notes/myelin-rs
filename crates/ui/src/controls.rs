use std::rc::Rc;

use gpui::{
    App, ColorExt as _, DispatchPhase, Div, ElementId, Entity, HitboxBehavior, Hsla,
    IntoElement, LongPressEvent, MouseButton, Pixels, Point, Role, SharedString, Stateful,
    Toggled, TouchPhase, Window, canvas, div, prelude::*, px, relative,
};

use gpui_elements::editable_text::{
    EditableTextElement, EditableTextState,
    actions::{Enter, Escape},
    text_input,
};

use crate::{
    Layout, Theme,
    hud::{icon, icons},
    theme::{Fill, Shadow},
    track::{Track, on_set_value, pointer_track},
};

const PANEL_WIDTH: f32 = 240.;

pub fn panel(th: &Theme) -> Div {
    let s = &th.tokens.space;
    Theme::surface(
        div()
            .occlude()
            .flex()
            .flex_col()
            .gap(s.md)
            .p(s.md)
            .w(px(PANEL_WIDTH)),
        &th.recipes.popover,
    )
}

pub fn panel_section(
    th: &Theme,
    label: impl Into<SharedString>,
    content: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(th.tokens.space.sm)
        .child(th.text(div(), &th.recipes.text.muted).child(label.into()))
        .child(content)
}

pub fn option_section(
    th: &Theme,
    label: impl Into<SharedString>,
    content: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_col()
        .px(px(10.))
        .pt(px(12.))
        .pb(px(2.))
        .child(
            th.text(div().mb(px(9.)), &th.recipes.text.eyebrow)
                .child(label.into()),
        )
        .child(content)
}

fn swatch_size(th: &Theme, layout: Layout) -> Pixels {
    if layout.comfortable() {
        th.space(layout).control_sm
    } else {
        px(26.)
    }
}

pub fn swatch(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    color: Hsla,
    selected: bool,
    th: &Theme,
    layout: Layout,
) -> Stateful<Div> {
    let p = &th.tokens.palette;
    let ring = &th.recipes.selected;
    let swatch = Theme::fade(
        crate::focusable(crate::named(div(), Role::Button, id, label), th),
        &th.tokens.motion.smooth,
    )
    .aria_selected(selected)
    .flex_none()
    .size(swatch_size(th, layout))
    .rounded(th.tokens.radius.sm)
    .bg(color)
    .cursor_pointer()
    .hover_style(|s| s.scale(1.06));
    if !selected {
        return swatch.border_1().border_color(p.border_strong);
    }
    // The border covers the outer half, which leaves a gap between the ring and the color.
    let gap = Shadow {
        inset: true,
        ..Shadow::ring(ring.width.as_f32() * 2., p.card)
    }
    .to_gpui();
    let focus = th.recipes.focus.color;
    swatch
        .border(ring.width)
        .border_color(ring.color)
        .shadow(vec![gap])
        // The border would hide the usual inset focus ring, so it takes the focus color instead.
        .focus_visible_style(move |s| s.border_color(focus))
}

/// Wraps `swatch` with a corner delete badge: shown on hover, always on touch since there is no hover.
pub fn removable_swatch(
    id: impl Into<ElementId>,
    swatch: Stateful<Div>,
    th: &Theme,
    layout: Layout,
    cx: &App,
    on_remove: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let group: SharedString = format!("{id}").into();
    let (size, glyph) = if layout.comfortable() {
        (px(20.), px(12.))
    } else {
        (px(14.), px(10.))
    };
    let color = th.recipes.field.placeholder;
    let badge = Theme::surface(
        crate::focusable(
            crate::named(
                div(),
                Role::Button,
                ElementId::from(SharedString::from(format!("{id}.remove"))),
                crate::t!(cx, colorPicker.removeColor),
            ),
            th,
        ),
        &th.recipes.card,
    )
    .absolute()
    .top(px(-4.))
    .right(px(-4.))
    .size(size)
    .rounded_full()
    .flex()
    .items_center()
    .justify_center()
    .cursor_pointer()
    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    .on_click(move |_, w, cx| {
        cx.stop_propagation();
        on_remove(w, cx);
    })
    .child(icon(icons::CLOSE, glyph, color));
    let badge = if layout.comfortable() {
        badge
    } else {
        badge
            .invisible()
            .group_hover_style(group.clone(), |s| s.visible())
    };
    div()
        .id(id)
        .group(group)
        .relative()
        .flex_none()
        .child(swatch)
        .child(badge)
}

pub fn swatch_add(
    id: impl Into<ElementId>,
    th: &Theme,
    layout: Layout,
    cx: &App,
) -> Stateful<Div> {
    let s = th.space(layout);
    let p = &th.tokens.palette;
    let fg = p.fg;
    Theme::fade(
        crate::focusable(
            crate::named(div(), Role::Button, id, crate::t!(cx, colorPicker.addColor)),
            th,
        ),
        &th.tokens.motion.snappy,
    )
    .flex_none()
    .flex()
    .items_center()
    .justify_center()
    .size(swatch_size(th, layout))
    .rounded(th.tokens.radius.sm)
    .border(px(1.5))
    .border_color(p.control_edge)
    .group("swatch-add")
    .cursor_pointer()
    .hover_style(|st| st.scale(1.06))
    .child(
        icon(icons::PLUS, s.icon_sm, p.muted)
            .group_hover_style("swatch-add", move |st| st.text_color(fg)),
    )
}

/// The mint dot that marks the live choice.
pub fn node(th: &Theme) -> Div {
    let p = &th.tokens.palette;
    div()
        .flex_none()
        .size(px(6.))
        .rounded_full()
        .bg(p.accent)
        .shadow(vec![Shadow::ring(1.5, p.signal_ink).to_gpui()])
}

/// What sits before a segment's label.
#[derive(Clone, Copy)]
pub enum Lead {
    Icon(&'static str),
    Color(Hsla),
}

/// Items are (id, lead, label).
pub fn segmented(
    th: &Theme,
    items: &[(impl Into<SharedString> + Clone, Option<Lead>, SharedString)],
    selected: usize,
    cx: &App,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let r = &th.recipes.segmented;
    let on_select: crate::OnSelect = Rc::new(on_select);
    let ids: Rc<[ElementId]> = items
        .iter()
        .map(|(id, ..)| ElementId::from(id.clone().into()))
        .collect();
    let row = Theme::surface(div().flex().items_center().p(r.pad).gap(r.pad), &r.track);
    row.children(items.iter().enumerate().map(|(i, (id, lead, label))| {
        let id: SharedString = id.clone().into();
        let on_sel = i == selected;
        let look = if on_sel {
            &r.item.selected
        } else {
            &r.item.rest
        };
        let (hover, on) = (r.item.hover.text.color, on_select.clone());
        let (shadow_fade, fill_fade) = (
            th.tokens.motion.snappy.clone(),
            th.tokens.motion.snappy.clone(),
        );
        let sel = &r.item.selected.surface;
        // Opaque fill-to-fill fade, with the shadow on a layer beneath, so nothing translucent ever shows its own shadow.
        let rest_fill = match r.track.fill {
            Fill::Solid(c) => c,
            _ => gpui::transparent_black(),
        };
        let pill_id =
            |suffix: &str| ElementId::from(SharedString::from(format!("{id}.{suffix}")));
        let layer = |d: Stateful<Div>| d.absolute().size_full().rounded(sel.radius);
        let shadow = layer(div().id(pill_id("shadow")))
            .shadow(sel.shadows.iter().map(Shadow::to_gpui).collect())
            .opacity(if on_sel { 1. } else { 0. })
            .transitions(move |t| t.opacity(shadow_fade));
        let fill = layer(div().id(pill_id("fill")))
            .bg(if on_sel {
                match sel.fill {
                    Fill::Solid(c) => c,
                    _ => rest_fill,
                }
            } else {
                rest_fill
            })
            .transitions(move |t| t.bg(fill_fade));
        let radio = crate::radio(
            crate::named(div(), Role::RadioButton, id.clone(), label.clone()),
            &ids,
            i,
            selected,
            th,
            cx,
            on.clone(),
        );
        let item = th
            .text(
                Theme::fade(radio, &th.tokens.motion.snappy).aria_selected(on_sel),
                &look.text,
            )
            .relative()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(5.))
            .cursor_pointer()
            .child(shadow)
            .child(fill)
            .children(lead.map(|lead| {
                match lead {
                    Lead::Icon(glyph) => icon(glyph, px(14.), look.text.color)
                        .relative()
                        .into_any_element(),
                    Lead::Color(color) => div()
                        .relative()
                        .size(px(14.))
                        .rounded_full()
                        .bg(color)
                        .border_1()
                        .border_color(look.text.color.opacity(0.35))
                        .into_any_element(),
                }
            }))
            .child(div().relative().child(label.clone()));
        let item = if on_sel {
            item
        } else {
            item.hover_style(move |s| s.text_color(hover))
        };
        item.on_click(move |_, w, cx| on(i, w, cx))
    }))
}

/// What is typed into, without a frame of its own.
pub fn text_field(
    id: impl Into<ElementId>,
    state: &Entity<EditableTextState>,
    placeholder: impl Into<SharedString>,
    th: &Theme,
) -> EditableTextElement {
    let field = &th.recipes.field;
    text_input(id)
        .state(state.downgrade())
        .placeholder(placeholder.into())
        .placeholder_color(th.tokens.palette.muted)
        .caret_color(field.caret)
        .selection_color(field.selection)
        .whitespace_nowrap()
        .w_full()
}

/// `Mixed` is for a group with only some of it checked.
pub fn checkbox(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    state: Toggled,
    th: &Theme,
    layout: Layout,
) -> Stateful<Div> {
    let r = &th.recipes.check;
    let (surface, mark) = match state {
        Toggled::True => (&r.on, Some(icons::CHECK)),
        Toggled::Mixed => (&r.on, Some(icons::MINIMIZE)),
        Toggled::False => (&r.off, None),
    };
    let square = Theme::surface(div(), surface)
        .size(r.size)
        .flex()
        .items_center()
        .justify_center()
        .children(mark.map(|glyph| icon(glyph, r.size - px(4.), r.mark)));
    crate::focusable(crate::named(div(), Role::CheckBox, id, label), th)
        .aria_toggled(state)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(if layout.comfortable() { 36. } else { 24. }))
        .rounded(px(6.))
        .cursor_pointer()
        .child(square)
}

pub fn switch(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    th: &Theme,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let r = &th.recipes.switch;
    let (track, thumb) = if on {
        (&r.track_on, &r.thumb_on)
    } else {
        (&r.track_off, &r.thumb_off)
    };
    let base = Theme::surface(
        Theme::fade(
            crate::focusable(crate::named(div(), Role::Switch, id.clone(), label), th),
            &th.tokens.motion.smooth,
        )
        .aria_toggled(if on { Toggled::True } else { Toggled::False }),
        track,
    )
    .relative()
    .flex_none()
    .w(r.width)
    .h(r.height)
    .cursor_pointer();
    let (knob, fade) = (
        th.tokens.motion.knob.clone(),
        th.tokens.motion.smooth.clone(),
    );
    let left = if on {
        r.width - r.pad - r.thumb_w
    } else {
        r.pad
    };
    let thumb = Theme::surface(
        div().id(ElementId::from(SharedString::from(format!("{id}.knob")))),
        thumb,
    )
    .absolute()
    .top((r.height - r.thumb_h) / 2.)
    .left(left)
    .w(r.thumb_w)
    .h(r.thumb_h)
    .transitions(move |t| t.left(knob).bg(fade));
    base.child(thumb)
}

/// A titled row for `setting_group`: text on the left, `control` on the right.
pub fn setting_row(
    th: &Theme,
    layout: Layout,
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    control: impl IntoElement,
) -> Div {
    let r = &th.recipes.text;
    let text = div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .min_w_0()
        .child(
            th.text(div(), &r.label)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .children(description.map(|d| {
            th.text(div().max_w(px(440.)).line_height(relative(1.5)), &r.muted)
                .child(d)
        }));
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(20.))
        .px(th.space(layout).pad + px(2.))
        .py(px(14.))
        .w_full()
        .child(text)
        .child(div().flex_none().child(control))
}

/// Rounds a hoverable row at the ends of a `setting_group`, since gpui clips children to rectangles, not the card's corners.
pub fn group_ends<E: Styled>(el: E, th: &Theme, first: bool, last: bool) -> E {
    let r = th.recipes.card.radius;
    let el = if first { el.rounded_t(r) } else { el };
    if last { el.rounded_b(r) } else { el }
}

/// A card of `setting_row`s (or row-shaped items) separated by dividers.
pub fn setting_group(th: &Theme, rows: impl IntoIterator<Item = impl IntoElement>) -> Div {
    let line = th.tokens.palette.divider;
    let mut group = Theme::surface(div().flex().flex_col().overflow_hidden(), &th.recipes.card);
    for (i, row) in rows.into_iter().enumerate() {
        if i > 0 {
            group = group.child(div().h(px(1.)).w_full().bg(line));
        }
        group = group.child(row);
    }
    group
}

pub fn value_readout(th: &Theme, text: impl Into<SharedString>) -> Div {
    value_box(th).child(text.into())
}

pub fn value_box(th: &Theme) -> Div {
    let f = &th.recipes.field.surface.rest;
    let s = &th.tokens.space;
    th.text(
        Theme::surface(
            div()
                .flex()
                .items_center()
                .justify_end()
                .flex_none()
                .px(s.sm)
                .w(px(60.))
                .h(px(28.)),
            f,
        ),
        &th.recipes.text.mono,
    )
    .text_size(px(12.))
    .text_color(th.tokens.palette.fg)
    .rounded(th.tokens.radius.md)
}

/// Maps a pointer coordinate on the track to a value, snapped to `step` (when positive) and clamped to `[min, max]`.
pub fn slider_value(
    pos: f32,
    track_start: f32,
    track_len: f32,
    min: f32,
    max: f32,
    step: f32,
) -> f32 {
    if track_len <= 0. || max <= min {
        return min;
    }
    let raw = min + ((pos - track_start) / track_len).clamp(0., 1.) * (max - min);
    let snapped = if step > 0. {
        min + ((raw - min) / step).round() * step
    } else {
        raw
    };
    snapped.clamp(min, max)
}

/// The value a slider takes for `key`: arrows step, Page keys take ten steps, Home and End jump to the ends.
pub fn slider_key(key: &str, value: f32, min: f32, max: f32, step: f32) -> Option<f32> {
    let step = if step > 0. { step } else { (max - min) / 100. };
    let v = match key {
        "left" | "down" => value - step,
        "right" | "up" => value + step,
        "pagedown" => value - 10. * step,
        "pageup" => value + 10. * step,
        "home" => min,
        "end" => max,
        _ => return None,
    };
    Some(v.clamp(min, max))
}

#[allow(clippy::too_many_arguments)]
pub fn slider(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    th: &Theme,
    layout: Layout,
    on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let r = &th.recipes.slider;
    let thumb = r.thumb_size;
    let hit = th.space(layout).control_xs.max(thumb);
    let frac = if max > min {
        ((value - min) / (max - min)).clamp(0., 1.)
    } else {
        0.
    };
    let track = Track::default();
    let on_change = Rc::new(on_change);
    let by_a11y = on_change.clone();
    let inner = div()
        .absolute()
        .left(thumb / 2.)
        .right(thumb / 2.)
        .top_0()
        .bottom_0()
        .child(track.measure())
        .child(Theme::surface(
            div()
                .absolute()
                .top((hit - r.thickness) / 2.)
                .left_0()
                .w_full()
                .h(r.thickness),
            &r.track,
        ))
        .child(
            div()
                .absolute()
                .top((hit - r.thickness) / 2.)
                .left_0()
                .w(relative(frac))
                .h(r.thickness)
                .rounded_full()
                .bg(r.fill),
        )
        .child(Theme::surface(
            div()
                .absolute()
                .top((hit - thumb) / 2.)
                .left(relative(frac))
                .ml(-(thumb / 2.))
                .size(thumb),
            &r.thumb,
        ));
    let by_key = on_change.clone();
    let el = crate::focusable(crate::named(div(), Role::Slider, id.clone(), label), th)
        .aria_numeric_value(f64::from(value))
        .aria_min_numeric_value(f64::from(min))
        .aria_max_numeric_value(f64::from(max))
        .on_key_down(move |e, w, cx| {
            if let Some(v) = slider_key(&e.keystroke.key, value, min, max, step)
                .filter(|_| !e.keystroke.modifiers.modified())
            {
                cx.stop_propagation();
                by_key(v, w, cx);
            }
        });
    let el = on_set_value(el, move |v, w, cx| {
        by_a11y((v as f32).clamp(min, max), w, cx)
    });
    pointer_track(el, id, &track, move |[x, _], w, cx| {
        on_change(slider_value(x, 0., 1., min, max, step), w, cx)
    })
    .relative()
    .w_full()
    .h(hit)
    .cursor_pointer()
    .child(inner)
}

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A centred dialog over a scrim; a click on the scrim or Escape dismisses it, Enter confirms. Both keys are captured so a focused text field inside can't swallow them.
/// Focus moves into the panel unless something inside already has it, and Tab cycles within it. When it closes, focus goes back to what had it on opening, if that still exists, after whatever hand-back the caller did.
#[allow(clippy::too_many_arguments)]
pub fn modal(
    th: &Theme,
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    content: impl IntoElement,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
    phase: &crate::PresenceState,
    cx: &App,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let title: SharedString = title.into();
    let opener = id.clone();
    let dismiss: Handler = {
        let opener = opener.clone();
        Rc::new(move |window, cx| {
            on_dismiss(window, cx);
            crate::focus::restore_opener(&opener, window, cx);
        })
    };
    let (by_click, by_key, by_action) = (dismiss.clone(), dismiss.clone(), dismiss);
    let panel_id = ElementId::from(SharedString::from(format!("{id}.panel")));
    let handle = crate::focus_handle(&panel_id, cx).tab_stop(false);
    let (trap, enter) = (handle.clone(), handle.clone());
    let panel = Theme::surface(
        crate::named(div(), Role::Dialog, panel_id, title.clone())
            .track_focus(&handle)
            .tab_group()
            .occlude()
            .flex()
            .flex_col()
            .gap(th.tokens.space.md)
            .p(th.tokens.space.md)
            .w(px(PANEL_WIDTH)),
        &th.recipes.popover,
    )
    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    .child(th.text(div(), &th.recipes.text.muted).child(title))
    .child(content);
    let panel = phase.rise(panel);
    let live = phase.live;
    let enter_focus = canvas(
        move |_, window, cx| {
            if !live {
                let opener = opener.clone();
                window.on_next_frame(move |window, cx| {
                    crate::focus::restore_opener(&opener, window, cx)
                });
            } else if !enter.contains_focused(window, cx) {
                crate::focus::remember_opener(&opener, window, cx);
                let enter = enter.clone();
                window.on_next_frame(move |window, cx| {
                    if !enter.contains_focused(window, cx) {
                        window.focus(&enter, cx);
                    }
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute();
    div()
        .id(id)
        .absolute()
        .size_full()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(th.tokens.palette.scrim)
        .on_mouse_down(MouseButton::Left, move |_, w, cx| by_click(w, cx))
        .on_key_down(move |e, window, cx| match e.keystroke.key.as_str() {
            "escape" => {
                cx.stop_propagation();
                by_key(window, cx);
            }
            // The cap only guards a window with no tab stop inside the panel.
            "tab" => {
                cx.stop_propagation();
                for _ in 0..256 {
                    if e.keystroke.modifiers.shift {
                        window.focus_prev(cx)
                    } else {
                        window.focus_next(cx)
                    }
                    if trap.contains_focused(window, cx) {
                        break;
                    }
                }
            }
            _ => {}
        })
        // A capture handler lets the action go on, and the field's own would then drop focus.
        .capture_action(move |_: &Escape, w, cx| {
            cx.stop_propagation();
            by_action(w, cx)
        })
        .capture_action(move |_: &Enter, w, cx| {
            cx.stop_propagation();
            on_confirm(w, cx)
        })
        .child(enter_focus)
        .child(panel)
}

/// `modal` over `content` with Cancel and a primary `action` button, which Escape and Enter also press. It fades with `open`, so the caller keeps `content` until it has closed.
#[allow(clippy::too_many_arguments)]
pub fn confirm_modal(
    th: &Theme,
    layout: Layout,
    id: &str,
    open: bool,
    title: impl Into<SharedString>,
    action: SharedString,
    content: impl IntoElement,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &App,
) -> Option<Stateful<Div>> {
    let part = |part: &str| SharedString::from(format!("{id}-{part}"));
    let (dismiss, confirm) = (Rc::new(on_dismiss), Rc::new(on_confirm));
    let (by_cancel, by_action) = (dismiss.clone(), confirm.clone());
    let cancel = crate::label_button(
        part("cancel"),
        crate::t!(cx, common.cancel),
        false,
        th,
        layout,
    )
    .on_click(move |_, window, cx| by_cancel(window, cx));
    let action = crate::label_button(part("confirm"), action, true, th, layout)
        .on_click(move |_, window, cx| by_action(window, cx));
    let buttons = div()
        .flex()
        .justify_end()
        .gap(th.tokens.space.sm)
        .child(cancel)
        .child(action);
    let body = div()
        .flex()
        .flex_col()
        .gap(th.tokens.space.md)
        .child(content)
        .child(buttons);
    crate::presence(part("presence"), open, th, window, cx, |phase| {
        modal(
            th,
            part("modal"),
            title,
            body,
            move |window, cx| dismiss(window, cx),
            move |window, cx| confirm(window, cx),
            &phase,
            cx,
        )
        .into_any_element()
    })
}

/// Calls `f` with the press position when a finger rests on `el`; the lift that follows is then not a tap.
/// `el` must be positioned, since the hit area fills it.
pub fn long_press(
    el: Stateful<Div>,
    f: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    el.child(
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |e: &LongPressEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && e.phase == TouchPhase::Started
                        && hitbox.is_hovered(window)
                    {
                        window.prevent_default();
                        cx.stop_propagation();
                        f(e.start_position, window, cx);
                    }
                });
            },
        )
        .absolute()
        .size_full(),
    )
}
