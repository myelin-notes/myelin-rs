use super::bar_height;
use crate::{
    nav::{self, Screen},
    sample::{self, NoteKind},
};
use gpui::{Context, IntoElement, Pixels, Render, SharedString, Window, div, px, prelude::*, uniform_list};
use std::{collections::HashSet, ops::Range};
use ui::{
    Icon, IconButton, Item, Layout, ListRow, Menu, ResizeHandle, SearchField, Size, TreeRow, Theme, Variant, scroll_area,
    theme::{Family, TextStyle},
};

const TAGS_MIN: Pixels = px(80.);
const TAGS_MAX: Pixels = px(400.);
const SORTS: [(Icon, &str); 4] = [
    (Icon::ArrowDownAZ, "Name (A-Z)"),
    (Icon::ArrowDownZA, "Name (Z-A)"),
    (Icon::Clock, "Recently modified"),
    (Icon::CalendarPlus, "Recently created"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Node {
    Folder(usize),
    Note(usize),
}

#[derive(Clone, Copy)]
struct Row {
    node: Node,
    depth: usize,
}

pub struct Sidebar {
    note_ids: Vec<SharedString>,
    note_names: Vec<SharedString>,
    tag_ids: Vec<SharedString>,
    tag_labels: Vec<SharedString>,
    tag_counts: Vec<SharedString>,
    kids: Vec<Vec<Node>>,
    roots: Vec<Node>,
    expanded: HashSet<usize>,
    rows: Vec<Row>,
    selected: Option<Node>,
    sort: usize,
    tags_open: bool,
    tags_height: Pixels,
    active_tags: HashSet<usize>,
    new_menu: Menu,
    folder_menu: Menu,
    file_menu: Menu,
}

fn create_items(m: Menu) -> Menu {
    m.item(Item::new("canvas", "New Canvas").icon(Icon::LayoutGrid))
        .item(Item::new("template", "From template").icon(Icon::LayoutTemplate).submenu(|m| {
            m.item(Item::new("blank", "Blank canvas")).separator().item(Item::new("cornell", "Cornell notes")).item(Item::new("grid", "Grid paper"))
        }))
        .item(Item::new("folder", "New Folder").icon(Icon::FolderPlus))
        .item(Item::new("import", "Import").icon(Icon::Import))
}

impl Sidebar {
    pub fn new() -> Self {
        let lib = sample::library();
        let by_name = |a: &Node, b: &Node| {
            let name = |n: &Node| match *n {
                Node::Folder(i) => lib.folders[i].name,
                Node::Note(i) => lib.notes[i].name.as_str(),
            };
            name(a).cmp(name(b))
        };
        let mut kids: Vec<Vec<Node>> = vec![Vec::new(); lib.folders.len()];
        let mut roots = Vec::new();
        for (i, f) in lib.folders.iter().enumerate() {
            match f.parent {
                Some(p) => kids[p].push(Node::Folder(i)),
                None => roots.push(Node::Folder(i)),
            }
        }
        for (i, n) in lib.notes.iter().enumerate() {
            kids[n.folder].push(Node::Note(i));
        }
        // Folders first, each group by name.
        let rank = |n: &Node| matches!(n, Node::Note(_));
        for k in kids.iter_mut().chain(std::iter::once(&mut roots)) {
            k.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| by_name(a, b)));
        }
        let mut counts = vec![0usize; sample::TAGS.len()];
        for n in &lib.notes {
            for &t in n.tags {
                counts[t] += 1;
            }
        }
        let new_menu = create_items(Menu::new("shell.sidebar.new-menu"));
        let manage = |m: Menu| {
            m.item(Item::new("rename", "Rename").icon(Icon::Pencil))
                .item(Item::new("move", "Move to…").icon(Icon::FolderInput))
                .item(Item::new("tags", "Manage Tags").icon(Icon::Tag))
        };
        let folder_menu = manage(Menu::new("shell.sidebar.folder-menu").item(Item::new("new", "New").icon(Icon::Plus).submenu(create_items)))
            .separator()
            .item(Item::new("remove", "Remove").icon(Icon::Trash2).destructive());
        let file_menu = manage(Menu::new("shell.sidebar.file-menu"))
            .item(Item::new("template", "Save as template").icon(Icon::LayoutTemplate))
            .item(Item::new("history", "Version History").icon(Icon::History))
            .separator()
            .item(Item::new("remove", "Remove").icon(Icon::Trash2).destructive());
        let mut s = Self {
            note_ids: lib.notes.iter().map(|n| n.id.clone().into()).collect(),
            note_names: lib.notes.iter().map(|n| n.name.clone().into()).collect(),
            tag_ids: sample::TAGS.iter().map(|t| format!("shell.sidebar.tag.{t}").into()).collect(),
            tag_labels: sample::TAGS.iter().map(|t| format!("# {t}").into()).collect(),
            tag_counts: counts.iter().map(|c| c.to_string().into()).collect(),
            kids,
            roots,
            expanded: HashSet::from([0, 5]),
            rows: Vec::new(),
            selected: None,
            sort: 0,
            tags_open: false,
            tags_height: px(160.),
            active_tags: HashSet::new(),
            new_menu,
            folder_menu,
            file_menu,
        };
        s.rebuild();
        s
    }

    fn rebuild(&mut self) {
        let mut rows = std::mem::take(&mut self.rows);
        rows.clear();
        let mut stack: Vec<(Node, usize)> = self.roots.iter().rev().map(|n| (*n, 0)).collect();
        while let Some((node, depth)) = stack.pop() {
            rows.push(Row { node, depth });
            if let Node::Folder(f) = node
                && self.expanded.contains(&f)
            {
                stack.extend(self.kids[f].iter().rev().map(|n| (*n, depth + 1)));
            }
        }
        self.rows = rows;
    }

    fn row(&self, i: usize, cx: &mut Context<Self>) -> TreeRow {
        let lib = sample::library();
        let Row { node, depth } = self.rows[i];
        let on = self.selected == Some(node);
        match node {
            Node::Folder(f) => {
                let folder = &lib.folders[f];
                let open = self.expanded.contains(&f);
                let mut row = TreeRow::new(folder.id, folder.name)
                    .depth(depth)
                    .folder(open)
                    .icon(if open { Icon::FolderOpen } else { Icon::Folder })
                    .selected(on)
                    .menu(self.folder_menu.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(Node::Folder(f));
                        if !this.expanded.remove(&f) {
                            this.expanded.insert(f);
                        }
                        this.rebuild();
                        cx.notify();
                    }));
                if let Some(c) = folder.color {
                    row = row.tint(c);
                }
                row
            }
            Node::Note(n) => {
                let note = &lib.notes[n];
                TreeRow::new(self.note_ids[n].clone(), self.note_names[n].clone())
                    .depth(depth)
                    .icon(match note.kind {
                        NoteKind::Canvas => Icon::LayoutGrid,
                        NoteKind::Pdf => Icon::FileText,
                        NoteKind::Image => Icon::Image,
                        NoteKind::Csv => Icon::Table2,
                    })
                    .tags(note.tags.iter().map(|&t| sample::TAGS[t]))
                    .selected(on)
                    .menu(self.file_menu.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(Node::Note(n));
                        cx.notify();
                    }))
            }
        }
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let sp = th.space(layout);
        let p = &th.tokens.palette;
        let screen = nav::current(cx);
        let (sort_icon, sort_name) = SORTS[self.sort];
        let label = |text: &'static str| {
            th.text(
                div(),
                &TextStyle { upper: true, tracking: px(1.), ..TextStyle::new(Family::Mono, th.tokens.text.micro, gpui::FontWeight::SEMIBOLD, p.muted) },
            )
            .child(text)
        };

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .pl(sp.md)
            .pr(sp.sm)
            .py(sp.xs)
            .child(label("Explorer"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(
                        IconButton::new("shell.sidebar.sort", sort_icon, format!("Sort: {sort_name}"))
                            .size(Size::Xs)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sort = (this.sort + 1) % SORTS.len();
                                cx.notify();
                            })),
                    )
                    .child(self.new_menu.clone().dropdown(
                        IconButton::new("shell.sidebar.new", Icon::Plus, "New").variant(Variant::Ghost).size(Size::Xs).button(),
                        window,
                        cx,
                    )),
            );

        let list = uniform_list(
            "shell.sidebar.tree",
            self.rows.len(),
            cx.processor(|this, range: Range<usize>, _, cx| range.map(|i| this.row(i, cx)).collect::<Vec<_>>()),
        )
        .size_full();
        let tree = self.new_menu.clone().context(div().id("shell.sidebar.tree-area")).flex_1().min_h_0().px(sp.xs).pb(sp.sm).child(list);

        let tags_header = div()
            .flex()
            .items_center()
            .justify_between()
            .pl(sp.xs)
            .pr(sp.sm)
            .py(sp.xs)
            .when(!self.tags_open, |e| e.border_t_1().border_color(p.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp.xs)
                    .child(
                        IconButton::new("shell.sidebar.tags.toggle", if self.tags_open { Icon::ChevronDown } else { Icon::ChevronRight }, "Tags")
                            .size(Size::Xs)
                            .expanded(self.tags_open)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tags_open = !this.tags_open;
                                cx.notify();
                            })),
                    )
                    .child(label("Tags")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp.xs)
                    .child(div().text_size(th.tokens.text.caption).text_color(p.muted).child(format!("{}", self.tag_ids.len())))
                    .child(IconButton::new("shell.sidebar.tags.add", Icon::Plus, "Add tag").size(Size::Xs)),
            );

        let mut tags = div().flex().flex_col().flex_none();
        if self.tags_open {
            let me = cx.entity();
            tags = tags
                .child(ResizeHandle::new("shell.sidebar.tags.resize", "Resize tags", move |d, _, cx| {
                    me.update(cx, |this, cx| {
                        this.tags_height = (this.tags_height - d).clamp(TAGS_MIN, TAGS_MAX);
                        cx.notify();
                    })
                }).vertical())
                .child(tags_header);
            let mut list = scroll_area("shell.sidebar.tags.list").h(self.tags_height).px(sp.xs).pb(sp.sm);
            for t in 0..self.tag_ids.len() {
                let on = self.active_tags.contains(&t);
                list = list.child(
                    ListRow::new(self.tag_ids[t].clone(), self.tag_labels[t].clone())
                        .selected(on)
                        .trailing(div().text_size(th.tokens.text.micro).text_color(p.muted).child(self.tag_counts[t].clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.active_tags.remove(&t) {
                                this.active_tags.insert(t);
                            }
                            cx.notify();
                        })),
                );
            }
            tags = tags.child(list);
        } else {
            tags = tags.child(tags_header);
        }

        let nav_row = |id: &'static str, text: &'static str, icon: Icon, to: Screen| {
            ListRow::new(id, text).icon(icon).selected(screen == to).on_click(move |_, _, cx| nav::go(to, cx))
        };
        let footer = div()
            .flex()
            .flex_col()
            .flex_none()
            .border_t_1()
            .border_color(p.border)
            .p(sp.xs)
            .child(nav_row("shell.sidebar.nav.home", "Home", Icon::House, Screen::Home))
            .child(nav_row("shell.sidebar.nav.library", "Library", Icon::BookOpen, Screen::Library))
            .child(nav_row("shell.sidebar.nav.settings", "Settings", Icon::Settings, Screen::Settings));

        div()
            .id("shell.sidebar")
            .size_full()
            .flex()
            .flex_col()
            .bg(p.surface)
            .child(div().flex_none().h(bar_height(&th, layout)))
            .child(div().px(sp.sm).pb(sp.sm).child(SearchField::new("shell.sidebar.search", "Search your library...").placeholder("Search your library...")))
            .child(header)
            .child(tree)
            .child(tags)
            .child(footer)
    }
}
