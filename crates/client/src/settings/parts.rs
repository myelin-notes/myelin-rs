use gpui::{App, ColorExt as _, Div, ElementId, FontWeight, Role, SharedString, Window, div, px, prelude::*};
use std::rc::Rc;
use ui::{
    Icon, Layout, Segmented, Switch,
    components::{ChangeHandler, Handler, Lead},
    icon,
    theme::{Family, Fill, Space, Stroke, Surface, TextStyle, Theme},
};

pub fn eid(id: &SharedString) -> ElementId {
    ElementId::from(id.clone())
}

pub fn style_title(th: &Theme) -> TextStyle {
    TextStyle::new(Family::Heading, th.tokens.text.title, FontWeight::NORMAL, th.tokens.palette.fg)
}

pub fn style_eyebrow(th: &Theme) -> TextStyle {
    TextStyle { upper: true, tracking: px(1.2), ..TextStyle::new(Family::Mono, th.tokens.text.micro, FontWeight::NORMAL, th.tokens.palette.muted) }
}

pub fn style_label(th: &Theme) -> TextStyle {
    TextStyle::new(Family::Ui, th.tokens.text.field, FontWeight::MEDIUM, th.tokens.palette.fg)
}

pub fn style_desc(th: &Theme) -> TextStyle {
    TextStyle::new(Family::Ui, th.tokens.text.small, FontWeight::NORMAL, th.tokens.palette.muted)
}

pub fn style_value(th: &Theme) -> TextStyle {
    TextStyle::new(Family::Mono, th.tokens.text.field, FontWeight::NORMAL, th.tokens.palette.muted)
}

pub fn row_surface(th: &Theme, hover: bool) -> Surface {
    let p = &th.tokens.palette;
    let fill = if hover { p.field } else { p.field.opacity(0.5) };
    Surface::new(Fill::Solid(fill), th.tokens.radius.xl).border(Stroke::solid(1., p.border))
}

pub fn panel(th: &Theme) -> Div {
    Theme::surface(div(), &row_surface(th, false))
}

pub fn text_block(th: &Theme, label: impl Into<SharedString>, desc: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(th.tokens.space.xs / 2.)
        .child(th.text(div(), &style_label(th)).child(label.into()))
        .child(th.text(div(), &style_desc(th)).child(desc.into()))
}

pub fn icon_box(th: &Theme, sp: &Space, i: Icon) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(sp.control_lg)
        .rounded(th.tokens.radius.lg)
        .bg(th.tokens.palette.hover)
        .child(icon(i).size(sp.icon).text_color(th.tokens.palette.fg_soft))
}

pub fn section_header(th: &Theme, title: impl Into<SharedString>, eyebrow: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_baseline()
        .justify_between()
        .gap(th.tokens.space.md)
        .mb(th.tokens.space.xl)
        .child(th.text(div(), &style_title(th)).child(title.into()))
        .child(th.text(div(), &style_eyebrow(th)).child(eyebrow.into()))
}

pub fn stack(th: &Theme) -> Div {
    div().flex().flex_col().gap(th.tokens.space.sm)
}

#[derive(IntoElement)]
pub struct ToggleRow {
    id: SharedString,
    label: SharedString,
    desc: SharedString,
    on: bool,
    intercept: Option<Handler>,
}

impl ToggleRow {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, desc: impl Into<SharedString>, on: bool) -> Self {
        Self { id: id.into(), label: label.into(), desc: desc.into(), on, intercept: None }
    }

    /// Runs instead of flipping the switch.
    pub fn intercept(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.intercept = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for ToggleRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let state = window.use_keyed_state((eid(&self.id), "on"), cx, |_, _| self.on);
        let on = *state.read(cx);
        let hover = row_surface(&th, true);
        let intercept = self.intercept;
        panel(&th)
            .id((eid(&self.id), "row"))
            .flex()
            .items_center()
            .justify_between()
            .gap(sp.lg)
            .px(sp.lg)
            .py(sp.md)
            .cursor_pointer()
            .hover_style(move |s| Theme::paint(s, &hover))
            .on_click(move |_, w, cx| match &intercept {
                Some(f) => f(w, cx),
                None => state.update(cx, |v, cx| {
                    *v = !*v;
                    cx.notify();
                }),
            })
            .child(text_block(&th, self.label.clone(), self.desc))
            .child(Switch::new(self.id, self.label).checked(on).on_change(|_, _, _| {}))
    }
}

