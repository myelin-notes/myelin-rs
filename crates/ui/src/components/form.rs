use super::{ChangeHandler, commit, eid, value};
use crate::{
    Icon, Layout, icon,
    theme::{Surface, Theme},
};
use gpui::{
    AnimationExt as _, App, Bounds, Pixels, Role, SharedString, SpringAnimation, Window, accesskit, div, px, spring, prelude::*,
};
use std::{cell::Cell, rc::Rc};

const SNAP: gpui::SpringConfig = spring(700., 52., 1.);

fn ring(th: &Theme) -> Vec<gpui::BoxShadow> {
    let r = &th.recipes.focus;
    vec![gpui::BoxShadow::new(px(0.), px(0.), r.color).spread_radius(r.width)]
}

fn toggled(on: bool) -> gpui::Toggled {
    if on { gpui::Toggled::True } else { gpui::Toggled::False }
}

#[derive(IntoElement)]
pub struct Switch {
    id: SharedString,
    label: SharedString,
    checked: bool,
    disabled: bool,
    on_change: Option<ChangeHandler<bool>>,
}

impl Switch {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), checked: false, disabled: false, on_change: None }
    }

    pub fn checked(mut self, c: bool) -> Self {
        self.checked = c;
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    pub fn on_change(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let r = &th.recipes.switch;
        let controlled = self.on_change.is_some();
        let (on, state) = value(&self.id, self.checked, controlled, window, cx);
        let travel = r.width - r.pad * 2. - r.thumb_w;
        let thumb_look = if on { &r.thumb_on } else { &r.thumb_off };
        let thumb = Theme::surface(div().w(r.thumb_w).h(r.thumb_h).flex_none(), thumb_look).with_spring(
            (eid(&self.id), "thumb"),
            SpringAnimation::new(SNAP).to(if on { 1.0f32 } else { 0.0 }),
            move |t, v| t.ml(travel * v),
        );
        let handler = self.on_change.clone();
        let disabled = self.disabled;
        let ring = ring(&th);
        Theme::surface(
            div()
                .id(eid(&self.id))
                .role(Role::Switch)
                .aria_label(self.label)
                .accessibility_id(self.id.clone())
                .aria_toggled(toggled(on))
                .flex()
                .flex_none()
                .items_center()
                .w(r.width)
                .h(r.height)
                .px(r.pad)
                .cursor_pointer()
                .focusable()
                .tab_stop(true),
            if on { &r.track_on } else { &r.track_off },
        )
        .focus_visible_style(move |s| s.shadow(ring.to_vec()))
        .when(disabled, |e| e.disabled(true).aria_disabled(true).opacity(0.5).cursor_not_allowed())
        .when(!disabled, |e| e.on_click(move |_, w, cx| commit(&state, controlled, !on, &handler, w, cx)))
        .child(thumb)
    }
}

#[derive(IntoElement)]
pub struct Checkbox {
    id: SharedString,
    label: SharedString,
    checked: bool,
    disabled: bool,
    on_change: Option<ChangeHandler<bool>>,
}

impl Checkbox {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), checked: false, disabled: false, on_change: None }
    }

    pub fn checked(mut self, c: bool) -> Self {
        self.checked = c;
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    pub fn on_change(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

pub(crate) fn check_box(th: &Theme, on: bool, radio: bool) -> gpui::Div {
    let r = &th.recipes.check;
    let mut look: Surface = if on { r.on.clone() } else { r.off.clone() };
    if radio {
        look.radius = th.tokens.radius.full;
    }
    Theme::surface(div().flex().flex_none().items_center().justify_center().size(r.size), &look)
}

impl RenderOnce for Checkbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let controlled = self.on_change.is_some();
        let (on, state) = value(&self.id, self.checked, controlled, window, cx);
        let handler = self.on_change.clone();
        let ring = ring(&th);
        div()
            .id(eid(&self.id))
            .role(Role::CheckBox)
            .aria_label(self.label.clone())
            .accessibility_id(self.id.clone())
            .aria_toggled(toggled(on))
            .flex()
            .items_center()
            .gap(sp.sm)
            .min_h(sp.control_sm)
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .focus_visible_style(move |s| s.shadow(ring.to_vec()))
            .when(self.disabled, |e| e.disabled(true).aria_disabled(true).opacity(0.5).cursor_not_allowed())
            .when(!self.disabled, |e| e.on_click(move |_, w, cx| commit(&state, controlled, !on, &handler, w, cx)))
            .child(check_box(&th, on, false).when(on, |e| e.child(icon(Icon::Check).size(th.tokens.space.icon_sm).text_color(th.recipes.check.mark))))
            .child(th.text(div(), &th.recipes.app.text).child(self.label))
    }
}

