use super::{ClickHandler, Menu, eid, marker_el};
use crate::{Icon, IconButton, Layout, Size, icon, theme::Theme};
use gpui::{
    App, ColorExt as _, Context, Hsla, IntoElement, MouseButton, Pixels, Render, Role, SharedString, Window, WindowControlArea, div, hsla, px,
    prelude::*,
};
use std::rc::Rc;

/// One virtualized sidebar row: an optional chevron, glyph, label and one tag chip and a +N overflow, indented by `depth`.
#[derive(IntoElement)]
pub struct TreeRow {
    id: SharedString,
    label: SharedString,
    depth: usize,
    expanded: Option<bool>,
    icon: Option<Icon>,
    tint: Option<u8>,
    tags: Vec<&'static str>,
    more: usize,
    selected: bool,
    on_click: Option<ClickHandler>,
    menu: Option<Menu>,
}

impl TreeRow {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            depth: 0,
            expanded: None,
            icon: None,
            tint: None,
            tags: Vec::new(),
            more: 0,
            selected: false,
            on_click: None,
            menu: None,
        }
    }

    pub fn depth(mut self, d: usize) -> Self {
        self.depth = d;
        self
    }

    /// Makes the row a folder: a chevron that points down when `expanded`.
    pub fn folder(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }

    /// One of a few folder hues, by index.
    pub fn tint(mut self, hue: u8) -> Self {
        self.tint = Some(hue);
        self
    }

    pub fn tags(mut self, tags: impl ExactSizeIterator<Item = &'static str>) -> Self {
        self.more = tags.len().saturating_sub(1);
        self.tags = tags.take(1).collect();
        self
    }

    pub fn selected(mut self, s: bool) -> Self {
        self.selected = s;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    pub fn menu(mut self, m: Menu) -> Self {
        self.menu = Some(m);
        self
    }
}

fn folder_hue(th: &Theme, i: u8) -> Hsla {
    let (s, l) = if th.dark { (0.6, 0.62) } else { (0.55, 0.4) };
    hsla(f32::from(i % 8) / 8., s, l, 1.)
}

impl RenderOnce for TreeRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let p = &th.tokens.palette;
        let r = &th.recipes.row;
        let folder = self.expanded.is_some();
        let indent = sp.lg + sp.xs;
        let look = if self.selected { &r.item.selected } else { &r.item.rest };
        let hover = r.item.hover.clone();
        let active = r.item.active.clone();
        let menu = self.menu;
        let mut el = th
            .look(
                div()
                    .id(eid(&self.id))
                    .role(if folder { Role::TreeItem } else { Role::ListBoxOption })
                    .aria_label(self.label.clone())
                    .accessibility_id(self.id.clone())
                    .aria_selected(self.selected)
                    .relative()
                    .flex()
                    .items_center()
                    .gap(sp.gap)
                    .w_full()
                    .h(sp.row)
                    .pl(sp.sm + indent * self.depth as f32)
                    .pr(sp.sm)
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true),
                look,
            )
            .when(!folder && !self.selected, |e| e.text_color(p.fg_soft))
            .when(!self.selected, |e| e.hover_style(move |s| Theme::state(s, &hover)).active_style(move |s| Theme::state(s, &active)))
            .when_some(self.on_click, |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)))
            .when_some(self.expanded, |e, x| e.aria_expanded(x));
        if let Some(m) = menu {
            el = el.on_mouse_down(MouseButton::Right, move |e, window, cx| {
                cx.stop_propagation();
                m.open_at(e.position, window, cx);
            });
        }
        for level in 0..self.depth {
            el = el.child(
                div().absolute().top_0().bottom_0().left(sp.sm + indent * level as f32 + sp.icon_sm / 2.).w(px(1.)).bg(p.border),
            );
        }
        if let Some(open) = self.expanded {
            el = el.child(icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }).size(sp.icon_sm).text_color(p.muted));
        }
        if let Some(i) = self.icon {
            let color = self.tint.map_or(p.muted, |h| folder_hue(&th, h));
            el = el.child(icon(i).size(if folder { sp.icon } else { sp.icon_sm }).text_color(color));
        }
        el = el.child(div().flex_1().min_w_0().truncate().child(self.label));
        for t in self.tags {
            el = el.child(
                div()
                    .flex_none()
                    .px(sp.xs + px(1.))
                    .rounded(th.tokens.radius.sm)
                    .bg(p.tag.opacity(0.6))
                    .text_color(p.tag_text)
                    .text_size(th.tokens.text.micro)
                    .child(t),
            );
        }
        if self.more > 0 {
            el = el.child(div().flex_none().text_color(p.muted).text_size(th.tokens.text.micro).child(format!("+{}", self.more)));
        }
        el
    }
}

struct ResizeDrag(SharedString);

struct Ghost;

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A 1px divider with a wider grab zone. The handler gets how far the handle moved (pointer drag or arrow keys).
#[derive(IntoElement)]
pub struct ResizeHandle {
    id: SharedString,
    label: SharedString,
    vertical: bool,
    on_resize: Rc<dyn Fn(Pixels, &mut Window, &mut App)>,
}

impl ResizeHandle {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, on_resize: impl Fn(Pixels, &mut Window, &mut App) + 'static) -> Self {
        Self { id: id.into(), label: label.into(), vertical: false, on_resize: Rc::new(on_resize) }
    }

    /// A horizontal divider that moves up and down.
    pub fn vertical(mut self) -> Self {
        self.vertical = true;
        self
    }
}