pub struct Opt {
    pub id: &'static str,
    pub label: &'static str,
    pub lead: Option<Lead>,
}

pub fn opt(id: &'static str, label: &'static str, lead: Lead) -> Opt {
    Opt { id, label, lead: Some(lead) }
}

pub fn segmented(id: &SharedString, label: &SharedString, options: Vec<Opt>, selected: usize, fill: bool, on_change: Option<ChangeHandler<usize>>) -> Segmented {
    let mut seg = Segmented::new(id.clone(), label.clone()).selected(selected);
    if let Some(f) = on_change {
        seg = seg.on_change(move |i, w, cx| f(i, w, cx));
    }
    for o in options {
        let oid = format!("{id}.{}", o.id);
        seg = match o.lead {
            Some(l) => seg.option_lead(oid, o.label, l),
            None => seg.option(oid, o.label),
        };
    }
    if fill { seg.fill() } else { seg }
}

#[derive(IntoElement)]
pub struct OptionsRow {
    id: SharedString,
    label: SharedString,
    desc: SharedString,
    options: Vec<Opt>,
    selected: usize,
    on_change: Option<ChangeHandler<usize>>,
}

impl OptionsRow {
    /// Makes the row controlled: it shows `selected` and calls `f` on a pick.
    pub fn on_change(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, desc: impl Into<SharedString>, options: Vec<Opt>, selected: usize) -> Self {
        Self { id: id.into(), label: label.into(), desc: desc.into(), options, selected, on_change: None }
    }
}

impl RenderOnce for OptionsRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let sp = th.space(layout);
        let compact = layout.compact();
        let seg = segmented(&self.id, &self.label, self.options, self.selected, compact, self.on_change);
        panel(&th)
            .flex()
            .gap(sp.md)
            .px(sp.lg)
            .py(sp.md)
            .when(compact, |e| e.flex_col())
            .when(!compact, |e| e.items_center().justify_between())
            .child(text_block(&th, self.label, self.desc))
            .child(seg)
    }
}

#[derive(IntoElement)]
pub struct ActionCard {
    id: SharedString,
    icon: Icon,
    label: SharedString,
    desc: SharedString,
    action: SharedString,
}

impl ActionCard {
    pub fn new(id: impl Into<SharedString>, icon: Icon, label: impl Into<SharedString>, desc: impl Into<SharedString>, action: impl Into<SharedString>) -> Self {
        Self { id: id.into(), icon, label: label.into(), desc: desc.into(), action: action.into() }
    }
}

impl RenderOnce for ActionCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let hover = row_surface(&th, true);
        let action = TextStyle { upper: true, tracking: px(1.), ..TextStyle::new(Family::Ui, th.tokens.text.small, FontWeight::MEDIUM, th.tokens.palette.muted) };
        panel(&th)
            .id(eid(&self.id))
            .role(Role::Button)
            .aria_label(self.label.clone())
            .accessibility_id(self.id.clone())
            .flex()
            .items_center()
            .gap(sp.lg)
            .px(sp.lg)
            .py(sp.md)
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .hover_style(move |s| Theme::paint(s, &hover))
            .child(icon_box(&th, sp, self.icon))
            .child(div().flex_1().min_w_0().child(text_block(&th, self.label, self.desc)))
            .child(
                th.text(div(), &action)
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(sp.gap)
                    .child(self.action)
                    .child(icon(Icon::ArrowUpRight).size(sp.icon_sm).text_color(th.tokens.palette.muted)),
            )
    }
}
