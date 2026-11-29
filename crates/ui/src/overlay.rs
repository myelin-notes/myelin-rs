use crate::{Layout, theme::Theme};
use gpui::{
    AppContext as _, Anchor, AnyElement, App, Bounds, Context, Entity, FocusHandle, Global, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Point, Render, SharedString, Styled, WeakEntity, Window,
    WindowId, anchored, deferred, div, point, px,
};
use std::{collections::HashMap, rc::Rc, time::Duration};

use crate::motion::{self, Enter};

const GAP: Pixels = px(4.);
const EDGE: Pixels = px(8.);
const TOAST_MS: u64 = 4000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Menu,
    Popover,
    Dialog,
    AlertDialog,
    Sheet,
}

impl Kind {
    fn modal(self) -> bool {
        !matches!(self, Kind::Menu | Kind::Popover)
    }
}

#[derive(Clone, Copy)]
pub enum Place {
    Below(Bounds<Pixels>),
    Beside(Bounds<Pixels>),
    At(Point<Pixels>),
    Center,
    Bottom,
}

/// `content(sheet, ..)` is called every frame; `sheet` is true when the overlay is presented as a bottom sheet.
type Content = Rc<dyn Fn(bool, &mut Window, &mut App) -> AnyElement>;

pub struct Overlay {
    pub id: SharedString,
    pub kind: Kind,
    pub place: Place,
    pub focus: Option<FocusHandle>,
    pub parent: Option<SharedString>,
    pub content: Content,
    pub on_close: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
}

impl Overlay {
    pub fn new(
        id: impl Into<SharedString>,
        kind: Kind,
        place: Place,
        content: impl Fn(bool, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self { id: id.into(), kind, place, focus: None, parent: None, content: Rc::new(content), on_close: None }
    }

    pub fn focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    pub fn parent(mut self, id: impl Into<SharedString>) -> Self {
        self.parent = Some(id.into());
        self
    }

    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }
}

struct Entry {
    overlay: Overlay,
    restore: Option<FocusHandle>,
    focus: FocusHandle,
    seq: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Success,
    Error,
}

#[derive(Clone)]
pub struct Toast {
    pub id: SharedString,
    pub message: SharedString,
    pub tone: Tone,
    pub action: Option<(SharedString, Rc<dyn Fn(&mut Window, &mut App)>)>,
}

impl Toast {
    pub fn new(id: impl Into<SharedString>, message: impl Into<SharedString>, tone: Tone) -> Self {
        Self { id: id.into(), message: message.into(), tone, action: None }
    }

    pub fn action(mut self, label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.action = Some((label.into(), Rc::new(run)));
        self
    }
}

pub struct OverlayHost {
    stack: Vec<Entry>,
    toasts: Vec<(u64, Toast)>,
    seq: u64,
}

#[derive(Default)]
struct Hosts(HashMap<WindowId, WeakEntity<OverlayHost>>);
impl Global for Hosts {}

pub(crate) fn init(cx: &mut App) {
    cx.default_global::<Hosts>();
}

impl OverlayHost {
    /// Creates this window's overlay host; the app root renders it as its last child.
    pub fn install(window: &Window, cx: &mut App) -> Entity<OverlayHost> {
        let host = cx.new(|_| OverlayHost { stack: Vec::new(), toasts: Vec::new(), seq: 0 });
        cx.default_global::<Hosts>().0.insert(window.window_handle().window_id(), host.downgrade());
        host
    }

    fn of(window: &Window, cx: &App) -> Option<Entity<OverlayHost>> {
        cx.try_global::<Hosts>()?.0.get(&window.window_handle().window_id())?.upgrade()
    }

    pub fn ids(&self) -> Vec<SharedString> {
        self.stack.iter().map(|e| e.overlay.id.clone()).collect()
    }
}

/// Opens an overlay, replacing one with the same id, and moves focus into it.
pub fn open(window: &mut Window, cx: &mut App, overlay: Overlay) {
    let Some(host) = OverlayHost::of(window, cx) else { return };
    let restore = window.focused(cx);
    let id = overlay.id.clone();
    let mut replaced = None;
    let focus = host.update(cx, |h, cx| {
        if let Some(i) = h.stack.iter().position(|e| e.overlay.id == id) {
            replaced = Some(h.stack.remove(i));
        }
        let focus = overlay.focus.clone().unwrap_or_else(|| cx.focus_handle());
        h.seq += 1;
        let restore = replaced.as_ref().map_or(restore, |r| r.restore.clone());
        h.stack.push(Entry { overlay, restore, focus: focus.clone(), seq: h.seq });
        cx.notify();
        focus
    });
    window.focus(&focus, cx);
}

pub fn is_open(window: &Window, cx: &App, id: &str) -> bool {
    OverlayHost::of(window, cx).is_some_and(|h| h.read(cx).stack.iter().any(|e| e.overlay.id == id))
}

pub fn top(window: &Window, cx: &App) -> Option<SharedString> {
    OverlayHost::of(window, cx)?.read(cx).stack.last().map(|e| e.overlay.id.clone())
}

