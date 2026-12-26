//! The library flattened into the rows on screen, and which of them are selected. No gpui views here.

use std::{collections::HashSet, ops::Range, sync::Arc};

use myelin_core::repository::{
    NodeKind,
    library::{Library, Row, Slot, SortMode},
};
use ui::icons;

/// Open folders by node id, app-wide so they outlast the panel showing them.
#[derive(Default)]
pub struct ExpandedFolders(pub HashSet<Arc<str>>);

impl gpui::Global for ExpandedFolders {}

pub struct TreeRow {
    pub id: Arc<str>,
    pub name: Arc<str>,
    pub depth: u16,
    pub folder: bool,
    pub expanded: bool,
    /// Files directly inside a folder.
    pub files: u32,
    pub color: Option<[u8; 3]>,
    pub glyph: &'static str,
    /// Never selected, renamed or deleted.
    pub templates_root: bool,
}

#[derive(Clone, Copy)]
pub struct Filter<'a> {
    pub query: &'a str,
    pub tags: &'a [String],
    /// Result folders start open; these were closed.
    pub collapsed: &'a HashSet<Arc<str>>,
}

impl Filter<'_> {
    pub fn active(&self) -> bool {
        !self.query.trim().is_empty() || !self.tags.is_empty()
    }
}

/// Selection is by node id, since the library reuses slots and is rebuilt when the repository reopens.
#[derive(Default)]
pub struct Tree {
    rows: Vec<TreeRow>,
    walk: Vec<Row>,
    selected: HashSet<Arc<str>>,
    /// Where a Shift range starts.
    anchor: Option<Arc<str>>,
    /// The keyboard's row.
    cursor: Option<Arc<str>>,
    cursor_at: usize,
}

/// Stands in for the templates folder until something creates it.
pub const TEMPLATES_PLACEHOLDER: &str = "templates-placeholder";

pub(crate) fn glyph(file_type: Option<&str>) -> &'static str {
    match file_type.unwrap_or_default() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "svg" | "bmp" => icons::PICTURE,
        "mp4" | "mov" | "m4v" | "webm" | "avi" | "mkv" => icons::FILM,
        "csv" => icons::TABLE,
        _ => icons::PAGE,
    }
}

fn placeholder() -> TreeRow {
    TreeRow {
        id: TEMPLATES_PLACEHOLDER.into(),
        name: "".into(),
        depth: 0,
        folder: true,
        expanded: false,
        files: 0,
        color: None,
        glyph: icons::TEMPLATE,
        templates_root: true,
    }
}

fn row(library: &Library, slot: Slot, depth: u16, expanded: bool) -> Option<TreeRow> {
    let item = library.get(slot)?;
    let (id, name) = library.handles(slot)?;
    let folder = item.kind == NodeKind::Folder;
    Some(TreeRow {
        id: id.clone(),
        name: name.clone(),
        depth,
        folder,
        expanded,
        files: item.file_count,
        color: item.color.and_then(ui::color_picker::parse_hex),
        glyph: match (folder, item.is_templates_root) {
            (_, true) => icons::TEMPLATE,
            (true, false) => icons::FOLDER,
            _ => glyph(item.file_type),
        },
        templates_root: item.is_templates_root,
    })
}

impl Tree {
    pub fn rows(&self) -> &[TreeRow] {
        &self.rows
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn rebuild(
        &mut self,
        library: &Library,
        sort: SortMode,
        expanded: &HashSet<Arc<str>>,
        filter: Filter,
    ) {
        let slots = |ids: &HashSet<Arc<str>>| -> HashSet<_> {
            ids.iter().filter_map(|id| library.slot(id)).collect()
        };
        if filter.active() {
            let collapsed = slots(filter.collapsed);
            library.filtered_rows(filter.query, filter.tags, &collapsed, sort, &mut self.walk);
        } else {
            library.rows(&slots(expanded), sort, &mut self.walk);
        }
        self.rows.clear();
        if !filter.active() && library.templates_root().is_none() {
            self.rows.push(placeholder());
        }
        self.rows.extend(
            self.walk
                .iter()
                .filter_map(|r| row(library, r.slot, r.depth, r.expanded)),
        );
        self.follow_cursor();
    }

    /// The phone and tablet list: one folder's contents, or a flat list of what the search and tags find.
    pub fn browse(
        &mut self,
        library: &Library,
        folder: Option<Slot>,
        sort: SortMode,
        filter: Filter,
    ) {
        let slots = match filter.active() {
            true => library.flat(filter.query, filter.tags, folder, sort),
            false => {
                let mut slots = Vec::new();
                library.children(folder, sort, &mut slots);
                slots
            }
        };
        self.rows.clear();
        let root = folder.is_none() && !filter.active();
        if root && !slots.is_empty() && library.templates_root().is_none() {
            self.rows.push(placeholder());
        }
        self.rows.extend(
            slots
                .into_iter()
                .filter_map(|slot| row(library, slot, 0, false)),
        );
        self.follow_cursor();
    }

    // A cursor whose row went away stays where it was on screen.
    fn follow_cursor(&mut self) {
        if let Some(id) = &self.cursor {
            match self.index_of(id) {
                Some(at) => self.cursor_at = at,
                None => {
                    self.cursor_at = self.cursor_at.min(self.rows.len().saturating_sub(1));
                    self.cursor = self.rows.get(self.cursor_at).map(|r| r.id.clone());
                }
            }
        }
    }

    /// Puts the keyboard's row there and leaves the selection alone, as a right-click does.
    pub fn focus_row(&mut self, at: usize) {
        self.set_cursor(at);
    }

    /// The nodes an action on row `id` is for: the selection when the row is part of it.
    pub fn targets(&self, id: &str) -> Vec<Arc<str>> {
        let selection = self.selection();
        match self.is_selected(id) {
            true => selection,
            false => vec![id.into()],
        }
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.rows.iter().position(|r| &*r.id == id)
    }

    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }

