pub mod dialogs;
mod kit;
mod misc;
mod panels;
mod presets;
pub mod sample;
mod search;
mod selection;
mod status;
mod title;
mod toolbar;
mod tools;
pub mod version_history;

use std::{cell::Cell, rc::Rc};

use gpui::{AnyView, App, Bounds, Context, Entity, IntoElement, ParentElement, Pixels, Point, Render, StyleRefinement, Styled, WeakEntity, Window, div, prelude::*};
use myelin_core::doc::Document;
use ui::{Layout, Theme};

use crate::{session::Session, view::CanvasView};
use panels::Values;
use selection::{SelKind, SelectionBar};
use status::StatusBar;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Panel {
    Options,
    Shelf,
    Insert,
    Embed,
}

impl Panel {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Panel::Options => "canvas.toolbar.options",
            Panel::Shelf => "canvas.toolbar.shelf",
            Panel::Insert => "canvas.toolbar.insert",
            Panel::Embed => "canvas.toolbar.embed",
        }
    }
}

type Anchor = Rc<Cell<Bounds<Pixels>>>;

pub struct Chrome {
    canvas: WeakEntity<CanvasView>,
    tool: usize,
    preset: usize,
    panel: Option<Panel>,
    ruler: bool,
    search: bool,
    search_at: usize,
    values: Values,
    tool_anchors: Vec<Anchor>,
    insert_anchor: Anchor,
    shelf_anchor: Anchor,
    template: Option<gpui::SharedString>,
    wheel: Option<Point<Pixels>>,
    pdf_quote: Option<Point<Pixels>>,
}

impl Chrome {
    fn new(canvas: WeakEntity<CanvasView>) -> Self {
        Self {
            canvas,
            tool: tools::index_of(Default::default()),
            preset: 0,
            panel: None,
            ruler: false,
            search: false,
            search_at: 1,
            values: Values::default(),
            tool_anchors: tools::TOOLS.iter().map(|_| Anchor::default()).collect(),
            insert_anchor: Anchor::default(),
            shelf_anchor: Anchor::default(),
            template: None,
            wheel: None,
            pdf_quote: None,
        }
    }

    /// Shows the template fields bar for a canvas that is a template.
    pub fn set_template(&mut self, name: Option<gpui::SharedString>, cx: &mut Context<Self>) {
        self.template = name;
        cx.notify();
    }
}

impl Render for Chrome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let sp = th.space(layout);
        let rail = self.rail(&th, layout, window, cx);
        let title = self.title_bar(window, cx);
        let presets = self.presets_bar(&th, cx);
        let top = self.top_stack(&th, presets, window, cx);
        let root = div().relative().size_full();
        let root = if layout.compact() {
            root.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(sp.lg)
                    .px(sp.lg)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(sp.md)
                    .child(top)
                    .child(div().w_full().flex().justify_end().child(title))
                    .child(rail),
            )
        } else {
            // One row so the presets centre in what the title bar leaves; when they don't fit beside it they wrap under it.
            root.child(
                div()
                    .absolute()
                    .top(sp.lg)
                    .left(sp.xl * 3.)
                    .right(sp.lg)
                    .flex()
                    .flex_wrap_reverse()
                    .items_end()
                    .gap(sp.lg)
                    .child(div().flex_1().flex().justify_center().child(top))
                    .child(div().flex_none().child(title)),
            )
                .child(div().absolute().left(sp.lg).top_0().bottom_0().flex().items_center().child(rail))
        };
        root.children(self.floating(&th, window, cx))
    }
}

/// The three chrome entities and what the canvas pushes into them.
pub struct Host {
    chrome: Entity<Chrome>,
    status: Entity<StatusBar>,
    selection: Entity<SelectionBar>,
    zoom: u32,
    sel: Option<([f32; 4], SelKind)>,
}

impl Host {
    pub fn new(canvas: WeakEntity<CanvasView>, cx: &mut App) -> Self {
        Self {
            chrome: cx.new(|_| Chrome::new(canvas)),
            status: cx.new(|_| StatusBar::new()),
            selection: cx.new(|_| SelectionBar::new()),
            zoom: 100,
            sel: None,
        }
    }

    /// Pushes only what changed, so a frame that moves nothing notifies nothing.
    pub fn sync(&mut self, session: &Session, doc: &Document, cx: &mut App) {
        let zoom = (session.camera.zoom * 100.).round() as u32;
        if zoom != self.zoom {
            self.zoom = zoom;
            self.status.update(cx, |s, cx| s.set_zoom(zoom, cx));
        }
        let sel = selection::read(session, doc);
        if sel != self.sel {
            self.sel = sel;
            self.selection.update(cx, |s, cx| s.set(sel, cx));
        }
    }

    pub fn open_context_insert(&self, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
        misc::context_insert(at, window, cx);
    }

    pub fn open_wheel(&self, at: Point<Pixels>, cx: &mut App) {
        self.chrome.update(cx, |c, cx| {
            c.wheel = Some(at);
            cx.notify();
        });
    }

    /// The chrome as one child of the canvas root; the shell owns safe areas.
    pub fn element(&self) -> impl IntoElement {
        let full = || StyleRefinement::default().size_full();
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(div().absolute().size_full().child(AnyView::from(self.selection.clone()).cached(full())))
            .child(div().absolute().size_full().child(AnyView::from(self.status.clone()).cached(full())))
            .child(div().absolute().size_full().child(AnyView::from(self.chrome.clone()).cached(full())))
    }
}
