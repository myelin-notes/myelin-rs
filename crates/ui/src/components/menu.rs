use super::{Handler, eid, marker_el};
use crate::{
    Icon, Layout, icon,
    overlay::{self, Kind, Overlay, Place},
    theme::Theme,
};
use gpui::{
    App, Bounds, Context, Div, FocusHandle, MouseButton, Pixels, Point, Render, Role, SharedString, Stateful,
    Window, div, px, prelude::*,
};
use std::{cell::{Cell, RefCell}, rc::Rc, time::Duration};

pub struct Item {
    id: SharedString,
    label: SharedString,
    icon: Option<Icon>,
    shortcut: Option<SharedString>,
    checked: Option<bool>,
    radio: bool,
    destructive: bool,
    disabled: bool,
    on_select: Option<Handler>,
    sub: Option<Rc<Vec<Entry>>>,
}

impl Item {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            shortcut: None,
            checked: None,
            radio: false,
            destructive: false,
            disabled: false,
            on_select: None,
            sub: None,
        }
    }

    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }

    pub fn shortcut(mut self, s: impl Into<SharedString>) -> Self {
        self.shortcut = Some(s.into());
        self
    }

    pub fn checkbox(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub fn radio(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self.radio = true;
        self
    }

    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    pub fn on_select(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }

    pub fn submenu(mut self, build: impl FnOnce(Menu) -> Menu) -> Self {
        self.sub = Some(build(Menu::new("")).entries);
        self
    }
}

enum Entry {
    Item(Item),
    Label(SharedString),
    Separator,
}

#[derive(Clone)]
pub struct Menu {
    id: SharedString,
    root: SharedString,
    entries: Rc<Vec<Entry>>,
}

impl Menu {
    pub fn new(id: impl Into<SharedString>) -> Self {
        let id = id.into();
        Self { root: id.clone(), id, entries: Rc::new(Vec::new()) }
    }

    fn push(mut self, e: Entry) -> Self {
        Rc::get_mut(&mut self.entries).expect("menu is built before it is shared").push(e);
        self
    }

    pub fn item(self, item: Item) -> Self {
        self.push(Entry::Item(item))
    }

    pub fn label(self, label: impl Into<SharedString>) -> Self {
        self.push(Entry::Label(label.into()))
    }

    pub fn separator(self) -> Self {
        self.push(Entry::Separator)
    }

    fn open(&self, place: Place, parent: Option<SharedString>, window: &mut Window, cx: &mut App) {
        let view = cx.new(|cx| MenuView {
            menu: self.clone(),
            highlight: None,
            focus: cx.focus_handle(),
            sheet: false,
            bounds: Rc::default(),
            hover_open: 0,
        });
        let focus = view.read(cx).focus.clone();
        let mut o = Overlay::new(self.id.clone(), Kind::Menu, place, move |sheet, _, cx| {
            view.update(cx, |m, _| m.sheet = sheet);
            view.clone().into_any_element()
        })
        .focus(focus);
        if let Some(p) = parent {
            o = o.parent(p);
        }
        overlay::open(window, cx, o);
    }

    pub fn open_below(&self, trigger: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        self.open(Place::Below(trigger), None, window, cx);
    }

    pub fn open_at(&self, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
        self.open(Place::At(at), None, window, cx);
    }

    /// Wraps `trigger` so it toggles this menu below itself.
    pub fn dropdown(self, trigger: super::Button, window: &Window, cx: &App) -> impl IntoElement {
        let open = overlay::is_open(window, cx, &self.id);
        let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let b = bounds.clone();
        div().flex_none().on_children_prepainted(move |c, _, _| {
            if let Some(c) = c.first() {
                b.set(*c)
            }
        }).child(trigger.expanded(open).on_click(move |_, window, cx| {
            if overlay::is_open(window, cx, &self.id) {
                overlay::close(window, cx, &self.id);
            } else {
                self.open_below(bounds.get(), window, cx);
            }
        }))
    }

