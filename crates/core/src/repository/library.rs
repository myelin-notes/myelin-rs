//! What the library UI draws from, so no frame has to take the repository lock.

use std::{
    cmp::{Ordering, Reverse},
    collections::{HashMap, HashSet},
    iter::Peekable,
    str::Chars,
    sync::Arc,
};

use super::manifest::{Manifest, Node, NodeKind};

/// Stable for as long as the node stays in this `Library`; reused after it is removed.
pub type Slot = u32;

const NONE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortMode {
    #[default]
    NameAsc,
    NameDesc,
    Modified,
    Created,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub slot: Slot,
    pub depth: u16,
    pub expanded: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Item<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub kind: NodeKind,
    pub file_type: Option<&'a str>,
    pub parent: Option<Slot>,
    pub color: Option<&'a str>,
    pub created_at: u64,
    pub modified_at: u64,
    pub is_templates_root: bool,
    pub is_template: bool,
    /// Files directly inside a folder.
    pub file_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagEntry {
    pub tag: String,
    /// Nodes holding the tag or one of its children.
    pub count: u32,
    pub depth: u16,
}

impl TagEntry {
    pub fn label(&self) -> &str {
        match self.tag.rsplit_once('/') {
            Some((_, leaf)) if self.depth > 0 => leaf,
            _ => &self.tag,
        }
    }
}

pub fn is_templates_root(n: &Node) -> bool {
    n.kind == NodeKind::Folder
        && n.system("kind").and_then(serde_json::Value::as_str) == Some("templates-root")
}

/// Whether `stored` is `query` or one of its children.
pub fn tag_matches(stored: &str, query: &str) -> bool {
    stored
        .strip_prefix(query)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

pub fn normalize_tag(raw: &str) -> String {
    let parts: Vec<&str> = raw
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    parts.join("/")
}

/// `a/b/c` yields `a`, `a/b`, `a/b/c`.
pub fn tag_ancestors(tag: &str) -> impl Iterator<Item = &str> {
    tag.match_indices('/').map(|(i, _)| &tag[..i]).chain([tag])
}

// ponytail: digit runs compare as numbers and case only breaks ties, like `Intl.Collator`, but there
// is no accent folding or locale order (é sorts after z); use `icu_collator` if names need it.
pub fn compare_names(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    let mut tie = Ordering::Equal;
    loop {
        let (c, d) = match (x.peek(), y.peek()) {
            (None, None) => return tie,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(&c), Some(&d)) => (c, d),
        };
        if c.is_ascii_digit() && d.is_ascii_digit() {
            let (zx, zy) = (zeros(&mut x), zeros(&mut y));
            let mut first = Ordering::Equal;
            loop {
                let c = x.next_if(char::is_ascii_digit);
                let d = y.next_if(char::is_ascii_digit);
                match (c, d) {
                    (Some(c), Some(d)) => first = first.then(c.cmp(&d)),
                    (Some(_), None) => return Ordering::Greater,
                    (None, Some(_)) => return Ordering::Less,
                    (None, None) => break,
                }
            }
            if first != Ordering::Equal {
                return first;
            }
            tie = tie.then(zx.cmp(&zy));
        } else {
            x.next();
            y.next();
            let key = |c: char| {
                let class = match c {
                    c if c.is_whitespace() => 0,
                    c if c.is_numeric() => 2,
                    c if c.is_alphabetic() => 3,
                    _ => 1,
                };
                (class, c.to_lowercase().next())
            };
            match key(c).cmp(&key(d)) {
                Ordering::Equal => tie = tie.then(c.is_uppercase().cmp(&d.is_uppercase())),
                other => return other,
            }
        }
    }
}

fn zeros(it: &mut Peekable<Chars>) -> usize {
    let mut n = 0;
    while it.next_if_eq(&'0').is_some() {
        n += 1;
    }
    n
}

fn separator(c: char) -> bool {
    c.is_whitespace()
        || (c.is_ascii_punctuation() && !"$+<=>^`|~".contains(c))
        || matches!(c, '¡' | '§' | '«' | '¶' | '·' | '»' | '¿' | '‐'..='‧' | '‰'..='⁞' | '、'..='〃' | '〈'..='】')
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(separator).filter(|w| !w.is_empty())
}

struct Term {
    text: String,
    chars: Vec<char>,
    max_edits: usize,
}

impl Term {
    fn new(text: &str) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let max_edits = match chars.len() {
            0..4 => 0,
            n => ((n as f32 * 0.2).round() as usize).min(2),
        };
        Self {
            text: text.into(),
            chars,
            max_edits,
        }
    }

    /// 1 for exact, less for a prefix, less again for a near miss, 0 for no match.
    fn quality(&self, word: &str, row: &mut Vec<usize>) -> f32 {
        if word == self.text {
            return 1.0;
        }
        let prefix = word.starts_with(&self.text);
        if !prefix && self.max_edits == 0 {
            return 0.0;
        }
        let len = word.chars().count();
        if prefix {
            let extra = (len - self.chars.len()) as f32;
            return 0.9 * len as f32 / (len as f32 + 0.3 * extra);
        }
        if len.abs_diff(self.chars.len()) > self.max_edits {
            return 0.0;
        }
        row.clear();
        row.extend(0..=self.chars.len());
        for (i, w) in word.chars().enumerate() {
            let mut diagonal = row[0];
            row[0] = i + 1;
            let mut best = row[0];
            for (j, &t) in self.chars.iter().enumerate() {
                let next = (diagonal + usize::from(w != t))
                    .min(row[j] + 1)
                    .min(row[j + 1] + 1);
                diagonal = row[j + 1];
                row[j + 1] = next;
                best = best.min(next);
            }
            if best > self.max_edits {
                return 0.0;
            }
        }
        match row[self.chars.len()] {
            d if d <= self.max_edits => 0.65 * len as f32 / (len + d) as f32,
            _ => 0.0,
        }
    }
}