    pub fn cursor_index(&self) -> Option<usize> {
        self.cursor.as_ref().map(|_| self.cursor_at)
    }

    pub fn is_selected(&self, id: &str) -> bool {
        self.selected.contains(id)
    }

    pub fn parent_of(&self, at: usize) -> Option<usize> {
        let depth = self.rows.get(at)?.depth;
        self.rows[..at].iter().rposition(|r| r.depth < depth)
    }

    fn set_cursor(&mut self, at: usize) {
        self.cursor = self.rows.get(at).map(|r| r.id.clone());
        self.cursor_at = at;
    }

    fn select_range(&mut self, from: usize, to: usize) {
        let range = from.min(to)..=from.max(to);
        let ids = self.rows[range].iter().filter(|r| !r.templates_root);
        self.selected.extend(ids.map(|r| r.id.clone()));
    }

    /// A click with the usual modifiers. True when a modifier only changed the selection, so the row's own action is skipped.
    pub fn click(&mut self, at: usize, toggle: bool, range: bool) -> bool {
        let Some(row) = self.rows.get(at) else {
            return true;
        };
        let (id, templates) = (row.id.clone(), row.templates_root);
        self.set_cursor(at);
        if templates {
            return false;
        }
        if range {
            let from = self.anchor.as_ref().and_then(|a| self.index_of(a));
            if !toggle {
                self.selected.clear();
            }
            self.select_range(from.unwrap_or(at), at);
            if from.is_none() {
                self.anchor = Some(id);
            }
            return true;
        }
        self.anchor = Some(id.clone());
        if toggle {
            if !self.selected.remove(&id) {
                self.selected.insert(id);
            }
            return true;
        }
        self.selected.clear();
        self.selected.insert(id);
        false
    }

    /// Moves the keyboard's row there, selecting it alone or, when extending, everything from the anchor to it.
    pub fn move_to(&mut self, at: usize, extend: bool) {
        if at >= self.rows.len() {
            return;
        }
        if extend {
            let from = self
                .anchor
                .as_ref()
                .or(self.cursor.as_ref())
                .and_then(|a| self.index_of(a))
                .unwrap_or(at);
            self.anchor = Some(self.rows[from].id.clone());
            self.selected.clear();
            self.select_range(from, at);
            self.set_cursor(at);
        } else {
            self.click(at, false, false);
        }
    }

    /// The selected rows on screen, without any inside a selected folder, which would be acted on twice.
    pub fn selection(&self) -> Vec<Arc<str>> {
        let mut inside = u16::MAX;
        let mut ids = Vec::new();
        for row in &self.rows {
            if row.depth > inside {
                continue;
            }
            inside = u16::MAX;
            if self.selected.contains(&row.id) {
                ids.push(row.id.clone());
                inside = row.depth;
            }
        }
        ids
    }
}

/// Byte ranges of `name` that hold any of the lowercased `terms`, ignoring case, merged and in order.
pub fn match_ranges(name: &str, terms: &[String]) -> Vec<Range<usize>> {
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let mut found: Vec<Range<usize>> = Vec::new();
    for (start, _) in name.char_indices() {
        for term in terms.iter().filter(|t| !t.is_empty()) {
            let mut rest = name[start..].chars();
            let mut len = 0;
            let hit = term.chars().all(|want| {
                rest.next().is_some_and(|c| {
                    len += c.len_utf8();
                    lower(c) == want
                })
            });
            if !hit {
                continue;
            }
            match found.last_mut() {
                Some(last) if start <= last.end => last.end = last.end.max(start + len),
                _ => found.push(start..start + len),
            }
        }
    }
    found
}
