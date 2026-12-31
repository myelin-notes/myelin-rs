use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Arc,
};

use editor::blocks::flag::{self, FlagType};
use gpui::Global;
use myelin_core::repository::{
    FlagRef, NoteFlag,
    library::{Library, Slot, SortMode},
};

/// Kept for the whole app, since opening a flag closes the page.
#[derive(Clone)]
pub struct FlagsFilter {
    pub query: String,
    /// Empty shows every type.
    pub types: Vec<String>,
    pub sort: SortMode,
}

impl Default for FlagsFilter {
    fn default() -> Self {
        Self {
            query: String::new(),
            types: Vec::new(),
            sort: SortMode::NameAsc,
        }
    }
}

impl Global for FlagsFilter {}

impl FlagsFilter {
    /// The picked types that still exist; an id left over from a deleted one would hide every flag.
    pub fn active<'a>(&'a self, types: &'a [FlagType]) -> impl Iterator<Item = &'a str> {
        let exists = |id: &&str| types.iter().any(|t| t.id == *id);
        self.types.iter().map(String::as_str).filter(exists)
    }

    pub fn toggle_type(&mut self, id: &str, types: &[FlagType]) {
        let mut active: Vec<String> = self.active(types).map(str::to_owned).collect();
        match active.iter().position(|a| a == id) {
            Some(at) => drop(active.remove(at)),
            None => active.push(id.to_owned()),
        }
        self.types = active;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// A folder or a note.
    Group {
        slot: Slot,
        depth: u16,
        open: bool,
        /// All that is under it, as a range of `FlagTree::visible`.
        flags: Range<usize>,
    },
    /// Its place in `FlagTree::visible`.
    Flag { at: usize, depth: u16 },
}

/// Flags nested under their notes and folders, in the sidebar's order.
#[derive(Default)]
pub struct FlagTree {
    pub rows: Vec<Row>,
    /// Indices of the flags that pass the filter in the order shown, with those in closed groups.
    pub visible: Vec<usize>,
    /// Flags of each type that match the query, whichever types are picked.
    pub counts: Vec<usize>,
}

struct Walk<'a> {
    library: &'a Library,
    sort: SortMode,
    closed: &'a HashSet<Arc<str>>,
    by_note: HashMap<Slot, Vec<usize>>,
    /// The notes with flags, and the folders they are in.
    wanted: HashSet<Slot>,
    out: FlagTree,
}

impl Walk<'_> {
    fn under(&mut self, parent: Option<Slot>, depth: u16) {
        let mut slots = Vec::new();
        self.library.children(parent, self.sort, &mut slots);
        slots.retain(|s| self.wanted.contains(s));
        for slot in slots {
            let Some((id, _)) = self.library.handles(slot) else {
                continue;
            };
            let open = !self.closed.contains(id);
            let (row, from) = (self.out.rows.len(), self.out.visible.len());
            self.out.rows.push(Row::Group {
                slot,
                depth,
                open,
                flags: from..from,
            });
            match self.by_note.remove(&slot) {
                Some(own) => {
                    let rows = (from..from + own.len()).map(|at| Row::Flag {
                        at,
                        depth: depth + 1,
                    });
                    self.out.rows.extend(rows);
                    self.out.visible.extend(own);
                }
                None => self.under(Some(slot), depth + 1),
            }
            if !open {
                self.out.rows.truncate(row + 1);
            }
            if let Row::Group { flags, .. } = &mut self.out.rows[row] {
                flags.end = self.out.visible.len();
            }
        }
    }
}

impl FlagTree {
    pub fn new(
        flags: &[NoteFlag],
        types: &[FlagType],
        library: &Library,
        filter: &FlagsFilter,
        closed: &HashSet<Arc<str>>,
    ) -> Self {
        let query = filter.query.trim().to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&query);
        let active: Vec<&str> = filter.active(types).collect();
        let mut counts = vec![0; types.len()];
        let mut by_note: HashMap<Slot, Vec<usize>> = HashMap::new();
        let mut wanted = HashSet::new();
        // Each note's folders, and whether its own name or one of theirs matches.
        let mut notes: HashMap<Slot, (Vec<Slot>, bool)> = HashMap::new();
        for (i, flag) in flags.iter().enumerate() {
            let Some(slot) = library.slot(&flag.at.canvas) else {
                continue;
            };
            let (folders, named) = notes.entry(slot).or_insert_with(|| {
                let folders = library.folder_chain(slot);
                let named = [slot]
                    .iter()
                    .chain(&folders)
                    .any(|&s| library.get(s).is_some_and(|i| has(i.name)));
                (folders, named)
            });
            if !*named && !has(&flag.label) {
                continue;
            }
            let Some(kind) = flag::index_of(types, &flag.type_id) else {
                continue;
            };
            counts[kind] += 1;
            if !active.is_empty() && !active.contains(&types[kind].id.as_str()) {
                continue;
            }
            wanted.insert(slot);
            wanted.extend(folders.iter().copied());
            by_note.entry(slot).or_default().push(i);
        }
        let mut walk = Walk {
            library,
            sort: filter.sort,
            closed,
            by_note,
            wanted,
            out: Self {
                counts,
                ..Default::default()
            },
        };
        walk.under(None, 0);
        walk.out
    }

    /// Flags matching the query, whichever types are picked.
    pub fn matched(&self) -> usize {
        self.counts.iter().sum()
    }
}

