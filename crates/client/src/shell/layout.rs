//! Draws the panes beside the sidebar: what each shows, its bar, and the dividers between them.

use gpui::{
    AnyElement, AnyView, App, ColorExt as _, Context, DispatchPhase, Div, DragMoveEvent,
    Entity, HitboxBehavior, IntoElement, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    Render, Role, SharedString, Window, canvas, div, prelude::*, px,
};
use ui::{FormFactor, Layout, Theme, icons};

use super::{
    HEIGHT, LibraryShell, TRAFFIC_LIGHT_INSET, bar_height, drag_window,
    library::{Page, PageKind, PaneViews, scope},
    safe_area, settings_button, title_bar, window_controls,
};
use crate::{
    panes::{PaneId, Rect},
    sidebar,
    tab_strip::{self, TabDrag, TabStrip},
    templates,
};

/// How the window is shared out for one frame.
struct Plan {
    window: Rect,
    /// Width of the sidebar's column.
    covered: f32,
    bar: Pixels,
    safe_top: Pixels,
    top_left: PaneId,
    top_right: PaneId,
    split: bool,
}

impl Plan {
    fn safe_top(&self, r: Rect) -> Pixels {
        if r.min[1] == 0. {
            self.safe_top
        } else {
            px(0.)
        }
    }

    /// The top-left pane's bar also runs over the sidebar.
    fn bar(&self, id: PaneId, r: Rect) -> Rect {
        let start = if id == self.top_left { 0. } else { r.min[0] };
        let height = (self.bar + self.safe_top(r)).as_f32();
        Rect {
            min: [start, r.min[1]],
            max: [r.max[0], r.min[1] + height],
        }
    }
}

impl Render for LibraryShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The editor normally does this, but it isn't rendered while settings is open.
        Layout::update(window, cx);
        self.update_back(cx);
        if !cx.has_active_drag() {
            self.drag = None;
        }
        let layout = Layout::get(cx);
        // Narrow windows have the drawer instead, and phones and tablets the full page.
        let column =
            layout.form_factor == FormFactor::Desktop && !self.sidebar.read(cx).collapsed();
        let covered = match column {
            true => self.sidebar.read(cx).width(),
            false => 0.,
        };
        let size = window.viewport_size();
        let shown = Rect::sized([size.width.as_f32(), size.height.as_f32()]);
        let panes = self.workspace.read(cx).panes();
        let beside = Rect {
            min: [covered, 0.],
            ..shown
        };
        let frame = panes.frame(beside, window.scale_factor());
        let plan = Plan {
            window: shown,
            covered,
            bar: bar_height(layout, cx),
            safe_top: safe_area(cx).top,
            top_left: panes.top_left(),
            top_right: panes.top_right(),
            split: frame.panes.len() > 1,
        };

        let (mut bodies, mut bars, mut rings) = (Vec::new(), Vec::new(), Vec::new());
        (self.bars, self.zones) = Default::default();
        let th = Theme::get(cx);
        let p = &th.tokens.palette;
        for &(id, r) in &frame.panes {
            let Some(views) = self.views(id) else {
                continue;
            };
            let focused = id == self.focused;
            let pane_scope = if focused { 0 } else { scope(id) };
            let body = self.pane_body(&plan, views, r, cx);
            bodies.push(ui::focus_scope(pane_scope, body));
            let rect = plan.bar(id, r);
            if plan.split && !focused {
                // The faded bar shows the page, not the canvas or nothing behind it.
                bars.push(boxed(rect).bg(p.page).into_any_element());
            }
            let bar = self.pane_bar(&plan, views, r, window, cx);
            bars.push(ui::focus_scope(pane_scope, bar).into_any_element());
            if plan.split && focused {
                rings.push(boxed(r).border_1().border_color(p.signal_ink.opacity(0.1)));
            }
            let mut zone = r;
            if !plan.split {
                zone.min[1] = rect.max[1];
            }
            self.bars.push((id, rect));
            self.zones.push((id, zone));
        }
        let panel = column.then(|| {
            [
                sidebar::column(&self.sidebar, window, cx)
                    .absolute()
                    .top(px(HEIGHT))
                    .bottom_0()
                    .left_0()
                    .w(px(covered))
                    .into_any_element(),
                div()
                    .absolute()
                    .top(px(HEIGHT))
                    .bottom_0()
                    .left(px(covered - 1.))
                    .child(sidebar::resize_handle(&self.sidebar, window, cx))
                    .into_any_element(),
            ]
        });
        let dividers: Vec<_> = frame
            .dividers
            .iter()
            .map(|d| self.divider(d, window, cx))
            .collect();
        let root = div()
            .size_full()
            .relative()
            .on_drag_move::<TabDrag>(cx.listener(|this, e: &DragMoveEvent<TabDrag>, _, cx| {
                this.drag_moved(e.event.position, cx)
            }))
            .children(bodies)
            .children(panel.into_iter().flatten())
            .children(bars)
            .children(dividers)
            .children(rings)
            .children(self.drop_preview(cx))
            .children(self.drawer(window, cx))
            .child(watch_release(cx));
        div()
            .size_full()
            .relative()
            .child(root)
            .child(ui::toasts(window, cx))
    }
}