#[derive(Default)]
struct Entry {
    id: Arc<str>,
    name: Arc<str>,
    lower: Box<str>,
    color: Option<Box<str>>,
    tags: Box<[u32]>,
    /// Every entry naming this one as parent, in name order.
    children: Vec<Slot>,
    created_at: u64,
    modified_at: u64,
    /// As stored; `promoted` overrides it.
    parent: u32,
    file_type: u32,
    files: u32,
    /// Unset for a freed slot or a parent that is named but not (yet) known.
    present: bool,
    folder: bool,
    templates_root: bool,
    /// Present and not hidden, directly or through an ancestor.
    visible: bool,
    /// Shown at the root because its parent link is broken.
    promoted: bool,
}

#[derive(Default)]
pub struct Library {
    entries: Vec<Entry>,
    free: Vec<Slot>,
    by_id: HashMap<Arc<str>, Slot>,
    roots: Vec<Slot>,
    /// `roots` plus promoted entries, or empty when there are none.
    top: Vec<Slot>,
    /// Interned tags and file types; never shrinks.
    strings: Vec<Arc<str>>,
    string_ids: HashMap<Arc<str>, u32>,
    hidden: HashSet<Box<str>>,
}

impl Library {
    pub fn new(manifest: &Manifest) -> Self {
        let mut library = Self::default();
        for node in manifest.live() {
            library.upsert(node, false);
        }
        let mut lists: Vec<(u32, Vec<Slot>)> = std::iter::once(NONE)
            .chain(0..library.entries.len() as u32)
            .map(|p| (p, std::mem::take(library.list(p))))
            .collect();
        for (p, list) in &mut lists {
            list.sort_unstable_by(|&a, &b| library.compare(a, b));
            list.shrink_to_fit();
            *library.list(*p) = std::mem::take(list);
        }
        library.entries.shrink_to_fit();
        library.relink();
        library
    }

