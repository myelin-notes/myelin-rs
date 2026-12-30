//! A pane's row of tabs: switching, closing, reordering and tearing off.

use std::rc::Rc;

use gpui::{
    AnyWindowHandle, App, ClickEvent, Context, DispatchPhase, Div, ElementId, Entity,
    EventEmitter, FontWeight, IntoElement, LongPressEvent, MouseButton, Pixels, Point, Render,
    Role, ScrollHandle, SharedString, Stateful, TouchPhase, Window, canvas, div, point,
    prelude::*, px,
};
use ui::{Layout, Theme, icon, icons};

use crate::{
    panes::{Axis, PaneId},
    sidebar::{focus_menu, popup},
    tabs::{Tab, TabId, drop_slot},
    workspace::{self, OpenState, Workspace},
};

pub const TAB_HEIGHT: f32 = if cfg!(target_os = "macos") { 28. } else { 32. };
const MENU: &str = "tab-menu";
const MENU_CLOSE: &str = "tab-menu-close";
const MENU_SPLIT_RIGHT: &str = "tab-menu-split-right";
const MENU_SPLIT_DOWN: &str = "tab-menu-split-down";
const SCROLL_EDGE: f32 = 44.;
const SCROLL_STEP: f32 = 12.;

#[derive(Clone, Copy)]
pub(crate) struct TabDrag {
    pub key: TabId,
    pub from: PaneId,
}

/// A tab began to be dragged, which the shell follows across panes.
pub(crate) struct Dragged(pub TabDrag);

impl EventEmitter<Dragged> for TabStrip {}

struct Menu {
    key: TabId,
    at: Point<Pixels>,
}

pub struct TabStrip {
    workspace: Entity<Workspace>,
    pane: PaneId,
    scroll: ScrollHandle,
    /// The gap a dragged tab would be dropped into here.
    pub(crate) marker: Option<usize>,
    /// The tab of this strip being dragged.
    pub(crate) dragged: Option<TabId>,
    /// The tab under a finger, which moves as the finger does.
    held: Option<TabId>,
    menu: Option<Menu>,
    /// Reached with the keyboard, so its tab takes the keys back once the note has taken them.
    keep_focus: Option<String>,
    /// The tab last scrolled to.
    revealed: Option<TabId>,
    /// A page such as settings is over the tabs' content, so none of them shows.
    pub(crate) page_open: bool,
}

fn tab_id(id: &str) -> ElementId {
    SharedString::from(format!("tab-{id}")).into()
}

/// The tab as it follows the pointer.
struct Ghost {
    title: SharedString,
    width: Pixels,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let p = &th.tokens.palette;
        let shadows = &th.tokens.shadows.elevated;
        div()
            .w(self.width)
            .h(px(TAB_HEIGHT))
            .px_3()
            .flex()
            .items_center()
            .rounded(px(8.))
            .bg(p.page)
            .opacity(0.92)
            .shadow(shadows.iter().map(|s| s.to_gpui()).collect())
            .font_family(th.tokens.fonts.ui.clone())
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.fg)
            .child(div().min_w_0().truncate().child(self.title.clone()))
    }
}

/// Another window under the pointer; `at` is where that is by the source window's bounds.
fn window_under(
    source: AnyWindowHandle,
    at: Point<Pixels>,
    cx: &mut App,
) -> Option<AnyWindowHandle> {
    let all = cx.window_stack().unwrap_or_else(|| cx.windows());
    all.into_iter().filter(|w| *w != source).find(|w| {
        w.update(cx, |_, window, _| {
            platform_adapter::pointer::over(window)
                .unwrap_or_else(|| window.bounds().contains(&at))
        })
        .unwrap_or(false)
    })
}

impl TabStrip {
    pub(crate) fn new(
        workspace: Entity<Workspace>,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_in(&workspace, window, Self::on_workspace)
            .detach();
        Self {
            workspace,
            pane,
            scroll: ScrollHandle::new(),
            marker: None,
            dragged: None,
            held: None,
            menu: None,
            keep_focus: None,
            revealed: None,
            page_open: false,
        }
    }

    fn on_workspace(
        &mut self,
        workspace: Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = workspace.read(cx);
        if let Some(OpenState::Open(id) | OpenState::Failed(id, _)) =
            workspace.state_of(self.pane)
            && let Some(kept) = self.keep_focus.take_if(|kept| kept == id)
            && workspace
                .editor_of(self.pane)
                .is_some_and(|e| e.read(cx).is_focused(window, cx))
        {
            ui::focus(&tab_id(&kept), window, cx);
        }
        cx.notify();
    }

