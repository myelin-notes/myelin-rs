//! The gpui-free half of the tab strip: one pane's tabs and which of them shows.

use std::sync::atomic::{AtomicU64, Ordering};

/// Unique across panes, since a tab moves between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabId(pub u64);

static NEXT: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct Tab {
    pub key: TabId,
    /// The file it shows.
    pub id: String,
    pub title: String,
    /// Whether the library has shown the file, so that its absence means it was removed.
    pub listed: bool,
}

/// A tab taken away by a delete that can still be undone.
struct Removed {
    /// Where it was when it went, so the last to go is the first to come back.
    at: usize,
    tab: Tab,
    active: bool,
}

#[derive(Default)]
pub struct Tabs {
    list: Vec<Tab>,
    /// `None` shows the home page, whatever tabs there are.
    active: Option<TabId>,
    removed: Vec<Removed>,
}

/// What the library knows of a file.
pub enum Listing {
    Shown(String),
    /// Deleted, but not yet for good.
    Hidden,
    Absent,
}

impl Tabs {
    pub fn list(&self) -> &[Tab] {
        &self.list
    }

    pub fn active(&self) -> Option<&Tab> {
        let key = self.active?;
        self.list.iter().find(|t| t.key == key)
    }

    pub fn index(&self, key: TabId) -> Option<usize> {
        self.list.iter().position(|t| t.key == key)
    }

    /// Activates the file's tab, or opens one after the active tab. The library may not have its `title` yet. `single` shows one file at a time: the tabs it replaces are returned.
    pub fn open(&mut self, id: &str, title: Option<String>, single: bool) -> Vec<Tab> {
        if let Some(tab) = self.list.iter_mut().find(|t| t.id == id) {
            if let Some(title) = title {
                (tab.title, tab.listed) = (title, true);
            }
            self.active = Some(tab.key);
            return Vec::new();
        }
        let key = TabId(NEXT.fetch_add(1, Ordering::Relaxed));
        let active = self.active.and_then(|k| self.index(k));
        let replaced = match single {
            true => std::mem::take(&mut self.list),
            false => Vec::new(),
        };
        let at = active.map_or(self.list.len(), |i| (i + 1).min(self.list.len()));
        self.list.insert(
            at,
            Tab {
                key,
                id: id.to_owned(),
                listed: title.is_some(),
                title: title.unwrap_or_else(|| id.to_owned()),
            },
        );
        self.active = Some(key);
        replaced
    }

    /// Takes in a tab from another pane, and shows it.
    pub fn insert(&mut self, tab: Tab, at: usize) {
        self.active = Some(tab.key);
        self.list.insert(at.min(self.list.len()), tab);
    }

    /// Keeps a closed pane's deleted tabs, so an undo still has somewhere to put them.
    pub fn inherit(&mut self, from: Tabs) {
        self.removed.extend(from.removed);
    }

    pub fn activate(&mut self, key: TabId) -> bool {
        let found = self.index(key).is_some();
        if found {
            self.active = Some(key);
        }
        found
    }

    pub fn show_home(&mut self) {
        self.active = None;
    }

    /// Closing the active tab activates the one that takes its place, or else the last.
    pub fn close(&mut self, key: TabId) -> Option<Tab> {
        let at = self.index(key)?;
        let tab = self.list.remove(at);
        if self.active == Some(key) {
            let next = at.min(self.list.len().saturating_sub(1));
            self.active = self.list.get(next).map(|t| t.key);
        }
        Some(tab)
    }

    /// Moves a tab to the gap before the tab now at `slot`, or to the end.
    pub fn reorder(&mut self, key: TabId, slot: usize) -> bool {
        let Some(from) = self.index(key) else {
            return false;
        };
        let slot = slot.min(self.list.len());
        if slot == from || slot == from + 1 {
            return false;
        }
        let tab = self.list.remove(from);
        self.list
            .insert(if slot > from { slot - 1 } else { slot }, tab);
        true
    }

    pub fn clear(&mut self) {
        self.list.clear();
        self.removed.clear();
        self.active = None;
    }

    /// Follows the library: renames tabs, takes away those whose file was deleted, and puts back those whose delete was undone.
    /// Returns the tabs taken away, and whether anything changed.
    pub fn follow(&mut self, look: impl Fn(&str) -> Listing) -> (Vec<Tab>, bool) {
        let mut changed = false;
        let mut gone = Vec::new();
        for tab in &mut self.list {
            match look(&tab.id) {
                Listing::Shown(title) => {
                    tab.listed = true;
                    changed |= tab.title != title;
                    tab.title = title;
                }
                Listing::Hidden if tab.listed => gone.push((tab.key, true)),
                Listing::Absent if tab.listed => gone.push((tab.key, false)),
                _ => {}
            }
        }
        // An undone delete only takes the screen back if nothing else has it.
        let mut back = None;
        let mut waiting = Vec::new();
        while let Some(r) = self.removed.pop() {
            match look(&r.tab.id) {
                Listing::Shown(_) if self.list.iter().all(|t| t.id != r.tab.id) => {
                    if r.active {
                        back = Some(r.tab.key);
                    }
                    self.list.insert(r.at.min(self.list.len()), r.tab);
                    changed = true;
                }
                Listing::Hidden => waiting.push(r),
                _ => {}
            }
        }
        waiting.reverse();
        self.removed = waiting;
        if self.active.is_none() {
            self.active = back;
        }
        let was_active = self.active;
        let taken: Vec<Tab> = gone
            .into_iter()
            .filter_map(|(key, undoable)| {
                let at = self.index(key)?;
                let tab = self.close(key)?;
                if undoable {
                    self.removed.push(Removed {
                        at,
                        active: was_active == Some(key),
                        tab: tab.clone(),
                    });
                }
                Some(tab)
            })
            .collect();
        changed |= !taken.is_empty();
        (taken, changed)
    }
}

/// The gap a drop at `x` falls into: beside whichever tab's centre is nearest. `tabs` holds each tab's left and right edge.
pub fn drop_slot(x: f32, tabs: &[(f32, f32)]) -> usize {
    let centre = |&(l, r): &(f32, f32)| (l + r) / 2.;
    tabs.iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (x - centre(a)).abs().total_cmp(&(x - centre(b)).abs()))
        .map_or(0, |(i, t)| if x < centre(t) { i } else { i + 1 })
}