impl LibraryShell {
    /// The page over the tab, the home page or the canvas.
    fn pane_body(
        &self,
        plan: &Plan,
        views: &PaneViews,
        r: Rect,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let [w, h] = r.size();
        // The leftmost canvas starts at the window's edge, so the sidebar coming and going doesn't move it.
        let left = if r.min[0] == plan.covered {
            0.
        } else {
            r.min[0]
        };
        let beside = || {
            div()
                .absolute()
                .bottom_0()
                .right_0()
                .left(px(r.min[0] - left))
        };
        let shows_canvas = views.page.is_none() && !views.at_home;
        views.editor.update(cx, |e, cx| match shows_canvas {
            false => e.hide(cx),
            true => e.set_area(
                editor::Area {
                    origin: [left, r.min[1]],
                    shown: r,
                },
                cx,
            ),
        });
        let content = match &views.page {
            Some(Page::Flags(flags)) => beside()
                .top(plan.bar + plan.safe_top(r))
                .child(flags.clone()),
            Some(Page::Settings) => {
                views.settings.update(cx, |s, _| s.width = w);
                beside().top_0().child(views.settings.clone())
            }
            None if views.at_home => {
                let page = if self.shows_library_page(cx) {
                    AnyView::from(self.sidebar.clone())
                } else {
                    views.home.update(cx, |h, _| h.width = w);
                    AnyView::from(views.home.clone())
                };
                beside().top(plan.bar + plan.safe_top(r)).child(page)
            }
            None => {
                let [width, height] = plan.window.size();
                div()
                    .absolute()
                    .left(px(-left))
                    .top(px(-r.min[1]))
                    .w(px(width))
                    .h(px(height))
                    .child(views.editor.clone())
            }
        };
        let fields = shows_canvas
            .then(|| self.template_fields(views.id, cx))
            .flatten()
            .map(|fields| {
                // A phone has the zoom controls in Tauri's place for it.
                let gap = if Layout::get(cx).phone() { 66. } else { 24. };
                div()
                    .absolute()
                    .top(plan.bar + plan.safe_top(r) + px(gap))
                    .left(px(r.min[0] - left))
                    .right_0()
                    .px(px(16.))
                    .flex()
                    .justify_center()
                    .child(fields)
            });
        div()
            .id(("pane", views.id.0))
            .absolute()
            .left(px(left))
            .top(px(r.min[1]))
            .w(px(r.max[0] - left))
            .h(px(h))
            .overflow_hidden()
            .track_focus(&views.body)
            // Or a press on bare page would take the keys from what the pane shows.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .child(content)
            .children(fields)
            .child(watch_press(views.id, cx))
    }

    /// The bar of fields over a pane's open template.
    fn template_fields(&self, pane: PaneId, cx: &App) -> Option<impl IntoElement + use<>> {
        let library = self.sidebar.read(cx).library(cx)?;
        let id = self.workspace.read(cx).current_of(pane)?;
        let note = library.get(library.slot(id)?)?;
        note.is_template
            .then(|| templates::fields_bar(note.name.to_owned().into(), &Theme::get(cx), cx))
    }