/// The flags read so far, and which are shown and selected. No gpui views here.
#[derive(Default)]
pub struct FlagList {
    flags: Vec<NoteFlag>,
    types: Vec<FlagType>,
    tree: FlagTree,
    closed: HashSet<Arc<str>>,
    /// Kept while the filter hides them.
    selected: HashSet<FlagRef>,
    /// Something `tree` is made from changed.
    stale: bool,
}

impl FlagList {
    pub fn types(&self) -> &[FlagType] {
        &self.types
    }

    pub fn tree(&self) -> &FlagTree {
        &self.tree
    }

    pub fn flags(&self) -> &[NoteFlag] {
        &self.flags
    }

    pub fn get(&self, at: &FlagRef) -> Option<&NoteFlag> {
        self.flags.iter().find(|f| f.at == *at)
    }

    pub fn type_of(&self, at: &FlagRef) -> Option<&FlagType> {
        flag::resolve(&self.types, &self.get(at)?.type_id)
    }

    /// Replaces the flags of the notes that `reread` picks.
    pub fn replace(&mut self, reread: impl Fn(&str) -> bool, with: Vec<NoteFlag>) {
        self.flags.retain(|f| !reread(&f.at.canvas));
        self.flags.extend(with);
        self.stale = true;
    }

    pub fn set_types(&mut self, types: Vec<FlagType>) {
        if types != self.types {
            self.types = types;
            self.stale = true;
        }
    }

    pub fn rename(&mut self, flags: &[FlagRef], label: &str) {
        for flag in self.flags.iter_mut().filter(|f| flags.contains(&f.at)) {
            flag.label = label.to_owned();
        }
        self.stale = true;
    }

    /// The library or the filter changed.
    pub fn invalidate(&mut self) {
        self.stale = true;
    }

    /// Brings the tree up to date, and says whether it had to.
    pub fn refresh(&mut self, library: Option<&Library>, filter: &FlagsFilter) -> bool {
        if !std::mem::take(&mut self.stale) {
            return false;
        }
        self.tree = library.map_or_else(FlagTree::default, |library| {
            FlagTree::new(&self.flags, &self.types, library, filter, &self.closed)
        });
        true
    }

    pub fn toggle_closed(&mut self, id: &Arc<str>) {
        if !self.closed.remove(id) {
            self.closed.insert(id.clone());
        }
        self.stale = true;
    }

    /// Every flag the filter shows, as a range of `FlagTree::visible`.
    pub fn all(&self) -> Range<usize> {
        0..self.tree.visible.len()
    }

    pub fn shown(&self, range: Range<usize>) -> impl Iterator<Item = &NoteFlag> {
        self.tree.visible[range].iter().map(|&i| &self.flags[i])
    }

    pub fn is_selected(&self, at: &FlagRef) -> bool {
        self.selected.contains(at)
    }

    pub fn selected_in(&self, range: Range<usize>) -> usize {
        self.shown(range)
            .filter(|f| self.is_selected(&f.at))
            .count()
    }

    /// Only what the filter shows, so a flag it hides is never edited.
    pub fn selection(&self) -> Vec<FlagRef> {
        let shown = self.shown(self.all());
        let selected = shown.filter(|f| self.is_selected(&f.at));
        selected.map(|f| f.at.clone()).collect()
    }

    pub fn select(&mut self, flags: impl IntoIterator<Item = FlagRef>, on: bool) {
        for flag in flags {
            if on {
                self.selected.insert(flag);
            } else {
                self.selected.remove(&flag);
            }
        }
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    /// Selects all of a group, or of the list without one, or none if all of it already is.
    pub fn toggle_all(&mut self, group: Option<Slot>) {
        let range = match group {
            None => Some(self.all()),
            Some(wanted) => self.tree.rows.iter().find_map(|r| match r {
                Row::Group { slot, flags, .. } if *slot == wanted => Some(flags.clone()),
                _ => None,
            }),
        };
        let Some(range) = range else { return };
        let on = self.selected_in(range.clone()) < range.len();
        let flags: Vec<_> = self.shown(range).map(|f| f.at.clone()).collect();
        self.select(flags, on);
    }
}