#[derive(IntoElement)]
pub struct RadioGroup {
    id: SharedString,
    label: SharedString,
    options: Vec<(SharedString, SharedString)>,
    selected: usize,
    on_change: Option<ChangeHandler<usize>>,
}

impl RadioGroup {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), options: Vec::new(), selected: 0, on_change: None }
    }

    pub fn option(mut self, id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        self.options.push((id.into(), label.into()));
        self
    }

    pub fn selected(mut self, i: usize) -> Self {
        self.selected = i;
        self
    }

    pub fn on_change(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for RadioGroup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let controlled = self.on_change.is_some();
        let (cur, state) = value(&self.id, self.selected, controlled, window, cx);
        let mut group = div()
            .id(eid(&self.id))
            .role(Role::RadioGroup)
            .aria_label(self.label)
            .accessibility_id(self.id.clone())
            .flex()
            .flex_col();
        for (i, (oid, label)) in self.options.into_iter().enumerate() {
            let on = i == cur;
            let handler = self.on_change.clone();
            let state = state.clone();
            let ring = ring(&th);
            group = group.child(
                div()
                    .id(eid(&oid))
                    .role(Role::RadioButton)
                    .aria_label(label.clone())
                    .accessibility_id(oid)
                    .aria_toggled(toggled(on))
                    .flex()
                    .items_center()
                    .gap(sp.sm)
                    .min_h(sp.control_sm)
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus_visible_style(move |s| s.shadow(ring.to_vec()))
                    .on_click(move |_, w, cx| commit(&state, controlled, i, &handler, w, cx))
                    .child(check_box(&th, on, true).when(on, |e| {
                        e.child(div().size(th.recipes.check.size / 3.).rounded_full().bg(th.recipes.check.mark))
                    }))
                    .child(th.text(div(), &th.recipes.app.text).child(label)),
            );
        }
        group
    }
}

#[derive(IntoElement)]
pub struct Segmented {
    id: SharedString,
    label: SharedString,
    options: Vec<(SharedString, SharedString)>,
    leads: Vec<Option<Lead>>,
    selected: usize,
    fill: bool,
    on_change: Option<ChangeHandler<usize>>,
}

/// What precedes an option's label.
#[derive(Clone, Copy)]
pub enum Lead {
    Icon(Icon),
    Swatch(gpui::Hsla),
}

impl Segmented {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), options: Vec::new(), leads: Vec::new(), selected: 0, fill: false, on_change: None }
    }

    pub fn option(mut self, id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        self.options.push((id.into(), label.into()));
        self.leads.push(None);
        self
    }

    pub fn option_lead(mut self, id: impl Into<SharedString>, label: impl Into<SharedString>, lead: Lead) -> Self {
        self.options.push((id.into(), label.into()));
        self.leads.push(Some(lead));
        self
    }

    /// Stretches the track to its container with equal-width options.
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    pub fn selected(mut self, i: usize) -> Self {
        self.selected = i;
        self
    }

    pub fn on_change(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let r = &th.recipes.segmented;
        let controlled = self.on_change.is_some();
        let (cur, state) = value(&self.id, self.selected, controlled, window, cx);
        let mut track = Theme::surface(
            div()
                .id(eid(&self.id))
                .role(Role::RadioGroup)
                .aria_label(self.label)
                .accessibility_id(self.id.clone())
                .flex()
                .gap(sp.xs / 2.)
                .p(r.pad),
            &r.track,
        );
        track = if self.fill { track.w_full() } else { track.flex_none() };
        let fill = self.fill;
        for (i, ((oid, label), lead)) in self.options.into_iter().zip(self.leads).enumerate() {
            let on = i == cur;
            let handler = self.on_change.clone();
            let state = state.clone();
            let hover = r.item.hover.clone();
            track = track.child(
                th.look(
                    div()
                        .id(eid(&oid))
                        .role(Role::RadioButton)
                        .aria_label(label.clone())
                        .accessibility_id(oid)
                        .aria_toggled(toggled(on))
                        .flex()
                        .items_center()
                        .gap(sp.gap)
                        .when(fill, |e| e.flex_1().justify_center())
                        .h(sp.control_sm - r.pad)
                        .px(sp.md)
                        .cursor_pointer()
                        .focusable()
                        .tab_stop(true),
                    if on { &r.item.selected } else { &r.item.rest },
                )
                .when(!on, |e| e.hover_style(move |s| Theme::state(s, &hover)))
                .on_click(move |_, w, cx| commit(&state, controlled, i, &handler, w, cx))
                .when_some(lead, |e, l| {
                    e.child(match l {
                        Lead::Icon(ic) => icon(ic).size(sp.icon_sm).text_color(if on { r.item.selected.text.color } else { r.item.rest.text.color }).into_any_element(),
                        Lead::Swatch(c) => div().size(sp.icon_sm).flex_none().rounded_full().border_1().border_color(th.tokens.palette.border_strong).bg(c).into_any_element(),
                    })
                })
                .child(label),
            );
        }
        track
    }
}

