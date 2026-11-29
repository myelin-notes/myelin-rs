use super::{TEMPLATES, model::Sort};
use crate::{dialogs, nav, sample};
use ui::{Icon, Item, Menu};

const COLORS: &[&str] = &["Amber", "Red", "Orange", "Green", "Teal", "Blue", "Violet", "Pink"];

pub fn create(in_templates: bool) -> Menu {
    if in_templates {
        return Menu::new("library.create")
            .item(Item::new("new-template", "New template").icon(Icon::Plus))
            .item(Item::new("import-template", "Import template").icon(Icon::Import));
    }
    Menu::new("library.create")
        .item(Item::new("canvas", "New Canvas").icon(Icon::LayoutGrid))
        .item(Item::new("from-template", "From template").icon(Icon::LayoutTemplate).submenu(|m| {
            let mut m = m.item(Item::new("blank", "Blank canvas")).separator();
            for t in TEMPLATES {
                m = m.item(Item::new(t.to_ascii_lowercase().replace(' ', "-"), *t));
            }
            m
        }))
        .item(Item::new("folder", "New Folder").icon(Icon::FolderPlus))
        .item(Item::new("import", "Import").icon(Icon::Import).on_select(|w, cx| dialogs::import_picker(w, cx)))
}

pub fn templates() -> Menu {
    Menu::new("library.menu.templates")
        .item(Item::new("new-template", "New template").icon(Icon::Plus))
        .item(Item::new("import-template", "Import template").icon(Icon::Import))
}

pub fn note(i: usize) -> Menu {
    let n = &sample::library().notes[i];
    let (name, tags) = (n.name.clone(), n.tags);
    Menu::new("library.menu.note")
        .item(Item::new("rename", "Rename").icon(Icon::Pencil))
        .item(Item::new("move", "Move to…").icon(Icon::FolderInput).on_select(|w, cx| dialogs::move_item(None, w, cx)))
        .item(Item::new("tags", "Manage Tags").icon(Icon::Tag).on_select(move |w, cx| dialogs::manage_tags(&name, tags, w, cx)))
        .item(Item::new("save-template", "Save as template").icon(Icon::LayoutTemplate))
        .item(Item::new("history", "Version History").icon(Icon::History).on_select(|w, cx| editor::chrome::version_history::open(w, cx)))
        .separator()
        .item(Item::new("remove", "Remove").icon(Icon::Trash2).destructive())
}

pub fn folder(i: usize) -> Menu {
    let f = &sample::library().folders[i];
    let name = f.name;
    let current = f.color.unwrap_or(0) as usize;
    Menu::new("library.menu.folder")
        .item(Item::new("rename", "Rename").icon(Icon::Pencil))
        .item(Item::new("move", "Move to…").icon(Icon::FolderInput).on_select(move |w, cx| dialogs::move_item(Some(i), w, cx)))
        .item(Item::new("tags", "Manage Tags").icon(Icon::Tag).on_select(move |w, cx| dialogs::manage_tags(name, &[], w, cx)))
        .item(Item::new("color", "Color").icon(Icon::Palette).submenu(|m| {
            COLORS.iter().enumerate().fold(m, |m, (c, label)| m.item(Item::new(label.to_ascii_lowercase(), *label).radio(c == current)))
        }))
        .item(Item::new("settings", "Folder settings…").icon(Icon::Settings2).on_select(|w, cx| dialogs::folder_settings(w, cx)))
        .separator()
        .item(Item::new("remove", "Remove").icon(Icon::Trash2).destructive())
}

pub fn sort_icon(s: Sort) -> Icon {
    match s {
        Sort::NameAsc => Icon::ArrowDownAZ,
        Sort::NameDesc => Icon::ArrowDownZA,
        Sort::Modified => Icon::Clock,
        Sort::Created => Icon::CalendarPlus,
    }
}

pub fn sort_label(s: Sort) -> &'static str {
    match s {
        Sort::NameAsc => "Sort: Name (A-Z)",
        Sort::NameDesc => "Sort: Name (Z-A)",
        Sort::Modified => "Sort: Recently modified",
        Sort::Created => "Sort: Recently created",
    }
}

pub fn open_note(cx: &mut gpui::App) {
    nav::go(nav::Screen::Canvas, cx);
}