    fn list<'a>(&self, cx: &'a App) -> &'a [Tab] {
        let tabs = self.workspace.read(cx).tabs_of(self.pane);
        tabs.map_or(&[], |t| t.list())
    }

    fn select(
        &mut self,
        key: TabId,
        keep_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace
            .update(cx, |w, cx| w.activate_tab(key, window, cx));
        self.keep_focus_if(keep_focus, cx);
    }

    fn close(
        &mut self,
        key: TabId,
        keep_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace
            .update(cx, |w, cx| w.close_tab(key, window, cx));
        self.keep_focus_if(keep_focus, cx);
    }

    fn keep_focus_if(&mut self, keep: bool, cx: &App) {
        let tabs = self.workspace.read(cx).tabs_of(self.pane);
        let active = tabs.and_then(|t| t.active());
        self.keep_focus = active.filter(|_| keep).map(|t| t.id.clone());
    }

    /// The gap at `x`, by where the tabs were last drawn.
    pub(crate) fn slot_at(&self, x: Pixels, cx: &App) -> usize {
        let count = self.list(cx).len();
        let edges: Vec<_> = (0..count)
            .filter_map(|i| self.scroll.bounds_for_item(i))
            .map(|b| (b.left().as_f32(), b.right().as_f32()))
            .collect();
        drop_slot((x - self.scroll.offset().x).as_f32(), &edges)
    }

    /// Scrolls a strip that a drag is held near the end of.
    pub(crate) fn drag_scroll(&self, at: Point<Pixels>) {
        if self.scroll.bounds().contains(&at) {
            self.scroll_at_edge(at.x);
        }
    }

    fn scroll_at_edge(&self, x: Pixels) {
        let strip = self.scroll.bounds();
        let step = if x < strip.left() + px(SCROLL_EDGE) {
            SCROLL_STEP
        } else if x > strip.right() - px(SCROLL_EDGE) {
            -SCROLL_STEP
        } else {
            return;
        };
        let offset = self.scroll.offset();
        let to = (offset.x + px(step))
            .max(-self.scroll.max_offset().x)
            .min(px(0.));
        self.scroll.set_offset(point(to, offset.y));
    }

    /// Moves the tab to the window under the pointer, or to a new one. It stays if that fails.
    pub(crate) fn tear_off(
        &mut self,
        key: TabId,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.list(cx).iter().find(|t| t.key == key) else {
            return;
        };
        let id = id.id.clone();
        let (source, workspace) = (window.window_handle(), self.workspace.clone());
        // Other windows can't be reached while this one handles its event.
        cx.defer(move |cx| {
            let target = window_under(source, at, cx)
                .and_then(|w| Some((w, workspace::of(w.window_id(), cx)?)));
            let moved = match target {
                Some((target, workspace)) => target.update(cx, |_, window, cx| {
                    window.activate();
                    workspace.update(cx, |w, cx| w.open_note(&id, window, cx));
                }),
                None => crate::open_window(Some((source, &id)), cx),
            };
            if let Err(e) = moved {
                return log::error!("a tab could not be moved to another window: {e}");
            }
            source
                .update(cx, |_, window, cx| {
                    workspace.update(cx, |w, cx| w.close_tab(key, window, cx))
                })
                .ok();
        });
    }

    fn long_pressed(
        &mut self,
        e: &LongPressEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e.phase {
            TouchPhase::Started => {
                let start = point(
                    e.start_position.x - self.scroll.offset().x,
                    e.start_position.y,
                );
                let list = self.list(cx);
                let on = |i: usize| self.scroll.bounds_for_item(i);
                self.held = (0..list.len())
                    .find(|&i| on(i).is_some_and(|b| b.contains(&start)))
                    .filter(|_| self.scroll.bounds().contains(&e.start_position))
                    .map(|i| list[i].key);
                if self.held.is_none() {
                    return;
                }
                window.prevent_default();
            }
            TouchPhase::Moved => {
                let Some(key) = self.held else { return };
                self.scroll_at_edge(e.position.x);
                let slot = self.slot_at(e.position.x, cx);
                let pane = self.pane;
                self.workspace
                    .update(cx, |w, cx| w.move_tab(key, pane, slot, window, cx));
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if self.held.take().is_none() {
                    return;
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn open_menu(
        &mut self,
        key: TabId,
        at: Point<Pixels>,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = Some(Menu { key, at });
        focus_menu(MENU, keyboard.then(|| MENU_CLOSE.into()), window);
        cx.notify();
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.take() else { return };
        if let Some(tab) = self.list(cx).iter().find(|t| t.key == menu.key) {
            let id = tab_id(&tab.id);
            ui::focus(&id, window, cx);
        }
        cx.notify();
    }

    fn split(&mut self, key: TabId, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let pane = self.pane;
        self.workspace.update(cx, |w, cx| {
            w.split_with_tab(pane, axis, key, false, window, cx)
        });
    }

    fn menu_layer(&self, th: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let menu = self.menu.as_ref()?;
        let key = menu.key;
        let title = self.list(cx).iter().find(|t| t.key == key)?.title.clone();
        let [close_label, right_label, down_label] = [
            ui::t!(cx, common.close),
            ui::t!(cx, tabBar.splitRight),
            ui::t!(cx, tabBar.splitDown),
        ];
        let me = cx.entity();
        let close = move |window: &mut Window, cx: &mut App| {
            me.update(cx, |this, cx| this.close_menu(window, cx))
        };
        let item = ui::menu_item(MENU_CLOSE, icons::CLOSE, close_label.clone(), th, cx)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.menu = None;
                this.close(key, false, window, cx);
            }));
        let right = ui::menu_item(
            MENU_SPLIT_RIGHT,
            icons::COLUMNS_2,
            right_label.clone(),
            th,
            cx,
        )
        .on_click(
            cx.listener(move |this, _, window, cx| this.split(key, Axis::Row, window, cx)),
        );
        let down = ui::menu_item(MENU_SPLIT_DOWN, icons::ROWS_2, down_label.clone(), th, cx)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.split(key, Axis::Column, window, cx)
            }));
        let body = ui::menu_nav(
            ui::named(ui::menu(th), Role::Menu, MENU, title)
                .child(item)
                .child(right)
                .child(down),
            MENU.into(),
            vec![
                (MENU_CLOSE.into(), close_label),
                (MENU_SPLIT_RIGHT.into(), right_label),
                (MENU_SPLIT_DOWN.into(), down_label),
            ],
            cx,
            close.clone(),
        );
        Some(popup(Some(menu.at), body.into_any_element(), close))
    }

    fn render_tab(
        &self,
        at: usize,
        tab: &Tab,
        ids: &Rc<[ElementId]>,
        selected: Option<usize>,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &th.tokens.palette;
        let (key, on) = (tab.key, selected == Some(at));
        let title: SharedString = tab.title.clone().into();
        let touch = Layout::get(cx).comfortable();
        let dragged = self.held == Some(key) || self.dragged == Some(key);
        let group = SharedString::from(format!("tab-group-{}", key.0));
        let (hover, fg, muted) = (p.hover, p.fg, p.muted);
        let me = cx.entity();
        let all = self.list(cx).iter();
        let keys: Vec<TabId> = all.map(|t| t.key).collect();
        let step = Rc::new(move |i: usize, window: &mut Window, cx: &mut App| {
            me.update(cx, |this, cx| this.select(keys[i], true, window, cx))
        });
        let slot = self.marker;
        let marker = || drop_marker(th);
        let close = ui::named(
            div(),
            Role::Button,
            SharedString::from(format!("tab-close-{}", tab.id)),
            ui::t!(cx, tabBar.closeTab, title = title),
        )
        .occlude()
        .flex_none()
        .size(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .cursor_pointer()
        .hover_style(move |s| s.bg(hover))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(cx.listener(move |this, _, window, cx| this.close(key, false, window, cx)))
        .child(
            icon(
                icons::CLOSE,
                px(12.),
                if on || touch {
                    muted
                } else {
                    gpui::transparent_black()
                },
            )
            .group_hover_style(group.clone(), move |s| s.text_color(muted)),
        );
        let el = ui::named(div(), Role::Tab, ids[at].clone(), title.clone()).aria_selected(on);
        ui::radio(el, ids, at, selected.unwrap_or(0), th, cx, step)
            .group(group)
            .occlude()
            .relative()
            .h_full()
            .min_w(px(100.))
            .max_w(px(200.))
            .pl_3()
            .pr(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded_t(px(8.))
            .border_t_1()
            .border_l_1()
            .border_r_1()
            .border_color(gpui::transparent_black())
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(muted)
            .cursor_pointer()
            .map(|d| match on {
                true => d.bg(p.page).border_color(p.border).text_color(fg),
                false => d.hover_style(move |s| s.bg(hover).text_color(fg)),
            })
            .when(dragged, |d| d.opacity(0.6))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.select(key, false, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    window.prevent_default();
                    this.close(key, false, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.open_menu(key, e.position, false, window, cx);
                }),
            )
            .on_key_down(
                cx.listener(move |this, e: &gpui::KeyDownEvent, window, cx| {
                    let k = &e.keystroke;
                    if (k.key == "f10" && k.modifiers.shift) || k.key == "menu" {
                        let bounds = this.scroll.bounds_for_item(at).unwrap_or_default();
                        let under =
                            point(bounds.left() + this.scroll.offset().x, bounds.bottom());
                        this.open_menu(key, under, true, window, cx);
                    } else if k.key == "delete" && !k.modifiers.modified() {
                        this.close(key, true, window, cx);
                    } else {
                        return;
                    }
                    cx.stop_propagation();
                }),
            )
            // Touch layouts move tabs by a long press, and have one window.
            .when(!touch, |d| {
                let (me, title) = (cx.entity(), title.clone());
                let drag = TabDrag {
                    key,
                    from: self.pane,
                };
                d.on_drag(drag, move |_, _, _, cx| {
                    let width = me.update(cx, |this, cx| {
                        this.dragged = Some(key);
                        this.menu = None;
                        cx.emit(Dragged(drag));
                        cx.notify();
                        let bounds = this.scroll.bounds_for_item(at);
                        bounds.map_or(px(100.), |b| b.size.width)
                    });
                    let title = title.clone();
                    cx.new(|_| Ghost { title, width })
                })
            })
            .when(on, |d| d.child(ui::controls::node(th)))
            .child(div().flex_1().min_w_0().truncate().child(title))
            .child(close)
            .when(slot == Some(at), |d| d.child(marker().left(px(-3.))))
            .when(slot == Some(ids.len()) && at + 1 == ids.len(), |d| {
                d.child(marker().right(px(-3.)))
            })
    }
}

