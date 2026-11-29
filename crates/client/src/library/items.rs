use super::{LibraryView, menus, model};
use crate::{
    dialogs,
    nav::{self, Screen},
    sample::{self, NoteKind, TAGS},
};
use gpui::{AnyElement, App, Entity, FontWeight, IntoElement, SharedString, Window, div, prelude::*};
use gpui_elements::editable_text::EditableTextState;
use model::{Hit, Node, Query, View};
use std::rc::Rc;
use ui::{
    Button, Card, CardMedia, Icon, IconButton, ExplorerRow, ItemCard, Layout, LinkCard, SearchField, Size, Tag, Theme, Variant, icon,
    theme::{Family, TextStyle},
};

#[derive(Clone, Copy)]
pub enum Item {
    Title,
    Banner,
    Search,
    Toolbar,
    Empty,
    Row(usize),
    Cards(usize, usize),
    Tags,
    Recents,
}

pub struct Snap {
    pub view: Entity<LibraryView>,
    pub search: Entity<EditableTextState>,
    pub query: Query,
    pub mode: View,
    pub cols: usize,
    pub wide: bool,
    pub hits: Rc<Vec<Hit>>,
    pub items: Rc<Vec<Item>>,
}

const RECENT: usize = 3;

pub fn build(wide: bool, mode: View, cols: usize, hits: usize) -> Vec<Item> {
    let mut out = Vec::with_capacity(hits + 8);
    if !wide {
        out.extend([Item::Title, Item::Banner]);
    }
    out.extend([Item::Search, Item::Toolbar]);
    match (hits, mode) {
        (0, _) => out.push(Item::Empty),
        (n, View::Tree) => out.extend((0..n).map(Item::Row)),
        (n, View::Grid) => out.extend((0..n).step_by(cols).map(|s| Item::Cards(s, (s + cols).min(n)))),
    }
    if !wide {
        out.extend([Item::Tags, Item::Recents]);
    }
    out
}

pub fn render(s: &Snap, ix: usize, window: &mut Window, cx: &mut App) -> AnyElement {
    let th = Theme::get(cx);
    let sp = th.space(Layout::get(cx));
    let item = s.items[ix];
    let (gap, el) = match item {
        Item::Title => (sp.lg, title(s, window, cx)),
        Item::Banner => (sp.xl, div().max_w(sp.xl * 24.).child(banner()).into_any_element()),
        Item::Search => (sp.lg, search(s, &th, cx)),
        Item::Toolbar => (sp.lg, toolbar(s, window, cx)),
        Item::Empty => (sp.lg, empty(s, &th, cx)),
        Item::Row(i) => (sp.xs, row(s, &s.hits[i], &th)),
        Item::Cards(a, b) => (sp.lg, cards(s, a, b, &th, sp.lg)),
        Item::Tags => (sp.xl, tags(s, &th, cx)),
        Item::Recents => (sp.xl, recents(s, &th, cx)),
    };
    div().pb(gap).child(el).into_any_element()
}

pub fn title(s: &Snap, _: &mut Window, cx: &mut App) -> AnyElement {
    let th = Theme::get(cx);
    let layout = Layout::get(cx);
    let sp = th.space(layout);
    let size = th.tokens.text.title * 2.;
    let heading = TextStyle::new(Family::Heading, size, FontWeight::EXTRA_LIGHT, th.tokens.palette.fg);
    let _ = s;
    let el = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(sp.md)
        .child(th.text(div(), &heading).child("Digital Library"))
        .when(layout.compact(), |e| {
            e.child(IconButton::new("library.settings", Icon::Settings, "Settings").on_click(|_, _, cx| nav::go(Screen::Settings, cx)))
        });
    if s.wide { div().flex().flex_col().gap(sp.lg).child(el).child(div().max_w(sp.xl * 24.).child(banner())).into_any_element() } else { el.into_any_element() }
}

fn banner() -> LinkCard {
    LinkCard::new("library.banner.feedback", Icon::MessageSquarePlus, "Beta feedback", "Hit a bug or have an idea? Tell us in a short form.")
}