/// Closes `id` and everything opened above it, then returns focus to what held it before `id` opened.
pub fn close(window: &mut Window, cx: &mut App, id: &str) {
    let Some(host) = OverlayHost::of(window, cx) else { return };
    let removed: Vec<Entry> = host.update(cx, |h, cx| {
        let Some(i) = h.stack.iter().position(|e| e.overlay.id == id) else { return Vec::new() };
        cx.notify();
        h.stack.split_off(i)
    });
    for e in removed.iter().rev() {
        if let Some(f) = &e.overlay.on_close {
            f(window, cx);
        }
    }
    if let Some(first) = removed.first() {
        match &first.restore {
            Some(r) => window.focus(r, cx),
            None => window.blur(cx),
        }
    }
}

pub fn close_top(window: &mut Window, cx: &mut App) {
    if let Some(id) = top(window, cx) {
        close(window, cx, &id);
    }
}

pub fn toast(window: &Window, cx: &mut App, toast: Toast) {
    let Some(host) = OverlayHost::of(window, cx) else { return };
    let seq = host.update(cx, |h, cx| {
        h.seq += 1;
        h.toasts.retain(|(_, t)| t.id != toast.id);
        h.toasts.push((h.seq, toast));
        cx.notify();
        h.seq
    });
    let weak = host.downgrade();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(TOAST_MS)).await;
        weak.update(cx, |h, cx| {
            h.toasts.retain(|(s, _)| *s != seq);
            cx.notify();
        })
        .ok();
    })
    .detach();
}

pub fn dismiss_toast(window: &Window, cx: &mut App, id: &str) {
    if let Some(host) = OverlayHost::of(window, cx) {
        host.update(cx, |h, cx| {
            h.toasts.retain(|(_, t)| t.id != id);
            cx.notify();
        });
    }
}

impl Render for OverlayHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.stack.is_empty() && self.toasts.is_empty() {
            return div().into_any_element();
        }
        let theme = Theme::get(cx);
        let layout = Layout::get(cx);
        let mut root = div().absolute().inset_0();
        for (depth, e) in self.stack.iter().enumerate() {
            let o = &e.overlay;
            let sheet = o.kind == Kind::Sheet || (layout.compact() && o.parent.is_none() && matches!(o.kind, Kind::Menu | Kind::Popover));
            let id = o.id.clone();
            let body = (o.content)(sheet, window, cx);
            let key = ("overlay", e.seq as usize);
            let close_id = id.clone();
            let panel = div()
                .id(SharedString::from(format!("{id}.overlay")))
                .track_focus(&e.focus)
                .on_key_down(move |ev, window, cx| {
                    if ev.keystroke.key == "escape" {
                        close(window, cx, &close_id);
                        cx.stop_propagation();
                    }
                })
                .child(body);
            let layer = if sheet || o.kind.modal() {
                let dismiss = o.kind != Kind::AlertDialog;
                let scrim_id = id.clone();
                let mut scrim = div()
                    .id(SharedString::from(format!("{id}.scrim")))
                    .absolute()
                    .inset_0()
                    .occlude()
                    .flex()
                    .bg(theme.recipes.dialog.scrim);
                scrim = if sheet { scrim.flex_col().justify_end() } else { scrim.items_center().justify_center() };
                if dismiss {
                    scrim = scrim.on_mouse_down(MouseButton::Left, move |_, window, cx| close(window, cx, &scrim_id));
                }
                let how = if sheet { Enter::Below } else { Enter::Fade };
                let panel = panel.occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                deferred(scrim.child(motion::enter(panel, key, how, &theme))).priority(depth + 1).into_any_element()
            } else {
                let trigger = match o.place {
                    Place::Below(b) | Place::Beside(b) => Some(b),
                    _ => None,
                };
                let out_id = id.clone();
                let panel = panel.occlude().on_mouse_down_out(move |ev, window, cx| {
                    if trigger.is_some_and(|b| b.contains(&ev.position)) {
                        return;
                    }
                    if top(window, cx).as_deref() == Some(out_id.as_ref()) {
                        close(window, cx, &out_id);
                    }
                });
                let (anchor, at) = match o.place {
                    Place::Below(b) => (Anchor::TopLeft, point(b.left(), b.bottom() + GAP)),
                    Place::Beside(b) => (Anchor::TopLeft, point(b.right() + GAP, b.top() - theme.recipes.menu.pad)),
                    Place::At(p) => (Anchor::TopLeft, p),
                    Place::Center | Place::Bottom => (Anchor::TopLeft, point(px(0.), px(0.))),
                };
                let content = motion::enter(panel, key, Enter::Below, &theme);
                deferred(anchored().anchor(anchor).position(at).snap_to_window_with_margin(EDGE).child(content))
                    .priority(depth + 1)
                    .into_any_element()
            };
            root = root.child(layer);
        }
        if !self.toasts.is_empty() {
            let space = theme.space(layout);
            let mut col = div().absolute().bottom(space.lg).flex().flex_col().gap(space.sm).items_end();
            col = if layout.compact() { col.left(space.lg).right(space.lg) } else { col.right(space.lg) };
            for (seq, t) in &self.toasts {
                col = col.child(crate::components::toast::render(t, *seq, &theme, layout));
            }
            root = root.child(deferred(col).priority(usize::MAX / 2));
        }
        root.into_any_element()
    }
}

/// Closes every overlay opened with `parent` as its parent.
pub fn close_children(window: &mut Window, cx: &mut App, parent: &str) {
    let Some(host) = OverlayHost::of(window, cx) else { return };
    let first = host.read(cx).stack.iter().find(|e| e.overlay.parent.as_deref() == Some(parent)).map(|e| e.overlay.id.clone());
    if let Some(id) = first {
        close(window, cx, &id);
    }
}
