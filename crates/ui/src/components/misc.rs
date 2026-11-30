use super::{ChangeHandler, commit, eid, marker_el, value};
use crate::{Icon, Layout, icon, theme::Theme};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, ColorExt as _, Div, Pixels, Point, Role, ScrollHandle, SharedString, Stateful, Window, canvas, deferred, div, point,
    prelude::*, px, size,
};
use std::{cell::{Cell, RefCell}, collections::HashMap, rc::Rc, time::{Duration, Instant}};

#[derive(IntoElement)]
pub struct Kbd(SharedString);

impl Kbd {
    pub fn new(keys: impl Into<SharedString>) -> Self {
        Self(keys.into())
    }
}

impl RenderOnce for Kbd {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = &th.tokens.space;
        th.look(div().px(sp.xs + gpui::px(1.)).flex_none(), &th.recipes.kbd).child(self.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Destructive,
    Success,
}

#[derive(IntoElement)]
pub struct Chip {
    label: SharedString,
    tone: Tone,
    icon: Option<Icon>,
}

impl Chip {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { label: label.into(), tone: Tone::Neutral, icon: None }
    }

    pub fn tone(mut self, t: Tone) -> Self {
        self.tone = t;
        self
    }

    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }
}

impl RenderOnce for Chip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = &th.tokens.space;
        let c = &th.recipes.chip;
        let look = match self.tone {
            Tone::Neutral => &c.neutral,
            Tone::Accent => &c.accent,
            Tone::Destructive => &c.destructive,
            Tone::Success => &c.success,
        };
        let el = th.look(div().flex().items_center().gap(sp.xs).px(sp.sm).h(sp.control_xs - sp.xs), look);
        el.when_some(self.icon, |e, i| e.child(icon(i).size(sp.icon_sm).text_color(look.text.color))).child(self.label)
    }
}

#[derive(IntoElement)]
pub struct Tag {
    id: SharedString,
    label: SharedString,
    selected: bool,
    on_click: Option<super::ClickHandler>,
}

impl Tag {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), selected: false, on_click: None }
    }

    pub fn selected(mut self, s: bool) -> Self {
        self.selected = s;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Tag {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = &th.tokens.space;
        let st = &th.recipes.tag;
        let hover = st.hover.clone();
        th.look(
            div()
                .id(eid(&self.id))
                .role(Role::Button)
                .aria_label(self.label.clone())
                .accessibility_id(self.id.clone())
                .aria_toggled(if self.selected { gpui::Toggled::True } else { gpui::Toggled::False })
                .flex()
                .items_center()
                .h(sp.control_xs - sp.xs)
                .px(sp.md)
                .cursor_pointer()
                .focusable()
                .tab_stop(true),
            if self.selected { &st.selected } else { &st.rest },
        )
        .when(!self.selected, |e| e.hover_style(move |s| Theme::state(s, &hover)))
        .when_some(self.on_click, |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)))
        .child(self.label)
    }
}

#[derive(IntoElement)]
pub struct Separator {
    vertical: bool,
}

impl Separator {
    pub fn horizontal() -> Self {
        Self { vertical: false }
    }

    pub fn vertical() -> Self {
        Self { vertical: true }
    }
}

impl RenderOnce for Separator {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let line = div().flex_none().bg(th.recipes.separator);
        if self.vertical { line.w(gpui::px(1.)).h_full() } else { line.h(gpui::px(1.)).w_full() }
    }
}

#[derive(IntoElement)]
pub struct Card {
    children: Vec<AnyElement>,
}

impl Card {
    pub fn new() -> Self {
        Self { children: Vec::new() }
    }
}

impl Default for Card {
    fn default() -> Self {
        Self::new()
    }
}

impl ParentElement for Card {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Card {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        Theme::surface(div().p(th.tokens.space.lg), &th.recipes.card).children(self.children)
    }
}

#[derive(IntoElement)]
pub struct ListRow {
    id: SharedString,
    label: SharedString,
    icon: Option<Icon>,
    trailing: Option<AnyElement>,
    selected: bool,
    keep_focus: bool,
    on_click: Option<super::ClickHandler>,
}

impl ListRow {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), icon: None, trailing: None, selected: false, keep_focus: false, on_click: None }
    }

    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }

    pub fn trailing(mut self, e: impl IntoElement) -> Self {
        self.trailing = Some(e.into_any_element());
        self
    }

    pub fn selected(mut self, s: bool) -> Self {
        self.selected = s;
        self
    }

    /// Pressing it leaves focus where it was, for rows floating over a text editor.
    pub fn keep_focus(mut self) -> Self {
        self.keep_focus = true;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for ListRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let r = &th.recipes.row;
        let hover = r.item.hover.clone();
        let active = r.item.active.clone();
        let look = if self.selected { &r.item.selected } else { &r.item.rest };
        let el = div()
            .id(eid(&self.id))
            .role(Role::ListBoxOption)
            .aria_label(self.label.clone())
            .accessibility_id(self.id)
            .aria_selected(self.selected)
            .relative()
            .flex()
            .items_center()
            .gap(sp.sm)
            .h(sp.row)
            .px(sp.md)
            .cursor_pointer()
            .focusable()
            .tab_stop(true);
        th.look(el, look)
            .when(!self.selected, |e| e.hover_style(move |s| Theme::state(s, &hover)).active_style(move |s| Theme::state(s, &active)))
            .when(self.keep_focus, |e| e.on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default()))
            .when_some(self.on_click, |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)))
            .when(self.selected, |e| e.child(marker_el(&r.marker).absolute().left(sp.xs)))
            .when_some(self.icon, |e, i| e.child(icon(i).size(sp.icon).text_color(look.text.color)))
            .child(div().flex_1().truncate().child(self.label))
            .when_some(self.trailing, |e, t| e.child(t))
    }
}