fn search(s: &Snap, th: &Theme, cx: &App) -> AnyElement {
    let sp = th.space(Layout::get(cx));
    let filled = !s.query.text.is_empty();
    let input = s.search.clone();
    div()
        .relative()
        .child(SearchField::new("library.search", "Search studio...").placeholder("Search studio...").state(s.search.clone()))
        .when(filled, |e| {
            e.child(
                div().absolute().top_0().right(sp.xs).h(sp.field).flex().items_center().child(
                    IconButton::new("library.search.clear", Icon::X, "Clear").size(Size::Sm).on_click(move |_, _, cx| {
                        input.update(cx, |t, cx| t.emplace("", cx));
                    }),
                ),
            )
        })
        .into_any_element()
}

fn toolbar(s: &Snap, window: &mut Window, cx: &mut App) -> AnyElement {
    let th = Theme::get(cx);
    let sp = th.space(Layout::get(cx));
    let p = &th.tokens.palette;
    let q = &s.query;
    let view = &s.view;
    let crumb = |id: String, label: &'static str, folder: Option<usize>, templates: bool| {
        let v = view.clone();
        Button::new(id, label).variant(Variant::Ghost).on_click(move |_, _, cx| v.update(cx, |t, cx| t.open_folder(folder, templates, cx)))
    };
    let mut crumbs = div().flex().flex_wrap().items_center().gap(sp.xs).min_w_0().child(crumb("library.crumb.root".into(), "Explorer", None, false));
    for f in model::chain(q.folder) {
        let folder = &sample::library().folders[f];
        crumbs = crumbs
            .child(icon(Icon::ChevronRight).size(sp.icon_sm).text_color(p.muted))
            .child(crumb(format!("library.crumb.{}", folder.id), folder.name, Some(f), false));
    }
    if q.templates {
        crumbs = crumbs.child(icon(Icon::ChevronRight).size(sp.icon_sm).text_color(p.muted)).child(crumb("library.crumb.templates".into(), "Templates", None, true));
    }
    let me = s.view.clone();
    let sort = IconButton::new("library.sort", menus::sort_icon(q.sort), menus::sort_label(q.sort)).on_click({
        let me = me.clone();
        move |_, _, cx| me.update(cx, |t, cx| {
            t.query.sort = t.query.sort.next();
            cx.notify();
        })
    });
    let (mode_icon, mode_label) = match s.mode {
        View::Tree => (Icon::List, "View: List"),
        View::Grid => (Icon::LayoutGrid, "View: Grid"),
    };
    let toggle = IconButton::new("library.view", mode_icon, mode_label).on_click(move |_, _, cx| {
        me.update(cx, |t, cx| {
            t.view = if t.view == View::Tree { View::Grid } else { View::Tree };
            cx.notify();
        })
    });
    let create = menus::create(q.templates).dropdown(
        Button::new("library.create.trigger", "New").icon(Icon::Plus).icon_end(Icon::ChevronDown).tooltip("New"),
        window,
        cx,
    );
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(sp.md)
        .child(crumbs)
        .child(div().flex().items_center().gap(sp.sm).child(sort).child(toggle).child(create))
        .into_any_element()
}

fn empty(s: &Snap, th: &Theme, cx: &App) -> AnyElement {
    let sp = th.space(Layout::get(cx));
    let q = &s.query;
    let browsing = q.text.trim().is_empty() && q.tags.is_empty();
    let msg = if !q.text.trim().is_empty() {
        "No results found"
    } else if !q.tags.is_empty() {
        "No items match the selected tags"
    } else if q.templates {
        "Start new canvases from a template. To turn a canvas into one, long-press or right-click it and choose “Save as template”."
    } else {
        "No files yet"
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(sp.lg)
        .py(sp.xl)
        .child(th.text(div().text_center(), &th.recipes.dialog.description).child(msg))
        .when(browsing && q.templates, |e| {
            e.child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(sp.sm)
                    .child(Button::new("library.empty.new-template", "New template").icon(Icon::Plus).size(Size::Lg))
                    .child(Button::new("library.empty.import-template", "Import template").icon(Icon::Import).variant(Variant::Outline).size(Size::Lg)),
            )
        })
        .when(browsing && !q.templates, |e| e.child(Button::new("library.empty.new-canvas", "New Canvas").icon(Icon::Plus).size(Size::Lg)))
        .into_any_element()
}