    /// Opens at the pointer on right click.
    pub fn context(self, target: Stateful<Div>) -> Stateful<Div> {
        target.on_mouse_down(MouseButton::Right, move |e, window, cx| self.open_at(e.position, window, cx))
    }
}

/// The next enabled index from `from` in direction `dir` (1 or -1), wrapping; `None` when nothing is enabled.
pub fn next_enabled(enabled: &[bool], from: Option<usize>, dir: i32) -> Option<usize> {
    let n = enabled.len() as i32;
    if n == 0 || !enabled.iter().any(|e| *e) {
        return None;
    }
    let mut i = from.map_or(if dir > 0 { -1 } else { n }, |f| f as i32);
    loop {
        i = (i + dir).rem_euclid(n);
        if enabled[i as usize] {
            return Some(i as usize);
        }
    }
}

struct MenuView {
    menu: Menu,
    highlight: Option<usize>,
    focus: FocusHandle,
    sheet: bool,
    bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    hover_open: u64,
}

const SUBMENU_DELAY: Duration = Duration::from_millis(120);

impl MenuView {
    fn enabled(&self) -> Vec<bool> {
        self.menu.entries.iter().map(|e| matches!(e, Entry::Item(i) if !i.disabled)).collect()
    }

    fn activate(&mut self, i: usize, window: &mut Window, cx: &mut App) {
        let Some(Entry::Item(item)) = self.menu.entries.get(i) else { return };
        if item.disabled || !overlay::is_open(window, cx, &self.menu.id) {
            return;
        }
        if let Some(sub) = &item.sub {
            let Some(b) = self.bounds.borrow().get(i).copied() else { return };
            let menu = Menu { id: format!("{}.{}", self.menu.id, item.id).into(), root: self.menu.root.clone(), entries: sub.clone() };
            menu.open(Place::Beside(b), Some(self.menu.id.clone()), window, cx);
            return;
        }
        if let Some(f) = &item.on_select {
            f(window, cx);
        }
        overlay::close(window, cx, &self.menu.root);
    }
}