    /// Folds in changed and removed nodes. A node that became a system node is dropped.
    pub fn apply<'a>(
        &mut self,
        upserted: impl IntoIterator<Item = &'a Node>,
        removed: impl IntoIterator<Item = &'a str>,
    ) {
        for id in removed {
            self.remove(id);
        }
        for node in upserted {
            self.upsert(node, true);
        }
        self.relink();
    }

    /// Drops the nodes and their descendants from every query until `unhide` or their removal.
    pub fn hide<I: AsRef<str>>(&mut self, ids: &[I]) {
        self.hidden.extend(ids.iter().map(|i| i.as_ref().into()));
        self.relink();
    }

    pub fn unhide<I: AsRef<str>>(&mut self, ids: &[I]) {
        for id in ids {
            self.hidden.remove(id.as_ref());
        }
        self.relink();
    }

    /// Whether `move_many` would move `id` under `parent` (`None` is the root).
    pub fn can_move(&self, id: &str, parent: Option<&str>) -> bool {
        let Some(slot) = self.slot(id) else {
            return false;
        };
        let target = match parent {
            None => None,
            Some(p) => match self.slot(p).filter(|&p| self.entry(p).folder) {
                Some(p) => Some(p),
                None => return false,
            },
        };
        let mut above = std::iter::successors(target, |&s| self.parent_of(s));
        self.parent_of(slot) != target && !above.any(|s| s == slot)
    }

    /// Shows the nodes `can_move` allows under `parent` before the write lands. Returns what each
    /// one's parent was, to put it back if the write fails.
    pub fn reparent<I: AsRef<str>>(
        &mut self,
        ids: &[I],
        parent: Option<&str>,
    ) -> Vec<(Arc<str>, Option<Arc<str>>)> {
        // Decided against the tree as it was, as the write does.
        let slots: Vec<Slot> = ids
            .iter()
            .filter(|id| self.can_move(id.as_ref(), parent))
            .filter_map(|id| self.slot(id.as_ref()))
            .collect();
        let to = parent.and_then(|p| self.slot(p)).unwrap_or(NONE);
        let mut moved = Vec::with_capacity(slots.len());
        for slot in slots {
            let old = self.unlink(slot);
            let was = (old != NONE).then(|| self.entries[old as usize].id.clone());
            self.entries[slot as usize].parent = to;
            let mut list = std::mem::take(self.list(to));
            let at = list.partition_point(|&s| self.compare(s, slot).is_lt());
            list.insert(at, slot);
            *self.list(to) = list;
            self.release(old);
            moved.push((self.entries[slot as usize].id.clone(), was));
        }
        if !moved.is_empty() {
            self.relink();
        }
        moved
    }

    fn list(&mut self, parent: u32) -> &mut Vec<Slot> {
        match parent {
            NONE => &mut self.roots,
            p => &mut self.entries[p as usize].children,
        }
    }

    fn entry(&self, slot: Slot) -> &Entry {
        &self.entries[slot as usize]
    }

    fn group(&self, slot: Slot) -> u8 {
        let e = self.entry(slot);
        match (e.templates_root, e.folder) {
            (true, _) => 0,
            (false, true) => 1,
            (false, false) => 2,
        }
    }

    fn compare(&self, a: Slot, b: Slot) -> Ordering {
        let (x, y) = (self.entry(a), self.entry(b));
        self.group(a)
            .cmp(&self.group(b))
            .then_with(|| compare_names(&x.name, &y.name))
            .then_with(|| x.id.cmp(&y.id))
    }

    fn slot_for(&mut self, id: &str) -> Slot {
        if let Some(&slot) = self.by_id.get(id) {
            return slot;
        }
        let id: Arc<str> = id.into();
        let entry = Entry {
            id: id.clone(),
            parent: NONE,
            file_type: NONE,
            ..Entry::default()
        };
        let slot = match self.free.pop() {
            Some(slot) => {
                self.entries[slot as usize] = entry;
                slot
            }
            None => {
                self.entries.push(entry);
                self.entries.len() as u32 - 1
            }
        };
        self.by_id.insert(id, slot);
        slot
    }

    // Frees a slot nothing refers to any more.
    fn release(&mut self, slot: u32) {
        if slot == NONE {
            return;
        }
        let e = &mut self.entries[slot as usize];
        if !e.present && e.children.is_empty() && self.by_id.remove(&e.id).is_some() {
            e.id = Arc::default();
            self.free.push(slot);
        }
    }

    fn intern(&mut self, s: &str) -> u32 {
        if let Some(&i) = self.string_ids.get(s) {
            return i;
        }
        let s: Arc<str> = s.into();
        self.strings.push(s.clone());
        let i = self.strings.len() as u32 - 1;
        self.string_ids.insert(s, i);
        i
    }

    fn unlink(&mut self, slot: Slot) -> u32 {
        let parent = self.entry(slot).parent;
        let list = self.list(parent);
        if let Some(at) = list.iter().position(|&s| s == slot) {
            list.remove(at);
        }
        parent
    }

    fn remove(&mut self, id: &str) {
        // Or a note that sync later restores would never show again.
        self.hidden.remove(id);
        let Some(&slot) = self.by_id.get(id) else {
            return;
        };
        if !self.entry(slot).present {
            return;
        }
        let parent = self.unlink(slot);
        let e = &mut self.entries[slot as usize];
        *e = Entry {
            id: std::mem::take(&mut e.id),
            children: std::mem::take(&mut e.children),
            parent: NONE,
            file_type: NONE,
            ..Entry::default()
        };
        self.release(slot);
        if parent != slot {
            self.release(parent);
        }
    }

    fn upsert(&mut self, node: &Node, sorted: bool) {
        let templates_root = is_templates_root(node);
        if node.system.is_some() && !templates_root {
            return self.remove(&node.id);
        }
        let slot = self.slot_for(&node.id);
        if self.entry(slot).present {
            let old = self.unlink(slot);
            self.entries[slot as usize].parent = NONE;
            self.release(old);
        }
        let parent = match &node.parent_id {
            Some(p) => self.slot_for(p),
            None => NONE,
        };
        let tags = node.tags.iter().map(|t| self.intern(t)).collect();
        let file_type = node.file_type.as_deref().map_or(NONE, |t| self.intern(t));
        let e = &mut self.entries[slot as usize];
        e.name = node.name.as_str().into();
        e.lower = node.name.to_lowercase().into();
        e.color = node.color.as_deref().map(Into::into);
        e.tags = tags;
        e.file_type = file_type;
        e.created_at = node.created_at;
        e.modified_at = node.modified_at;
        e.parent = parent;
        e.folder = node.kind == NodeKind::Folder;
        e.templates_root = templates_root;
        e.present = true;
        let mut list = std::mem::take(self.list(parent));
        let at = match sorted {
            true => list.partition_point(|&s| self.compare(s, slot).is_lt()),
            false => list.len(),
        };
        list.insert(at, slot);
        *self.list(parent) = list;
    }

    // Recomputes what is reachable and visible. Linear, so simpler than tracking it per edit.
    fn relink(&mut self) {
        for e in &mut self.entries {
            e.visible = false;
            e.promoted = false;
            e.files = 0;
        }
        let mut reached = vec![false; self.entries.len()];
        for slot in self.roots.clone() {
            self.reach(slot, &mut reached);
        }
        let mut promoted = Vec::new();
        for slot in 0..self.entries.len() as u32 {
            let e = self.entry(slot);
            if !e.present || e.parent == NONE {
                continue;
            }
            let parent = self.entry(e.parent);
            if !parent.present || !parent.folder {
                self.entries[slot as usize].promoted = true;
                promoted.push(slot);
                self.reach(slot, &mut reached);
            }
        }
        // What is still unreached hangs from a parent cycle: break each one at its lowest id.
        for slot in 0..self.entries.len() as u32 {
            if reached[slot as usize] || !self.entry(slot).present {
                continue;
            }
            let mut seen = HashSet::new();
            let mut on_cycle = slot;
            while seen.insert(on_cycle) {
                on_cycle = self.entry(on_cycle).parent;
            }
            let mut lowest = on_cycle;
            let mut cur = self.entry(on_cycle).parent;
            while cur != on_cycle {
                if self.entry(cur).id < self.entry(lowest).id {
                    lowest = cur;
                }
                cur = self.entry(cur).parent;
            }
            self.entries[lowest as usize].promoted = true;
            promoted.push(lowest);
            self.reach(lowest, &mut reached);
        }
        for slot in 0..self.entries.len() as u32 {
            let e = self.entry(slot);
            if e.visible && !e.folder && !e.promoted && e.parent != NONE {
                let parent = e.parent as usize;
                self.entries[parent].files += 1;
            }
        }
        let mut top = Vec::new();
        if !promoted.is_empty() {
            top.extend_from_slice(&self.roots);
            top.append(&mut promoted);
            top.sort_unstable_by(|&a, &b| self.compare(a, b));
        }
        self.top = top;
    }

    fn reach(&mut self, start: Slot, reached: &mut [bool]) {
        let mut stack = vec![(start, false)];
        while let Some((slot, under_hidden)) = stack.pop() {
            let e = &self.entries[slot as usize];
            let gone = under_hidden || self.hidden.contains(&*e.id as &str);
            reached[slot as usize] = true;
            if e.folder {
                stack.extend(
                    e.children
                        .iter()
                        .filter(|&&c| !self.entries[c as usize].promoted)
                        .filter(|&&c| !reached[c as usize])
                        .map(|&c| (c, gone)),
                );
            }
            self.entries[slot as usize].visible = !gone;
        }
    }

    fn top(&self) -> &[Slot] {
        match self.top.is_empty() {
            true => &self.roots,
            false => &self.top,
        }
    }

    /// Visible children in name order; `None` is the root.
    fn under(&self, parent: Option<Slot>) -> impl Iterator<Item = Slot> {
        let (list, root) = match parent {
            None => (self.top(), true),
            Some(p) => match self.entries.get(p as usize) {
                Some(e) if e.visible && e.folder => (&e.children[..], false),
                _ => (&[][..], false),
            },
        };
        list.iter().copied().filter(move |&s| {
            let e = self.entry(s);
            e.visible && (root || !e.promoted)
        })
    }

    fn parent_of(&self, slot: Slot) -> Option<Slot> {
        let e = self.entry(slot);
        (!e.promoted && e.parent != NONE).then_some(e.parent)
    }

    fn visible(&self) -> impl Iterator<Item = Slot> {
        (0..self.entries.len() as u32).filter(|&s| self.entry(s).visible)
    }

    fn is_template(&self, slot: Slot) -> bool {
        self.parent_of(slot)
            .is_some_and(|p| self.entry(p).templates_root)
    }

    pub fn len(&self) -> usize {
        self.visible().count()
    }

    pub fn is_empty(&self) -> bool {
        self.visible().next().is_none()
    }

    /// Every node held, shown or hidden.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.by_id
            .iter()
            .filter(|&(_, &s)| self.entry(s).present)
            .map(|(id, _)| &**id)
    }

    /// Whether the node is held at all, shown or hidden.
    pub fn contains(&self, id: &str) -> bool {
        self.by_id.get(id).is_some_and(|&s| self.entry(s).present)
    }

    pub fn slot(&self, id: &str) -> Option<Slot> {
        self.by_id
            .get(id)
            .copied()
            .filter(|&s| self.entry(s).visible)
    }

    pub fn get(&self, slot: Slot) -> Option<Item<'_>> {
        let e = self.entries.get(slot as usize).filter(|e| e.visible)?;
        Some(Item {
            id: &e.id,
            name: &e.name,
            kind: match e.folder {
                true => NodeKind::Folder,
                false => NodeKind::File,
            },
            file_type: self.strings.get(e.file_type as usize).map(|s| &**s),
            parent: self.parent_of(slot),
            color: e.color.as_deref(),
            created_at: e.created_at,
            modified_at: e.modified_at,
            is_templates_root: e.templates_root,
            is_template: self.is_template(slot),
            file_count: e.files,
        })
    }

    /// The id and name, shared so a list can keep them without copying.
    pub fn handles(&self, slot: Slot) -> Option<(&Arc<str>, &Arc<str>)> {
        let e = self.entries.get(slot as usize).filter(|e| e.visible)?;
        Some((&e.id, &e.name))
    }

    pub fn tags(&self, slot: Slot) -> impl Iterator<Item = &str> {
        let tags = self.entries.get(slot as usize).map(|e| &e.tags[..]);
        tags.unwrap_or_default()
            .iter()
            .map(|&t| &*self.strings[t as usize])
    }

    // `items` arrives in name order, which therefore breaks every tie.
    fn order(&self, sort: SortMode, items: &mut [(Slot, u16)]) {
        match sort {
            SortMode::NameAsc => {}
            SortMode::NameDesc => {
                items.reverse();
                items.sort_by_key(|&(s, _)| self.group(s));
            }
            SortMode::Modified => {
                items.sort_by_key(|&(s, _)| (self.group(s), Reverse(self.entry(s).modified_at)))
            }
            SortMode::Created => {
                items.sort_by_key(|&(s, _)| (self.group(s), Reverse(self.entry(s).created_at)))
            }
        }
    }

    /// Clears `out` and fills it with the children of `parent` (`None` is the root).
    pub fn children(&self, parent: Option<Slot>, sort: SortMode, out: &mut Vec<Slot>) {
        let mut items: Vec<(Slot, u16)> = self.under(parent).map(|s| (s, 0)).collect();
        self.order(sort, &mut items);
        out.clear();
        out.extend(items.into_iter().map(|(s, _)| s));
    }

    fn walk(
        &self,
        keep: impl Fn(Slot) -> bool,
        order: impl Fn(&mut [(Slot, u16)]),
        expanded: impl Fn(Slot) -> bool,
        out: &mut Vec<Row>,
    ) {
        out.clear();
        let mut stack = Vec::new();
        let push = |stack: &mut Vec<(Slot, u16)>, parent, depth| {
            let from = stack.len();
            stack.extend(self.under(parent).filter(|&s| keep(s)).map(|s| (s, depth)));
            order(&mut stack[from..]);
            stack[from..].reverse();
        };
        push(&mut stack, None, 0);
        while let Some((slot, depth)) = stack.pop() {
            let open = self.entry(slot).folder && expanded(slot);
            out.push(Row {
                slot,
                depth,
                expanded: open,
            });
            if open {
                push(&mut stack, Some(slot), depth.saturating_add(1));
            }
        }
    }

    /// Clears `out` and fills it with the visible tree.
    pub fn rows(&self, expanded: &HashSet<Slot>, sort: SortMode, out: &mut Vec<Row>) {
        self.walk(
            |_| true,
            |items| self.order(sort, items),
            |s| expanded.contains(&s),
            out,
        );
    }

    /// Clears `out` and fills it with every folder, each after its parent, in name order.
    pub fn folder_rows(&self, out: &mut Vec<Row>) {
        self.walk(
            |s| self.entry(s).folder,
            |items| self.order(SortMode::NameAsc, items),
            |_| true,
            out,
        );
    }

    fn tagged<I: AsRef<str>>(&self, tags: &[I]) -> impl Fn(Slot) -> bool {
        let wanted: Vec<bool> = self
            .strings
            .iter()
            .map(|s| tags.iter().any(|t| tag_matches(s, t.as_ref())))
            .collect();
        move |slot| self.entry(slot).tags.iter().any(|&t| wanted[t as usize])
    }

    /// The tree around the search hits and tag matches, folders open unless in `collapsed`.
    /// Empty when there is neither a query nor a tag; use `rows` then.
    pub fn filtered_rows<I: AsRef<str>>(
        &self,
        query: &str,
        tags: &[I],
        collapsed: &HashSet<Slot>,
        sort: SortMode,
        out: &mut Vec<Row>,
    ) {
        out.clear();
        let searching = !query.trim().is_empty();
        if !searching && tags.is_empty() {
            return;
        }
        let tagged = self.tagged(tags);
        let hits: Vec<Slot> = match searching {
            true => {
                let mut hits = self.search(query);
                hits.retain(|&s| tags.is_empty() || tagged(s));
                hits
            }
            false => self
                .visible()
                .filter(|&s| !self.entry(s).templates_root && tagged(s))
                .collect(),
        };
        // A folder ranks as its best hit, which is the first one to reach it.
        let mut rank = vec![NONE; self.entries.len()];
        for (i, &hit) in hits.iter().enumerate() {
            let mut cur = Some(hit);
            while let Some(s) = cur.filter(|&s| rank[s as usize] == NONE) {
                rank[s as usize] = i as u32;
                cur = self.parent_of(s);
            }
        }
        self.walk(
            |s| rank[s as usize] != NONE,
            |items| match searching {
                true => items.sort_by_key(|&(s, _)| rank[s as usize]),
                false => self.order(sort, items),
            },
            |s| !collapsed.contains(&s),
            out,
        );
    }

    /// The search hits, or without a query everything tagged inside `within`, as one flat list.
    pub fn flat<I: AsRef<str>>(
        &self,
        query: &str,
        tags: &[I],
        within: Option<Slot>,
        sort: SortMode,
    ) -> Vec<Slot> {
        let tagged = self.tagged(tags);
        if !query.trim().is_empty() {
            let mut hits = self.search(query);
            hits.retain(|&s| tags.is_empty() || tagged(s));
            return hits;
        }
        let inside = |slot| {
            within.is_none_or(|folder| {
                std::iter::successors(self.parent_of(slot), |&p| self.parent_of(p))
                    .any(|p| p == folder)
            })
        };
        let mut items: Vec<(Slot, u16)> = self
            .visible()
            .filter(|&s| !self.entry(s).templates_root && tagged(s) && inside(s))
            .map(|s| (s, 0))
            .collect();
        // `order` keeps ties in the order given, which has to be by name.
        items.sort_by(|a, b| self.compare(a.0, b.0));
        self.order(sort, &mut items);
        items.into_iter().map(|(s, _)| s).collect()
    }

    /// Name and tag matches, best first. Every term must match; templates are left out.
    pub fn search(&self, query: &str) -> Vec<Slot> {
        let query = query.to_lowercase();
        let terms: Vec<Term> = words(&query).map(Term::new).collect();
        if terms.is_empty() {
            return Vec::new();
        }
        let row = &mut Vec::new();
        let strings: Vec<String> = self.strings.iter().map(|s| s.to_lowercase()).collect();
        // Tags, file types and kinds repeat, so each is scored once per term.
        let best = |term: &Term, text: &str, row: &mut Vec<usize>| {
            words(text).fold(0f32, |best, w| best.max(term.quality(w, row)))
        };
        let scored: Vec<(Vec<f32>, f32, f32)> = terms
            .iter()
            .map(|t| {
                (
                    strings.iter().map(|s| best(t, s, row)).collect(),
                    best(t, "file", row),
                    best(t, "folder", row),
                )
            })
            .collect();
        let mut hits: Vec<(f32, usize, Slot)> = Vec::new();
        'entries: for slot in self.visible() {
            let e = self.entry(slot);
            if e.templates_root || self.is_template(slot) {
                continue;
            }
            let mut score = 0.0;
            for (term, (string, file, folder)) in terms.iter().zip(&scored) {
                let name = best(term, &e.lower, row);
                let tag = e
                    .tags
                    .iter()
                    .fold(0f32, |best, &t| best.max(string[t as usize]));
                let kind = if e.folder { folder } else { file };
                let file_type = string.get(e.file_type as usize).unwrap_or(&0.0);
                let total = 4.0 * name + 3.0 * tag + kind + file_type;
                if total == 0.0 {
                    continue 'entries;
                }
                score += total;
            }
            hits.push((score, words(&e.lower).count(), slot));
        }
        hits.sort_unstable_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then(a.1.cmp(&b.1))
                .then_with(|| self.compare(a.2, b.2))
        });
        hits.into_iter().map(|h| h.2).collect()
    }

    /// Every tag in use or registered, parents followed by their children, busiest first.
    pub fn tag_list<I: AsRef<str>>(&self, registry: &[I]) -> Vec<TagEntry> {
        let mut counts: HashMap<&str, u32> = HashMap::new();
        let mut own = Vec::new();
        for slot in self.visible().filter(|&s| !self.entry(s).templates_root) {
            own.clear();
            own.extend(self.tags(slot).flat_map(tag_ancestors));
            own.sort_unstable();
            own.dedup();
            for tag in &own {
                *counts.entry(tag).or_default() += 1;
            }
        }
        for tag in registry {
            counts.entry(tag.as_ref()).or_default();
        }
        let mut under: HashMap<&str, Vec<(&str, u32)>> = HashMap::new();
        for (&tag, &count) in &counts {
            let parent = tag
                .rsplit_once('/')
                .map(|(p, _)| p)
                .filter(|p| counts.contains_key(p));
            under
                .entry(parent.unwrap_or_default())
                .or_default()
                .push((tag, count));
        }
        let mut out = Vec::with_capacity(counts.len());
        let mut stack = Vec::new();
        let mut push = |stack: &mut Vec<_>, parent: &str, depth: u16| {
            let Some(mut group) = under.remove(parent) else {
                return;
            };
            group.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| compare_names(a.0, b.0)));
            stack.extend(group.into_iter().rev().map(|(t, c)| (t, c, depth)));
        };
        push(&mut stack, "", 0);
        while let Some((tag, count, depth)) = stack.pop() {
            out.push(TagEntry {
                tag: tag.into(),
                count,
                depth,
            });
            if !tag.is_empty() {
                push(&mut stack, tag, depth.saturating_add(1));
            }
        }
        out
    }

    /// The most recently modified files, newest first, without templates.
    pub fn recents(&self, limit: usize) -> Vec<Slot> {
        let mut files: Vec<Slot> = self
            .visible()
            .filter(|&s| !self.entry(s).folder && !self.is_template(s))
            .collect();
        let newest = |&a: &Slot, &b: &Slot| {
            let (x, y) = (self.entry(a), self.entry(b));
            y.modified_at
                .cmp(&x.modified_at)
                .then_with(|| x.id.cmp(&y.id))
        };
        if limit < files.len() {
            files.select_nth_unstable_by(limit, newest);
            files.truncate(limit);
        }
        files.sort_unstable_by(newest);
        files
    }

    /// The folders from the root down to `slot`, including it if it is a folder.
    pub fn folder_chain(&self, slot: Slot) -> Vec<Slot> {
        let mut chain = Vec::new();
        let mut cur = self.get(slot).map(|_| slot);
        while let Some(s) = cur {
            if self.entry(s).folder {
                chain.push(s);
            }
            cur = self.parent_of(s);
        }
        chain.reverse();
        chain
    }

    /// The oldest, matching `Repository::ensure_templates_root`.
    pub fn templates_root(&self) -> Option<Slot> {
        self.under(None)
            .filter(|&s| self.entry(s).templates_root)
            .min_by_key(|&s| (self.entry(s).created_at, &self.entry(s).id))
    }

    /// Files in the templates folder, in name order.
    pub fn templates(&self) -> Vec<Slot> {
        match self.templates_root() {
            Some(root) => self
                .under(Some(root))
                .filter(|&s| !self.entry(s).folder)
                .collect(),
            None => Vec::new(),
        }
    }

    /// `base`, or `base 1`, `base 2`, ... if a sibling under `parent` already has the name.
    pub fn unique_name(&self, base: &str, parent: Option<Slot>) -> String {
        let taken: HashSet<&str> = self
            .under(parent)
            .filter(|&s| !self.entry(s).templates_root)
            .map(|s| &*self.entry(s).name)
            .collect();
        free_name(base, |name| taken.contains(name))
    }
}

/// `base`, or the first of `base 1`, `base 2`, ... that isn't taken.
pub(super) fn free_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut name = base.to_owned();
    let mut n = 0;
    while taken(&name) {
        n += 1;
        name = format!("{base} {n}");
    }
    name
}