fn access_name(name: &str, tags: &[usize]) -> String {
    if tags.is_empty() {
        return name.to_string();
    }
    let shown: Vec<String> = tags.iter().take(2).map(|&t| format!("#{}", TAGS[t])).collect();
    let more = tags.len().saturating_sub(2);
    let overflow = match more {
        0 => String::new(),
        1 => ", 1 more tag".to_string(),
        n => format!(", {n} more tags"),
    };
    format!("{name}, tags: {}{overflow}", shown.join(", "))
}

fn tag_names(tags: &[usize]) -> Vec<SharedString> {
    tags.iter().map(|&t| SharedString::new_static(TAGS[t])).collect()
}

fn kind_icon(k: NoteKind) -> Icon {
    match k {
        NoteKind::Canvas | NoteKind::Pdf => Icon::FileText,
        NoteKind::Image => Icon::Image,
        NoteKind::Csv => Icon::Table2,
    }
}

fn open_note(cx: &mut App) {
    menus::open_note(cx);
}

fn row(s: &Snap, h: &Hit, th: &Theme) -> AnyElement {
    let lib = sample::library();
    let p = &th.tokens.palette;
    match h.node {
        Node::Templates => {
            let v = s.view.clone();
            ExplorerRow::new("library.explorer.templates", "Templates", Icon::LayoutTemplate, "Templates")
                .folder()
                .icon_color(p.marker)
                .on_click(move |_, _, cx| v.update(cx, |t, cx| t.open_folder(None, true, cx)))
                .on_context(|pos, w, cx| menus::templates().open_at(pos, w, cx))
                .into_any_element()
        }
        Node::Folder(i) => {
            let f = &lib.folders[i];
            let v = s.view.clone();
            ExplorerRow::new(format!("library.explorer.{}", f.id), f.name, Icon::Folder, f.name)
                .folder()
                .icon_color(p.folder[f.color.unwrap_or(0) as usize % 8])
                .hits(h.hits.clone())
                .on_click(move |_, _, cx| v.update(cx, |t, cx| t.open_folder(Some(i), false, cx)))
                .on_context(move |pos, w, cx| menus::folder(i).open_at(pos, w, cx))
                .into_any_element()
        }
        Node::Note(i) => {
            let n = &lib.notes[i];
            let mut r = ExplorerRow::new(format!("library.explorer.{}", n.id), access_name(&n.name, n.tags), kind_icon(n.kind), n.name.clone())
                .hits(h.hits.clone())
                .tags(tag_names(n.tags))
                .on_click(|_, _, cx| open_note(cx))
                .on_context(move |pos, w, cx| menus::note(i).open_at(pos, w, cx));
            if let Some((t, hits)) = &h.snippet {
                r = r.snippet(t.clone(), hits.clone());
            }
            r.into_any_element()
        }
    }
}

