use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use gpui::{
    App, Div, ElementId, FocusHandle, Global, MouseButton, SharedString, Stateful,
    WeakFocusHandle, Window, prelude::*,
};

use crate::{Theme, theme::Shadow};

pub type OnSelect = std::rc::Rc<dyn Fn(usize, &mut Window, &mut App)>;

const TYPE_AHEAD: Duration = Duration::from_millis(1000);

#[derive(Default)]
struct Registry {
    handles: RefCell<HashMap<ElementId, FocusHandle>>,
    // Menu choices are reached by arrow keys, so they aren't tab stops.
    roving: RefCell<HashSet<ElementId>>,
    typed: RefCell<Option<(String, Instant)>>,
    // What had focus when each modal opened; `None` when nothing did.
    openers: RefCell<HashMap<ElementId, Option<WeakFocusHandle>>>,
}

impl Global for Registry {}

pub(crate) fn install(cx: &mut App) {
    cx.set_global(Registry::default());
    // Only a Tab nothing handled reaches this, so a text field or a menu that takes Tab keeps it.
    cx.observe_keystrokes(|e, window, cx| {
        let k = &e.keystroke;
        if e.action.is_some()
            || k.key != "tab"
            || k.modifiers.control
            || k.modifiers.alt
            || k.modifiers.platform
            || k.modifiers.function
        {
            return;
        }
        if k.modifiers.shift {
            window.focus_prev(cx)
        } else {
            window.focus_next(cx)
        }
    })
    .detach();
}

/// The focus handle for the control with this id, the same one every frame, so a control's siblings can move focus to it.
pub fn focus_handle(id: &ElementId, cx: &App) -> FocusHandle {
    let Some(registry) = cx.try_global::<Registry>() else {
        return cx.focus_handle().tab_stop(true);
    };
    let handle = registry
        .handles
        .borrow_mut()
        .entry(id.clone())
        .or_insert_with(|| cx.focus_handle())
        .clone();
    handle.tab_stop(!registry.roving.borrow().contains(id))
}

pub fn focus(id: &ElementId, window: &mut Window, cx: &mut App) {
    window.focus(&focus_handle(id, cx), cx);
}

