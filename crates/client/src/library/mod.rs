mod items;
mod menus;
pub mod model;

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ListAlignment, ListState, Render, Window, canvas, div, list, prelude::*, px,
};
use gpui_elements::editable_text::{EditableTextState, StringStorage};
use items::Item;
use model::{Hit, Query, Sort, View};
use std::{cell::Cell, rc::Rc};
use ui::{Layout, Theme, Width, scroll_area};

pub const TEMPLATES: &[&str] = &["Cornell notes", "Weekly planner", "Lab report"];

const CARD_MIN: f32 = 198.;
const CARD_GAP: f32 = 16.;

pub struct LibraryView {
    search: Entity<EditableTextState>,
    query: Query,
    computed: Option<Query>,
    hits: Rc<Vec<Hit>>,
    view: View,
    items: Rc<Vec<Item>>,
    sig: Option<(Width, View, usize, u32)>,
    generation: u32,
    list: ListState,
    width: Rc<Cell<f32>>,
}

impl LibraryView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| EditableTextState::new(StringStorage::default(), cx));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        Self {
            search,
            query: Query { folder: None, templates: false, text: String::new(), tags: Vec::new(), sort: Sort::NameAsc },
            computed: None,
            hits: Rc::default(),
            view: View::Tree,
            items: Rc::default(),
            sig: None,
            generation: 0,
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            width: Rc::new(Cell::new(0.)),
        }
    }

    fn open_folder(&mut self, folder: Option<usize>, templates: bool, cx: &mut Context<Self>) {
        self.query.folder = folder;
        self.query.templates = templates;
        cx.notify();
    }

    fn toggle_tag(&mut self, tag: usize, cx: &mut Context<Self>) {
        match self.query.tags.iter().position(|t| *t == tag) {
            Some(i) => {
                self.query.tags.remove(i);
            }
            None => self.query.tags.push(tag),
        }
        cx.notify();
    }

    fn columns(&self, window: &Window) -> usize {
        if self.view == View::Tree {
            return 1;
        }
        let w = match self.width.get() {
            w if w > 0. => w,
            _ => f32::from(window.viewport_size().width) - 96.,
        };
        (((w + CARD_GAP) / (CARD_MIN + CARD_GAP)) as usize).max(1)
    }
}

impl Render for LibraryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = Layout::get(cx);
        let th = Theme::get(cx);
        let sp = th.space(layout);

        let text = self.search.read(cx).as_str();
        if text != self.query.text {
            self.query.text = text.to_string();
        }
        if self.computed.as_ref() != Some(&self.query) {
            self.hits = Rc::new(model::run(&self.query));
            self.computed = Some(self.query.clone());
            self.generation += 1;
        }

        let cols = self.columns(window);
        let sig = (layout.width, self.view, cols, self.generation);
        if self.sig != Some(sig) {
            self.sig = Some(sig);
            self.items = Rc::new(items::build(layout.width == Width::Wide, self.view, cols, self.hits.len()));
            self.list.reset(self.items.len());
        }

        let me = cx.entity();
        let snap = Rc::new(items::Snap {
            view: me.clone(),
            search: self.search.clone(),
            query: self.query.clone(),
            mode: self.view,
            cols,
            wide: layout.width == Width::Wide,
            hits: self.hits.clone(),
            items: self.items.clone(),
        });
        let pad = match layout.width {
            Width::Compact => sp.xl,
            Width::Regular => sp.xl + sp.sm,
            Width::Wide => sp.xl * 2.,
        };
        let main = {
            let snap = snap.clone();
            list(self.list.clone(), move |ix, window, cx| items::render(&snap, ix, window, cx)).size_full()
        };
        let measure = {
            let (width, id) = (self.width.clone(), me.entity_id());
            canvas(
                move |b, _, cx| {
                    let w = f32::from(b.size.width);
                    if (width.get() - w).abs() > 0.5 {
                        width.set(w);
                        cx.notify(id);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        };
        let main = div().relative().flex_1().min_w_0().h_full().child(main).child(measure);

        let page = div().size_full().flex().flex_col().pt(pad / 2.).px(pad);
        if layout.width == Width::Wide {
            let side = scroll_area("library.side").w(sp.xl * 14.).flex_none().h_full().pl(pad / 2.).child(items::side(&snap, window, cx));
            page.child(items::title(&snap, window, cx))
                .child(div().mt(sp.lg).flex().gap(sp.xl).flex_1().min_h_0().child(main).child(side))
        } else {
            page.child(main)
        }
    }
}