#[derive(IntoElement)]
pub struct Tabs {
    id: SharedString,
    label: SharedString,
    tabs: Vec<(SharedString, SharedString)>,
    selected: usize,
    on_change: Option<ChangeHandler<usize>>,
}

impl Tabs {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), tabs: Vec::new(), selected: 0, on_change: None }
    }

    pub fn tab(mut self, id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        self.tabs.push((id.into(), label.into()));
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

impl RenderOnce for Tabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let r = &th.recipes.tabs;
        let controlled = self.on_change.is_some();
        let (cur, state) = value(&self.id, self.selected, controlled, window, cx);
        let mut list = Theme::surface(
            div().id(eid(&self.id)).role(Role::TabList).aria_label(self.label).accessibility_id(self.id.clone()).flex().gap(sp.xs),
            &r.list,
        );
        for (i, (tid, label)) in self.tabs.into_iter().enumerate() {
            let on = i == cur;
            let hover = r.item.hover.clone();
            let handler = self.on_change.clone();
            let state = state.clone();
            list = list.child(
                th.look(
                    div()
                        .id(eid(&tid))
                        .role(Role::Tab)
                        .aria_label(label.clone())
                        .accessibility_id(tid)
                        .aria_selected(on)
                        .relative()
                        .flex()
                        .items_center()
                        .h(sp.control)
                        .px(sp.md)
                        .cursor_pointer()
                        .focusable()
                        .tab_stop(true),
                    if on { &r.item.selected } else { &r.item.rest },
                )
                .when(!on, |e| e.hover_style(move |s| Theme::state(s, &hover)))
                .on_click(move |_, w, cx| commit(&state, controlled, i, &handler, w, cx))
                .child(label)
                .when(on, |e| e.child(marker_el(&r.marker).absolute().bottom_0())),
            );
        }
        list
    }
}

struct Bar {
    handle: ScrollHandle,
    seen: Cell<Point<Pixels>>,
    moved: Cell<Option<Instant>>,
}

const BAR_HOLD: Duration = Duration::from_millis(600);
const BAR_FADE: Duration = Duration::from_millis(300);

thread_local! {
    // ponytail: one entry per scroll_area id, never freed; fine while ids are static, key by window state if they become dynamic.
    static BARS: RefCell<HashMap<SharedString, Rc<Bar>>> = RefCell::default();
}

/// A vertically scrolling region with a Pointer-only overlay thumb that fades out when idle; `id` is required for scroll state.
pub fn scroll_area(id: impl Into<SharedString>) -> Stateful<Div> {
    let id: SharedString = id.into();
    let bar = BARS.with(|b| {
        b.borrow_mut().entry(id.clone()).or_insert_with(|| Rc::new(Bar { handle: ScrollHandle::new(), seen: Cell::default(), moved: Cell::new(None) })).clone()
    });
    let handle = bar.handle.clone();
    let thumb = canvas(
        |_, _, _| (),
        move |_, _, window, cx| {
            if Layout::get(cx).touch() {
                return;
            }
            let (view, off, max) = (bar.handle.bounds(), bar.handle.offset(), bar.handle.max_offset());
            if off != bar.seen.replace(off) {
                bar.moved.set(Some(Instant::now()));
            }
            let Some(since) = bar.moved.get().map(|t| t.elapsed()) else { return };
            if since >= BAR_HOLD + BAR_FADE {
                return;
            }
            window.request_animation_frame();
            if max.y <= px(0.) || view.size.height <= px(0.) {
                return;
            }
            let fade = since.saturating_sub(BAR_HOLD).as_secs_f32() / BAR_FADE.as_secs_f32();
            let r = &Theme::get(cx).recipes.scroll;
            let len = (view.size.height * (view.size.height / (view.size.height + max.y))).max(r.width * 4.);
            let top = view.top() + (view.size.height - len) * (-off.y / max.y).clamp(0., 1.);
            let bounds = Bounds::new(point(view.right() - r.width - px(2.), top), size(r.width, len));
            window.paint_quad(gpui::PaintQuad { background: r.thumb.opacity(1. - fade).into(), ..gpui::PaintQuad::new(bounds).corner_radii(r.width / 2.) });
        },
    )
    .absolute();
    div().id(eid(&id)).overflow_y_scroll().track_scroll(&handle).child(deferred(thumb))
}