/// A tab stop whose focus ring shows for keyboard focus only. A pointer press doesn't take focus, so the canvas keeps its keys after a click on a tool.
pub fn focusable(el: Stateful<Div>, th: &Theme) -> Stateful<Div> {
    let ring = Shadow {
        inset: true,
        ..Shadow::ring(2., th.recipes.focus.color)
    }
    .to_gpui();
    el.tab_index(0)
        .focus_visible_style(move |s| s.shadow(vec![ring]))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

/// The index a radio group moves to for `key` from item `i` of `n`, wrapping at both ends.
pub fn radio_step(key: &str, i: usize, n: usize) -> Option<usize> {
    match key {
        "left" | "up" => Some((i + n - 1) % n),
        "right" | "down" => Some((i + 1) % n),
        "home" => Some(0),
        "end" => Some(n - 1),
        _ => None,
    }
}

/// Roving radio behaviour for item `i` of `ids`: the selected item is the group's one tab stop, and the arrow keys, Home and End move focus and selection together.
pub fn radio(
    el: Stateful<Div>,
    ids: &std::rc::Rc<[ElementId]>,
    i: usize,
    selected: usize,
    th: &Theme,
    cx: &App,
    on_select: OnSelect,
) -> Stateful<Div> {
    let handle = focus_handle(&ids[i], cx).tab_stop(i == selected);
    let ids = ids.clone();
    focusable(el.track_focus(&handle), th).on_key_down(move |e, window, cx| {
        if e.keystroke.modifiers.modified() {
            return;
        }
        if let Some(j) = radio_step(&e.keystroke.key, i, ids.len()) {
            cx.stop_propagation();
            focus(&ids[j], window, cx);
            on_select(j, window, cx);
        }
    })
}

/// Where a menu's focus goes for `key`: arrows step with wrap, Home and End jump, and typing jumps to the next label starting with what was typed in the last second.
pub fn menu_step(
    key: &str,
    typed: Option<&str>,
    current: Option<usize>,
    labels: &[SharedString],
    type_ahead: &mut Option<(String, Instant)>,
    now: Instant,
) -> Option<usize> {
    let n = labels.len();
    if n == 0 {
        return None;
    }
    match key {
        "down" => return Some(current.map_or(0, |c| (c + 1) % n)),
        "up" => return Some(current.map_or(n - 1, |c| (c + n - 1) % n)),
        "home" => return Some(0),
        "end" => return Some(n - 1),
        _ => {}
    }
    let c = typed?
        .chars()
        .next()
        .filter(|c| !c.is_control() && !c.is_whitespace())?
        .to_lowercase()
        .to_string();
    let prefix = match type_ahead.take() {
        Some((s, at)) if now.duration_since(at) < TYPE_AHEAD => s + &c,
        _ => c,
    };
    // A lone or repeated letter moves on to the next item starting with it; a longer prefix may stay put.
    let first = prefix.chars().next()?;
    let repeated = prefix.chars().all(|p| p == first);
    let needle = if repeated {
        first.to_string()
    } else {
        prefix.clone()
    };
    let from = current.map_or(0, |c| if repeated { c + 1 } else { c });
    let hit = (0..n)
        .map(|d| (from + d) % n)
        .find(|&j| labels[j].to_lowercase().starts_with(&needle));
    *type_ahead = Some((prefix, now));
    hit
}

/// Makes `menu` keyboard-navigable: Up, Down, Home, End and typing move focus between `items` (id and label), Escape and Tab call `on_close`.
/// Enter and Space choose the focused item, since an item's click handler also answers them. Items stop being tab stops, so Tab leaves the menu as a whole.
pub fn menu_nav(
    menu: Stateful<Div>,
    id: ElementId,
    items: Vec<(ElementId, SharedString)>,
    cx: &App,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    if let Some(r) = cx.try_global::<Registry>() {
        r.roving
            .borrow_mut()
            .extend(items.iter().map(|(item, _)| item.clone()));
    }
    let handle = focus_handle(&id, cx).tab_stop(false);
    menu.track_focus(&handle).on_key_down(move |e, window, cx| {
        let k = &e.keystroke;
        if k.modifiers.control
            || k.modifiers.alt
            || k.modifiers.platform
            || k.modifiers.function
        {
            return;
        }
        match k.key.as_str() {
            "escape" => {
                cx.stop_propagation();
                on_close(window, cx);
            }
            "tab" => on_close(window, cx),
            key => {
                let current = items
                    .iter()
                    .position(|(id, _)| focus_handle(id, cx).is_focused(window));
                let labels: Vec<_> = items.iter().map(|(_, l)| l.clone()).collect();
                let next = cx.try_global::<Registry>().and_then(|r| {
                    menu_step(
                        key,
                        k.key_char.as_deref(),
                        current,
                        &labels,
                        &mut r.typed.borrow_mut(),
                        Instant::now(),
                    )
                });
                if let Some(j) = next {
                    cx.stop_propagation();
                    focus(&items[j].0, window, cx);
                }
            }
        }
    })
}

/// Marks `el` as a menu choice: reachable by arrow keys through `menu_nav`, highlighted like a hovered item while it has keyboard focus.
pub(crate) fn menu_choice(
    el: Stateful<Div>,
    id: &ElementId,
    highlight: impl Fn(gpui::StyleRefinement) -> gpui::StyleRefinement + 'static,
    cx: &App,
) -> Stateful<Div> {
    // Pointer hover only joins the keyboard highlight once a choice of the menu has focus, so hovering a menu opened by pointer leaves the canvas its keys.
    let id = id.clone();
    el.track_focus(&focus_handle(&id, cx))
        .focus_visible_style(highlight)
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_hover(move |hovered, window, cx| {
            if *hovered && menu_has_focus(window, cx) {
                focus(&id, window, cx);
            }
        })
}

/// Notes what has focus for the modal `id`; called while it opens, before its content takes focus.
pub(crate) fn remember_opener(id: &ElementId, window: &Window, cx: &App) {
    if let Some(r) = cx.try_global::<Registry>() {
        r.openers
            .borrow_mut()
            .insert(id.clone(), window.focused(cx).map(|h| h.downgrade()));
    }
}

/// Gives focus back to what `remember_opener` noted for `id`, once; a handle that no longer exists leaves focus where the caller put it.
pub(crate) fn restore_opener(id: &ElementId, window: &mut Window, cx: &mut App) {
    let Some(handle) = cx
        .try_global::<Registry>()
        .and_then(|r| r.openers.borrow_mut().remove(id))
        .flatten()
        .and_then(|h| h.upgrade())
    else {
        return;
    };
    window.focus(&handle, cx);
}

fn menu_has_focus(window: &Window, cx: &App) -> bool {
    cx.try_global::<Registry>().is_some_and(|r| {
        r.roving.borrow().iter().any(|id| {
            r.handles
                .borrow()
                .get(id)
                .is_some_and(|h| h.is_focused(window))
        })
    })
}