impl RenderOnce for ResizeHandle {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = &th.tokens.space;
        let p = &th.tokens.palette;
        let vertical = self.vertical;
        let grab = sp.xs + sp.xs;
        let line = |e: gpui::Div| if vertical { e.h(px(1.)).w_full() } else { e.w(px(1.)).h_full() };
        let drag_id = self.id.clone();
        let on_drag = self.on_resize.clone();
        let on_key = self.on_resize;
        let hover = p.marker.opacity(0.4);
        let zone = div()
            .id(eid(&self.id))
            .group(self.id.clone())
            .role(Role::Splitter)
            .aria_label(self.label)
            .accessibility_id(self.id.clone())
            .absolute()
            .flex()
            .items_center()
            .justify_center()
            .focusable()
            .tab_stop(true)
            .when(vertical, |e| e.cursor_row_resize().left_0().right_0().top(-grab / 2.).h(grab))
            .when(!vertical, |e| e.cursor_col_resize().top_0().bottom_0().left(-grab / 2.).w(grab))
            .on_drag(ResizeDrag(drag_id.clone()), |_, _, _, cx| cx.new(|_| Ghost))
            .on_drag_move::<ResizeDrag>(move |ev, window, cx| {
                if ev.drag(cx).0 != drag_id {
                    return;
                }
                let c = ev.bounds.center();
                on_drag(if vertical { ev.event.position.y - c.y } else { ev.event.position.x - c.x }, window, cx);
            })
            .on_key_down(move |ev, window, cx| {
                let step = px(16.);
                let d = match (ev.keystroke.key.as_str(), vertical) {
                    ("right", false) | ("down", true) => step,
                    ("left", false) | ("up", true) => -step,
                    _ => return,
                };
                cx.stop_propagation();
                on_key(d, window, cx);
            })
            .child(line(div()).bg(p.border).group_hover_style(self.id, move |s| s.bg(hover)));
        let host = div().relative().flex_none();
        if vertical { host.h(px(1.)).w_full().child(zone) } else { host.w(px(1.)).h_full().child(zone) }
    }
}

/// A tab in the tab bar: icon, title and a close button; `menu` opens on right click.
#[derive(IntoElement)]
pub struct TabItem {
    id: SharedString,
    label: SharedString,
    icon: Option<Icon>,
    active: bool,
    on_click: Option<ClickHandler>,
    on_close: Option<ClickHandler>,
    menu: Option<Menu>,
}

impl TabItem {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), icon: None, active: false, on_click: None, on_close: None, menu: None }
    }

    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }

    pub fn active(mut self, a: bool) -> Self {
        self.active = a;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    pub fn on_close(mut self, f: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    pub fn menu(mut self, m: Menu) -> Self {
        self.menu = Some(m);
        self
    }
}

impl RenderOnce for TabItem {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let r = &th.recipes.tabs;
        let hover = r.item.hover.clone();
        let on = self.active;
        let close_id: SharedString = format!("{}.close", self.id).into();
        let close = self.on_close;
        let mut el = th
            .look(
                div()
                    .id(eid(&self.id))
                    .group(self.id.clone())
                    .role(Role::Tab)
                    .aria_label(self.label.clone())
                    .accessibility_id(self.id.clone())
                    .aria_selected(on)
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(sp.sm)
                    .h(sp.control_sm)
                    .pl(sp.md)
                    .pr(sp.xs)
                    .min_w(sp.xl * 4.)
                    .max_w(sp.xl * 8.)
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true),
                if on { &r.item.selected } else { &r.item.rest },
            )
            .text_size(th.tokens.text.caption)
            .when(!on, |e| e.hover_style(move |s| Theme::state(s, &hover)))
            .when_some(self.on_click, |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)));
        if let Some(m) = self.menu {
            el = el.on_mouse_down(MouseButton::Right, move |e, window, cx| {
                cx.stop_propagation();
                m.open_at(e.position, window, cx);
            });
        }
        let close_btn = IconButton::new(close_id, Icon::X, format!("Close {}", self.label)).size(Size::Xs).on_click(move |ev, w, cx| {
            cx.stop_propagation();
            if let Some(f) = &close {
                f(ev, w, cx);
            }
        });
        el.when_some(self.icon, |e, i| e.child(icon(i).size(sp.icon_sm)))
            .child(div().flex_1().min_w_0().truncate().child(self.label))
            .child(if on {
                close_btn.into_any_element()
            } else {
                div().invisible().group_hover_style(self.id, |s| s.visible()).child(close_btn).into_any_element()
            })
            .when(on, |e| e.child(marker_el(&r.marker).absolute().bottom_0().left(sp.md)))
    }
}

/// Minimize, maximize or close button for the frameless Windows title bar.
#[derive(IntoElement)]
pub struct WindowControl {
    id: SharedString,
    label: SharedString,
    icon: Icon,
    area: WindowControlArea,
    on_click: Option<ClickHandler>,
}

impl WindowControl {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, icon: Icon, area: WindowControlArea) -> Self {
        Self { id: id.into(), label: label.into(), icon, area, on_click: None }
    }

    pub fn on_click(mut self, f: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for WindowControl {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = &th.tokens.space;
        let p = &th.tokens.palette;
        let danger = self.area == WindowControlArea::Close;
        let (bg, fg) = if danger { (p.destructive, p.on_primary) } else { (p.hover, p.fg) };
        div()
            .id(eid(&self.id))
            .role(Role::Button)
            .aria_label(self.label)
            .accessibility_id(self.id)
            .window_control_area(self.area)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .self_stretch()
            .w(sp.xl * 2.)
            .text_color(p.muted)
            .cursor_pointer()
            .hover_style(move |s| s.bg(bg).text_color(fg))
            .when_some(self.on_click, |e, f| e.on_click(move |ev, w, cx| f(ev, w, cx)))
            .child(icon(self.icon).size(sp.icon_sm))
    }
}