fn cards(s: &Snap, a: usize, b: usize, th: &Theme, gap: gpui::Pixels) -> AnyElement {
    let lib = sample::library();
    let p = &th.tokens.palette;
    let mut r = div().flex().gap(gap);
    for h in &s.hits[a..b] {
        let card = match h.node {
            Node::Templates => {
                let v = s.view.clone();
                ItemCard::new("library.explorer.templates", "Templates", CardMedia::Folder(p.marker), "Templates")
                    .on_click(move |_, _, cx| v.update(cx, |t, cx| t.open_folder(None, true, cx)))
                    .on_context(|pos, w, cx| menus::templates().open_at(pos, w, cx))
            }
            Node::Folder(i) => {
                let f = &lib.folders[i];
                let v = s.view.clone();
                ItemCard::new(format!("library.explorer.{}", f.id), f.name, CardMedia::Folder(p.folder[f.color.unwrap_or(0) as usize % 8]), f.name)
                    .hits(h.hits.clone())
                    .on_click(move |_, _, cx| v.update(cx, |t, cx| t.open_folder(Some(i), false, cx)))
                    .on_context(move |pos, w, cx| menus::folder(i).open_at(pos, w, cx))
            }
            Node::Note(i) => {
                let n = &lib.notes[i];
                let mut c = ItemCard::new(format!("library.explorer.{}", n.id), access_name(&n.name, n.tags), CardMedia::Icon(kind_icon(n.kind)), n.name.clone())
                    .hits(h.hits.clone())
                    .tags(tag_names(n.tags))
                    .on_click(|_, _, cx| open_note(cx))
                    .on_context(move |pos, w, cx| menus::note(i).open_at(pos, w, cx));
                if let Some((t, hits)) = &h.snippet {
                    c = c.snippet(t.clone(), hits.clone());
                }
                c
            }
        };
        r = r.child(div().flex_1().min_w_0().flex().child(card));
    }
    for _ in b - a..s.cols {
        r = r.child(div().flex_1());
    }
    r.into_any_element()
}

fn tags(s: &Snap, th: &Theme, cx: &App) -> AnyElement {
    let sp = th.space(Layout::get(cx));
    let p = &th.tokens.palette;
    let count = TAGS.len();
    let header = div()
        .flex()
        .items_center()
        .gap(sp.sm)
        .child(icon(Icon::Hash).size(sp.icon_sm).text_color(p.muted))
        .child(th.text(div().flex_1(), &th.recipes.menu.label).child("Tags"))
        .child(th.text(div(), &th.recipes.menu.shortcut).child(count.to_string()))
        .child(IconButton::new("library.tags.add", Icon::Plus, "New tag").size(Size::Sm).on_click(|_, w, cx| dialogs::new_tag(w, cx)));
    let chips = div().flex().flex_wrap().gap(sp.sm).children(TAGS.iter().enumerate().map(|(t, name)| {
        let v = s.view.clone();
        let on = s.query.tags.contains(&t);
        div()
            .id(format!("library.tags.{name}.ctx"))
            .on_mouse_down(gpui::MouseButton::Right, move |_, w, cx| dialogs::delete_tag(name, 3 + t, w, cx))
            .child(Tag::new(format!("library.tags.{name}"), format!("#{name}")).selected(on).on_click(move |_, _, cx| v.update(cx, |l, cx| l.toggle_tag(t, cx))))
    }));
    Card::new().child(div().flex().flex_col().gap(sp.md).child(header).child(chips)).into_any_element()
}

fn recents(s: &Snap, th: &Theme, cx: &App) -> AnyElement {
    let sp = th.space(Layout::get(cx));
    let lib = sample::library();
    let heading = TextStyle::new(Family::Heading, th.tokens.text.title, FontWeight::NORMAL, th.tokens.palette.fg);
    let _ = s;
    div()
        .flex()
        .flex_col()
        .gap(sp.lg)
        .child(th.text(div(), &heading).child("Recently Opened"))
        .children(lib.notes.iter().take(RECENT).enumerate().map(|(i, n)| {
            ItemCard::new(
                format!("library.recent.{}", n.id),
                access_name(&n.name, n.tags),
                CardMedia::Icon(kind_icon(n.kind)),
                n.name.clone(),
            )
            .meta(format!("{} • {}", model::kind_label(n.kind), n.edited), sp.xl * 4.5)
            .when(i == 0, |c| c.featured())
            .tags(tag_names(n.tags))
            .on_click(|_, _, cx| open_note(cx))
            .on_context(move |pos, w, cx| menus::note(i).open_at(pos, w, cx))
        }))
        .into_any_element()
}

pub fn side(s: &Snap, _: &mut Window, cx: &mut App) -> AnyElement {
    let th = Theme::get(cx);
    let sp = th.space(Layout::get(cx));
    div().flex().flex_col().gap(sp.xl).child(tags(s, &th, cx)).child(recents(s, &th, cx)).into_any_element()
}
