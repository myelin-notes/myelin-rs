use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Arc,
};

use editor::blocks::flag::FlagType;
use gpui::Global;
use myelin_core::repository::{
    NoteFlag,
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
            let Some(slot) = library.slot(&flag.canvas) else {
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
            // As `flag::resolve` does.
            let kind = types.iter().position(|t| t.id == flag.type_id).unwrap_or(0);
            let Some(count) = counts.get_mut(kind) else {
                continue;
            };
            *count += 1;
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