#[derive(IntoElement)]
pub struct Slider {
    id: SharedString,
    label: SharedString,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    on_change: Option<ChangeHandler<f32>>,
}

impl Slider {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), value: 0., min: 0., max: 1., step: 0.01, on_change: None }
    }

    pub fn value(mut self, v: f32) -> Self {
        self.value = v;
        self
    }

    pub fn range(mut self, min: f32, max: f32, step: f32) -> Self {
        (self.min, self.max, self.step) = (min, max, step);
        self
    }

    pub fn on_change(mut self, f: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let r = &th.recipes.slider;
        let controlled = self.on_change.is_some();
        let (v, state) = value(&self.id, self.value, controlled, window, cx);
        let (min, max, step) = (self.min, self.max, self.step);
        let frac = ((v - min) / (max - min)).clamp(0., 1.);
        let rail: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let set = {
            let (state, handler) = (state.clone(), self.on_change.clone());
            move |next: f32, w: &mut Window, cx: &mut App| {
                let next = ((next / step).round() * step).clamp(min, max);
                commit(&state, controlled, next, &handler, w, cx)
            }
        };
        let pick = {
            let (rail, set) = (rail.clone(), set.clone());
            move |x: Pixels, w: &mut Window, cx: &mut App| {
                let b = rail.get();
                if b.size.width > px(0.) {
                    set(min + (max - min) * ((x - b.left()) / b.size.width).clamp(0., 1.), w, cx)
                }
            }
        };
        let pick_move = pick.clone();
        let ring = ring(&th);
        let thumb_off = r.thumb_size / 2.;
        div()
            .on_children_prepainted({
                let rail = rail.clone();
                move |b, _, _| {
                    if let Some(b) = b.first() {
                        rail.set(*b)
                    }
                }
            })
            .id(eid(&self.id))
            .role(Role::Slider)
            .aria_label(self.label)
            .accessibility_id(self.id.clone())
            .aria_numeric_value(v as f64)
            .aria_min_numeric_value(min as f64)
            .aria_max_numeric_value(max as f64)
            .aria_numeric_value_step(step as f64)
            .relative()
            .flex()
            .items_center()
            .w_full()
            .h(sp.control)
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .focus_visible_style(move |s| s.shadow(ring.to_vec()))
            .on_mouse_down(gpui::MouseButton::Left, move |e, w, cx| pick(e.position.x, w, cx))
            .on_mouse_move(move |e, w, cx| {
                if e.pressed_button == Some(gpui::MouseButton::Left) {
                    pick_move(e.position.x, w, cx)
                }
            })
            .on_key_down({
                let set = set.clone();
                move |e, w, cx| {
                    let d = match e.keystroke.key.as_str() {
                        "right" | "up" => step,
                        "left" | "down" => -step,
                        _ => return,
                    };
                    set(v + d, w, cx);
                }
            })
            .on_a11y_action(accesskit::Action::Increment, {
                let set = set.clone();
                move |_, w, cx| set(v + step, w, cx)
            })
            .on_a11y_action(accesskit::Action::Decrement, move |_, w, cx| set(v - step, w, cx))
            .child(
                Theme::surface(div().relative().w_full().h(r.thickness), &r.track)
                    .child(
                        div().absolute().left_0().top_0().h_full().w(gpui::relative(frac)).rounded_full().bg(r.fill),
                    )
                    .child(
                        Theme::surface(div().absolute().top(-(r.thumb_size - r.thickness) / 2.).left(gpui::relative(frac)).ml(-thumb_off), &r.thumb)
                            .size(r.thumb_size),
                    ),
            )
    }
}