fn drop_marker(th: &Theme) -> Div {
    div()
        .absolute()
        .top(px((TAB_HEIGHT - 20.) / 2.))
        .w(px(2.))
        .h(px(20.))
        .rounded_full()
        .bg(th.tokens.palette.signal_ink)
}

impl Render for TabStrip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let tabs = self.workspace.read(cx).tabs_of(self.pane);
        let active = tabs.and_then(|t| t.active()).map(|t| t.key);
        let list = self.list(cx).to_vec();
        let shown = active.and_then(|key| list.iter().position(|t| t.key == key));
        if self
            .menu
            .as_ref()
            .is_some_and(|m| list.iter().all(|t| t.key != m.key))
        {
            self.menu = None;
        }
        if !cx.has_active_drag() {
            (self.dragged, self.marker) = (None, None);
        }
        if self.revealed != active {
            self.revealed = active;
            if let Some(at) = shown {
                self.scroll.scroll_to_item(at);
            }
        }
        let selected = shown.filter(|_| !self.page_open);
        let ids: Rc<[ElementId]> = list.iter().map(|t| tab_id(&t.id)).collect();
        let items: Vec<_> = list
            .iter()
            .enumerate()
            .map(|(at, tab)| self.render_tab(at, tab, &ids, selected, &th, cx))
            .collect();
        let menu = self.menu_layer(&th, cx);
        let me = cx.entity();
        div()
            .size_full()
            .font_family(th.tokens.fonts.ui.clone())
            .child(
                ui::named(
                    div(),
                    Role::TabList,
                    "tab-strip",
                    ui::t!(cx, tabBar.openFiles),
                )
                .size_full()
                .flex()
                .gap(px(2.))
                .overflow_x_scroll()
                .track_scroll(&self.scroll)
                // An empty strip has no tab to hang the marker on.
                .when(list.is_empty() && self.marker.is_some(), |d| {
                    d.relative().child(drop_marker(&th).left_0())
                })
                .children(items),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        window.on_mouse_event(move |e: &LongPressEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble {
                                me.update(cx, |this, cx| this.long_pressed(e, window, cx));
                            }
                        });
                    },
                )
                .absolute(),
            )
            .children(menu)
    }
}
