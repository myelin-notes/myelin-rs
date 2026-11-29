use crate::theme::{Mark, Marker};
use gpui::{Div, ElementId, Entity, SharedString, Window, App, div, prelude::*};
use std::rc::Rc;

pub mod button;
pub mod canvas;
pub mod choice;
pub mod dialog;
pub mod explorer;
pub mod form;
pub mod input;
pub mod menu;
pub mod misc;
pub mod popover;
pub mod shell;
pub mod toast;
pub mod tooltip;

pub use button::{Button, IconButton, Size, Toolbar};
pub use canvas::{DetailRow, Stepper, Swatch, ToolItem, section_label};
pub use dialog::{Dialog, DialogAction, Sheet};
pub use explorer::{CardMedia, ExplorerRow, ItemCard, LinkCard, ResultRow, highlighted};
pub use choice::Choice;
pub use form::{Checkbox, Lead, RadioGroup, Segmented, Slider, Switch};
pub use input::{SearchField, TextInput};
pub use menu::{Item, Menu};
pub use misc::{Card, Chip, Kbd, ListRow, Separator, Tabs, Tag, Tone, scroll_area};
pub use popover::Popover;
pub use shell::{ResizeHandle, TabItem, TreeRow, WindowControl};
pub use tooltip::TooltipExt;

pub type ClickHandler = Rc<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;
pub type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
pub type ChangeHandler<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

pub(crate) fn eid(id: &SharedString) -> ElementId {
    ElementId::from(id.clone())
}

/// The value a control shows: the caller's when `controlled`, else its own state kept in the window under `id`.
pub(crate) fn value<T: Clone + 'static>(id: &SharedString, init: T, controlled: bool, window: &mut Window, cx: &mut App) -> (T, Entity<T>) {
    let state = window.use_keyed_state((eid(id), "value"), cx, |_, _| init.clone());
    let cur = if controlled { init } else { state.read(cx).clone() };
    (cur, state)
}

pub(crate) fn commit<T: Clone + 'static>(
    state: &Entity<T>,
    controlled: bool,
    next: T,
    on_change: &Option<ChangeHandler<T>>,
    window: &mut Window,
    cx: &mut App,
) {
    if !controlled {
        state.update(cx, |v, cx| {
            *v = next.clone();
            cx.notify();
        });
    }
    if let Some(f) = on_change {
        f(next, window, cx);
    }
}

pub(crate) fn marker_el(m: &Marker) -> Div {
    let (w, h) = if m.kind == Mark::Segment { (m.short, m.long) } else { (m.long, m.short) };
    div().w(w).h(h).flex_none().rounded_full().bg(m.color)
}