impl Render for MenuView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let sp = th.space(layout);
        let r = &th.recipes.menu;
        let menu_id = self.menu.id.clone();
        let bounds = self.bounds.clone();
        let has_check = self.menu.entries.iter().any(|e| matches!(e, Entry::Item(i) if i.checked.is_some() || i.icon.is_some()));
        let is_sub = self.menu.root != self.menu.id;

        let on_bounds = move |b: Vec<Bounds<Pixels>>, _: &mut Window, _: &mut App| *bounds.borrow_mut() = b;
        let base = if self.sheet {
            Theme::surface(div().on_children_prepainted(on_bounds).w_full().p(r.pad).pb(sp.xl), &th.recipes.sheet.surface)
        } else {
            Theme::surface(div().on_children_prepainted(on_bounds).min_w(r.min_width).p(r.pad), &r.surface)
        };
        let mut list = base
            .id(eid(&menu_id))
            .role(Role::Menu)
            .aria_label(menu_id.clone())
            .accessibility_id(menu_id.clone())
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .gap(px(1.))
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                if this.highlight.take().is_some() {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(move |this, ev: &gpui::KeyDownEvent, window, cx| {
                let enabled = this.enabled();
                let key = ev.keystroke.key.as_str();
                match key {
                    "down" | "up" => this.highlight = next_enabled(&enabled, this.highlight, if key == "down" { 1 } else { -1 }),
                    "home" => this.highlight = next_enabled(&enabled, None, 1),
                    "end" => this.highlight = next_enabled(&enabled, None, -1),
                    "enter" | "space" => {
                        if let Some(i) = this.highlight {
                            this.activate(i, window, cx);
                        }
                    }
                    "right" => {
                        if let Some(i) = this.highlight.filter(|i| matches!(&this.menu.entries[*i], Entry::Item(it) if it.sub.is_some())) {
                            this.activate(i, window, cx);
                        }
                    }
                    "left" if is_sub => overlay::close(window, cx, &this.menu.id),
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }));
        if self.sheet {
            list = list.child(div().mx_auto().mb(sp.sm).w(sp.xl + sp.xl).h(sp.xs).rounded_full().bg(th.recipes.sheet.handle));
        }

        for (i, e) in self.menu.entries.iter().enumerate() {
            match e {
                Entry::Label(text) => {
                    list = list.child(
                        th.text(div().id(SharedString::from(format!("{menu_id}.label.{i}"))).role(Role::Label).aria_label(text.clone()), &r.label)
                            .px(sp.md)
                            .pt(sp.sm - px(2.))
                            .pb(sp.xs)
                            .child(text.clone()),
                    );
                }
                Entry::Separator => {
                    list = list.child(div().h(px(1.)).mx(sp.sm).my(sp.xs - px(1.)).bg(th.recipes.separator));
                }
                Entry::Item(item) => {
                    let id: SharedString = format!("{menu_id}.{}", item.id).into();
                    let states = if item.destructive { &r.destructive } else { &r.item };
                    let on = self.highlight == Some(i);
                    let hover = states.hover.clone();
                    let active = states.active.clone();
                    let role = match (item.checked, item.radio) {
                        (Some(_), true) => Role::MenuItemRadio,
                        (Some(_), false) => Role::MenuItemCheckBox,
                        _ => Role::MenuItem,
                    };
                    let hover_menu = menu_id.clone();
                    let is_sub_item = item.sub.is_some();
                    let marker = marker_el(&r.marker).absolute().left(px(4.));
                    let marker = if on { marker } else { marker.invisible().group_hover_style(id.clone(), |s| s.visible()) };
                    let mut row = div()
                        .id(eid(&id))
                        .group(id.clone())
                        .role(role)
                        .aria_label(item.label.clone())
                        .accessibility_id(id.clone())
                        .relative()
                        .flex()
                        .items_center()
                        .gap(sp.sm)
                        .h(sp.row)
                        .px(sp.md)
                        .cursor_pointer();
                    row = th.look(row, if on { &states.selected } else { &states.rest });
                    row = row
                        .hover_style(move |s| Theme::state(s, &hover))
                        .active_style(move |s| Theme::state(s, &active))
                        .when(on, |e| e.aria_active_descendant())
                        .when_some(item.checked, |e, c| e.aria_toggled(if c { gpui::Toggled::True } else { gpui::Toggled::False }))
                        .when(is_sub_item, |e| e.aria_expanded(false))
                        .when(item.disabled, |e| e.aria_disabled(true).opacity(0.5).cursor_not_allowed())
                        .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                            this.hover_open += 1;
                            if !*hovered || this.menu.entries.is_empty() {
                                return;
                            }
                            if is_sub_item {
                                let token = this.hover_open;
                                cx.spawn_in(window, async move |this, cx| {
                                    cx.background_executor().timer(SUBMENU_DELAY).await;
                                    this.update_in(cx, |this, window, cx| {
                                        if this.hover_open == token {
                                            this.activate(i, window, cx);
                                        }
                                    })
                                    .ok();
                                })
                                .detach();
                            } else {
                                overlay::close_children(window, cx, &hover_menu);
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| this.activate(i, window, cx)))
                        .child(marker);
                    let ic_col = states.rest.text.color;
                    if has_check {
                        row = row.child(match (item.icon, item.checked) {
                            (Some(ic), _) => icon(ic).size(sp.icon).text_color(ic_col).into_any_element(),
                            (None, Some(true)) => icon(if item.radio { Icon::CircleDot } else { Icon::Check }).size(sp.icon).text_color(ic_col).into_any_element(),
                            _ => div().size(sp.icon).into_any_element(),
                        });
                    }
                    row = row.child(div().flex_1().truncate().child(item.label.clone()));
                    if let Some(s) = &item.shortcut {
                        row = row.child(th.text(div(), &r.shortcut).child(s.clone()));
                    }
                    if is_sub_item {
                        row = row.child(icon(Icon::ChevronRight).size(sp.icon).text_color(r.shortcut.color));
                    }
                    list = list.child(row);
                }
            }
        }
        list
    }
}