    fn pane_bar(
        &self,
        plan: &Plan,
        views: &PaneViews,
        r: Rect,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, page) = (views.id, views.page_kind());
        let (th, safe, phone) = (Theme::get(cx), safe_area(cx), Layout::get(cx).phone());
        let (first, last) = (id == plan.top_left, id == plan.top_right);
        let rect = plan.bar(id, r);
        views.strip.update(cx, |s, _| s.page_open = page.is_some());
        // A phone's buttons for these are on the library page.
        let pages = (last && !phone).then(|| {
            let toggle = |button: gpui::Stateful<Div>, kind| {
                button.on_click(cx.listener(move |this, _, window, cx| {
                    this.focus_pane(id, window, cx);
                    this.show_page(id, (page != Some(kind)).then_some(kind), window, cx)
                }))
            };
            let flags = ui::mini_button(
                "tab-bar-flags",
                ui::t!(cx, flagsPage.title),
                icons::FLAG,
                page == Some(PageKind::Flags),
                &th,
                Layout::get(cx),
            )
            .occlude();
            let settings = settings_button(page == Some(PageKind::Settings), &th, cx);
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .px_2()
                .child(toggle(flags, PageKind::Flags))
                .child(toggle(settings, PageKind::Settings))
        });
        title_bar(&th)
            .when(first, drag_window)
            .id(("pane-bar", id.0))
            .left(px(rect.min[0]))
            .top(px(rect.min[1]))
            .w(px(rect.size()[0]))
            .h(px(rect.size()[1]))
            .pt(plan.safe_top(r))
            .when(first, |d| d.pl(px(TRAFFIC_LIGHT_INSET) + safe.left))
            .when(!first && r.min[0] == 0., |d| d.pl(safe.left))
            .when(r.max[0] == plan.window.max[0], |d| d.pr(safe.right))
            .when(plan.split && id != self.focused, |d| d.opacity(0.75))
            .track_focus(&views.bar)
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .children(first.then(|| self.left_buttons(id, page.is_some(), cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .when(!first, |d| d.pl_2())
                    .map(|d| match phone {
                        true => d.justify_center(),
                        false => d.justify_end(),
                    })
                    .child(self.strip_in_bar(id, views.strip.clone(), cx)),
            )
            .children(pages)
            .when(cfg!(target_os = "windows") && last, |d| {
                d.child(window_controls(window, cx))
            })
            .child(watch_press(id, cx))
    }

    /// The sidebar's toggle and the home button, on the top-left pane's bar.
    fn left_buttons(&self, pane: PaneId, open: bool, cx: &mut Context<Self>) -> Div {
        let layout = Layout::get(cx);
        let th = Theme::get(cx);
        let drawer = layout.form_factor == FormFactor::SmallDesktop;
        let toggle = (drawer || layout.form_factor == FormFactor::Desktop).then(|| {
            let shown = if drawer {
                self.drawer_open
            } else {
                !self.sidebar.read(cx).collapsed()
            };
            let label = if shown {
                ui::t!(cx, sidebar.collapse)
            } else {
                ui::t!(cx, sidebar.expand)
            };
            ui::mini_button(
                "tab-bar-sidebar",
                label,
                icons::PANEL_LEFT,
                false,
                &th,
                layout,
            )
            .aria_expanded(shown)
            .occlude()
            .on_click(cx.listener(move |this, _, window, cx| {
                if drawer {
                    this.open_drawer(window, cx);
                } else {
                    this.sidebar.update(cx, |s, cx| s.toggle_collapsed(cx));
                }
            }))
        });
        let tabs = self.workspace.read(cx).tabs_of(pane);
        let at_home = tabs.is_none_or(|t| t.active().is_none());
        let home = ui::mini_button(
            "tab-bar-home",
            ui::t!(cx, tabBar.library),
            icons::HOUSE,
            at_home && !open,
            &th,
            layout,
        )
        .occlude()
        .on_click(cx.listener(move |this, _, window, cx| {
            this.show_page(pane, None, window, cx);
            this.workspace
                .update(cx, |w, cx| w.show_home(pane, window, cx));
        }));
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .px_2()
            .children(toggle)
            .child(home)
    }

    /// A pane's tabs, or on a phone the title of its note.
    fn strip_in_bar(&self, pane: PaneId, strip: Entity<TabStrip>, cx: &App) -> AnyElement {
        if !Layout::get(cx).phone() {
            // Down over the bar's bottom line, which the active tab breaks.
            return div()
                .h(px(tab_strip::TAB_HEIGHT))
                .mb(px(-1.))
                .child(strip)
                .into_any_element();
        }
        let th = Theme::get(cx);
        let tabs = self.workspace.read(cx).tabs_of(pane);
        let title: SharedString = match tabs.and_then(|t| t.active()) {
            Some(tab) => tab.title.clone().into(),
            None => ui::t!(cx, tabBar.library),
        };
        ui::named(div(), Role::Heading, "tab-bar-title", title.clone())
            .px_2()
            .text_center()
            .truncate()
            .font_family(th.tokens.fonts.ui.clone())
            .text_size(px(13.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(th.tokens.palette.fg)
            .child(title)
            .into_any_element()
    }
}

pub(super) fn boxed(r: Rect) -> Div {
    let [w, h] = r.size();
    div()
        .absolute()
        .left(px(r.min[0]))
        .top(px(r.min[1]))
        .w(px(w))
        .h(px(h))
}

/// Laid over a pane's content or bar, to hear presses there even on controls that block what is under them, but not
/// presses on whatever covers the pane.
fn watch_press(pane: PaneId, cx: &Context<LibraryShell>) -> impl IntoElement + use<> {
    let me = cx.entity();
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && hitbox.is_hovered(window) {
                    me.update(cx, |this, cx| this.press_pane(pane, window, cx));
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Ends a tab's drag. Hears the release anywhere, since a tab let go of outside the window is torn off.
fn watch_release(cx: &Context<LibraryShell>) -> impl IntoElement + use<> {
    let me = cx.entity();
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                    me.update(cx, |this, cx| this.drag_ended(e.position, window, cx));
                }
            });
        },
    )
    .absolute()
}
