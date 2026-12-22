use super::placement::{TOKEN, marker_at, ordered, remove_markers};
use super::*;
use crate::{
    markdown,
    node::{
        self, Kind, MarkEdit, Marks, NodeData, Numbering, OBJECT, Pos, Prop, Props, embed,
        insert_node, mark_attrs, read_list_kind, read_node, set_kind_fields, write_frag,
    },
};
use yrs::{Text, types::Attrs};

/// The cached nodes `at..at + removed` were replaced by the nodes `ids`; a move instead names its ends and the ids it rewrote.
#[derive(Clone, Debug, Default)]
pub(super) struct Sync {
    pub at: usize,
    pub removed: usize,
    pub ids: Vec<Id>,
    pub moved: Option<(usize, usize)>,
}

impl Sync {
    pub(super) fn one(at: usize, id: Id) -> Self {
        Self {
            at,
            removed: 1,
            ids: vec![id],
            ..Self::default()
        }
    }

    /// `self` followed by a splice at the same place, in the coordinates `self` left behind.
    fn then(self, next: Self) -> Self {
        debug_assert_eq!(self.at, next.at);
        let removed = self.removed + next.removed.saturating_sub(self.ids.len());
        let mut ids = next.ids;
        ids.extend(self.ids.into_iter().skip(next.removed));
        Self {
            at: self.at,
            removed,
            ids,
            moved: None,
        }
    }
}

pub(super) struct View<'a> {
    pub order: ArrayRef,
    pub records: MapRef,
    pub nodes: &'a [Node],
}

impl View<'_> {
    pub fn map(&self, txn: &impl ReadTxn, i: usize) -> Option<MapRef> {
        record(txn, &self.records, self.nodes.get(i)?.id)
    }

    pub fn text(&self, txn: &impl ReadTxn, i: usize) -> Option<yrs::TextRef> {
        match self.map(txn, i)?.get(txn, "text") {
            Some(Out::YText(t)) => Some(t),
            _ => None,
        }
    }

    pub(super) fn text_node(&self, p: Pos) -> Option<&Node> {
        self.nodes.get(p.node).filter(|n| bound(n, p.at))
    }

    /// The id at index `i` once `done` has happened.
    fn id(&self, done: Option<&Sync>, i: usize) -> Option<Id> {
        let cached = |i: usize| self.nodes.get(i).map(|n| n.id);
        match done {
            Some(s) if i >= s.at + s.ids.len() => cached(i - s.ids.len() + s.removed),
            Some(s) if i >= s.at => Some(s.ids[i - s.at]),
            _ => cached(i),
        }
    }

    /// The array index for a marker that puts a node before the one now at `j`, leaving out `moving`.
    fn slot(
        &self,
        txn: &mut TransactionMut,
        done: Option<&Sync>,
        j: usize,
        moving: Option<Id>,
    ) -> u32 {
        let others = || {
            (0..)
                .map_while(|i| self.id(done, i))
                .filter(|id| Some(*id) != moving)
        };
        let at = |txn: &TransactionMut, id| marker_at(txn, &self.order, &self.records, id);
        if let Some(at) = others().nth(j).and_then(|next| at(txn, next)) {
            return at;
        }
        // Unplaced records sort last, so those before the new node need markers first.
        if j > 0
            && let Some(previous) = others().nth(j - 1)
            && at(txn, previous).is_none()
        {
            for id in others().take(j).collect::<Vec<_>>() {
                if at(txn, id).is_none() {
                    let end = self.order.len(txn);
                    self.place(txn, id, end);
                }
            }
        }
        self.order.len(txn)
    }

    /// One new marker and token for an existing record.
    fn place(&self, txn: &mut TransactionMut, id: Id, at: u32) {
        if let Some(record) = record(txn, &self.records, id) {
            let (marker, value) = Marker::new(at, id);
            record.insert(txn, TOKEN, marker.token_bytes());
            self.order.insert(txn, at, value);
        }
    }

    fn insert(&self, txn: &mut TransactionMut, at: u32, id: Id, d: &NodeData, style: &Props) {
        insert_node(txn, &self.order, &self.records, at, id, d, style);
    }

    /// Deletes nodes and their observed markers.
    fn remove(&self, txn: &mut TransactionMut, ids: &[Id]) {
        remove_markers(txn, &self.order, ids);
        for id in ids {
            self.records.remove(txn, &id.to_string());
        }
    }

    /// An ordered item that becomes the first of its run keeps the number it showed.
    fn keep_numbers(&self, txn: &mut TransactionMut, mut s: Sync) -> Sync {
        let kind = |txn: &TransactionMut, id| {
            record(txn, &self.records, id).map_or(Kind::Para, |m| read_list_kind(txn, &m))
        };
        if s.moved.is_some() {
            return s;
        }
        let same = s.removed == s.ids.len()
            && s.ids.iter().enumerate().all(|(i, id)| {
                self.nodes.get(s.at + i).is_some_and(|n| {
                    let new = kind(txn, *id);
                    n.id == *id && list_level(&n.kind) == list_level(&new)
                })
            });
        if same {
            return s;
        }
        let mut before = Numbering::default();
        for n in &self.nodes[..s.at] {
            before.step(&n.kind);
        }
        let mut numbers = before.clone();
        // Position, id and level of each existing ordered item with the number it showed.
        let mut shown = Vec::new();
        for (i, n) in self.nodes.iter().enumerate().skip(s.at) {
            let head = before.starts_run(&n.kind);
            let number = before.step(&n.kind);
            if let Kind::Ordered { level, .. } = n.kind {
                shown.push((i, n.id, level, head, number));
            }
        }
        if shown.is_empty() {
            return s;
        }
        let old: HashMap<Id, _> = shown.iter().map(|v| (v.1, *v)).collect();
        let mut writes = Vec::new();
        for i in s.at.. {
            let Some(id) = self.id(Some(&s), i) else {
                break;
            };
            let new = match self.nodes.get(i).filter(|_| i < s.at) {
                Some(n) => n.kind.clone(),
                None if i < s.at + s.ids.len() => kind(txn, id),
                None => self.nodes[i - s.ids.len() + s.removed].kind.clone(),
            };
            let head = numbers.starts_run(&new);
            numbers.step(&new);
            let Kind::Ordered { level, start } = new else {
                continue;
            };
            if !head {
                continue;
            }
            let keep = old.get(&id).filter(|v| v.2 == level && !v.3).map(|v| v.4);
            if let Some(keep) = keep.filter(|keep| *keep != start) {
                writes.push((i, id, keep));
            }
        }
        for (i, id, keep) in writes {
            self.set_start(txn, id, keep);
            while s.at + s.ids.len() <= i {
                if let Some(id) = self.id(Some(&s), s.at + s.ids.len()) {
                    s.ids.push(id);
                    s.removed += 1;
                }
            }
        }
        s
    }
}

impl View<'_> {
    fn set_start(&self, txn: &mut TransactionMut, id: Id, start: u32) {
        let Some(m) = record(txn, &self.records, id) else {
            return;
        };
        if start == 1 {
            m.remove(txn, "start");
        } else {
            m.insert(txn, "start", f64::from(start));
        }
    }

    /// A move leaves a run's start with its position; returns the items it renumbered.
    fn move_starts(&self, txn: &mut TransactionMut, from: usize, to: usize) -> Vec<Id> {
        let (lo, hi) = (from.min(to), from.max(to));
        let (mut old, mut new) = (Numbering::default(), Numbering::default());
        let mut written = Vec::new();
        for (i, was) in self.nodes.iter().enumerate() {
            let source = match i {
                _ if i < lo || i > hi => i,
                _ if i == to => from,
                _ if from < to => i + 1,
                _ => i - 1,
            };
            let now = &self.nodes[source];
            let head = old.starts_run(&was.kind) && new.starts_run(&now.kind);
            let number = old.step(&was.kind);
            new.step(&now.kind);
            if head
                && was.id != now.id
                && let Kind::Ordered { start, .. } = now.kind
                && start != number
            {
                self.set_start(txn, now.id, number);
                written.push(now.id);
            }
        }
        written
    }
}

fn record(txn: &impl ReadTxn, records: &MapRef, id: Id) -> Option<MapRef> {
    match records.get(txn, &id.to_string()) {
        Some(Out::YMap(m)) => Some(m),
        _ => None,
    }
}

fn list_level(k: &Kind) -> Option<(bool, u8)> {
    match k {
        Kind::Ordered { level, .. } => Some((true, *level)),
        Kind::Bullet { level } | Kind::Task { level, .. } => Some((false, *level)),
        _ => None,
    }
}

pub(super) fn bound(n: &Node, at: usize) -> bool {
    n.kind.is_text() && n.text.is_char_boundary(at)
}

fn clean(s: &str, rich: bool) -> String {
    s.chars()
        .filter(|c| rich || *c != '\r')
        .map(|c| {
            if c == OBJECT || (rich && c == '\n') || (rich && c == '\r') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

fn fits(len: usize) -> Option<()> {
    u32::try_from(len).ok().map(drop)
}

fn delete_in(txn: &mut TransactionMut, v: &View, from: Pos, to: Pos) -> Option<(Pos, Sync)> {
    if from.node >= v.nodes.len()
        || to.node >= v.nodes.len()
        || (from.node, from.at) > (to.node, to.at)
    {
        return None;
    }
    let (a, b) = (from.node, to.node);
    let (na, nb) = (&v.nodes[a], &v.nodes[b]);
    if a == b {
        if !bound(na, from.at) || !bound(na, to.at) || from.at == to.at {
            return None;
        }
        v.text(txn, a)?
            .remove_range(txn, from.at as u32, (to.at - from.at) as u32);
        return Some((from, Sync::one(a, na.id)));
    }
    if (na.kind.is_text() && !bound(na, from.at)) || (nb.kind.is_text() && !bound(nb, to.at)) {
        return None;
    }
    let b_text = nb.kind.is_text();
    let ids = |range: std::ops::Range<usize>| -> Vec<Id> {
        v.nodes[range].iter().map(|n| n.id).collect()
    };
    if na.kind.is_text() {
        let last = if b_text { b } else { b - 1 };
        let t = v.text(txn, a)?;
        t.remove_range(txn, from.at as u32, (na.text.len() - from.at) as u32);
        if b_text {
            write_frag(
                txn,
                &t,
                from.at,
                &nb.data().slice(to.at, nb.text.len()).retarget(&na.kind),
            );
        }
        v.remove(txn, &ids(a + 1..last + 1));
        Some((
            from,
            Sync {
                at: a,
                removed: last - a + 1,
                ids: vec![na.id],
                ..Sync::default()
            },
        ))
    } else {
        if b_text {
            v.text(txn, b)?.remove_range(txn, 0, to.at as u32);
        }
        v.remove(txn, &ids(a..b));
        Some((
            Pos { node: a, at: 0 },
            Sync {
                at: a,
                removed: b - a + 1,
                ids: vec![nb.id],
                ..Sync::default()
            },
        ))
    }
}

fn split_in(
    txn: &mut TransactionMut,
    v: &View,
    at: Pos,
    kind: Kind,
    id: Id,
) -> Option<(Pos, Sync)> {
    let n = v.text_node(at)?;
    if !kind.is_text() {
        return None;
    }
    let tail = n.data().slice(at.at, n.text.len()).retarget(&kind);
    v.text(txn, at.node)?
        .remove_range(txn, at.at as u32, (n.text.len() - at.at) as u32);
    let slot = v.slot(txn, None, at.node + 1, None);
    v.insert(txn, slot, id, &tail, &n.style);
    Some((
        Pos {
            node: at.node + 1,
            at: 0,
        },
        Sync {
            at: at.node,
            removed: 1,
            ids: vec![n.id, id],
            ..Sync::default()
        },
    ))
}

fn insert_all(
    txn: &mut TransactionMut,
    v: &View,
    slot: u32,
    at: usize,
    data: &[NodeData],
    first_style: &Props,
) -> Option<(Pos, Sync)> {
    let none = Props::new();
    let mut ids = Vec::with_capacity(data.len());
    let mut markers = Vec::with_capacity(data.len());
    for (k, d) in data.iter().enumerate() {
        ids.push(Id::new());
        let style = if k == 0 { first_style } else { &none };
        markers.push(node::insert_record(txn, &v.records, ids[k], d, style));
    }
    // One insert: yrs walks the array from the start for every separate one.
    v.order.insert_range(txn, slot, markers);
    let last = data.last()?;
    let caret = Pos {
        node: at + data.len() - 1,
        at: if last.kind.is_text() {
            last.text.len()
        } else {
            0
        },
    };
    Some((
        caret,
        Sync {
            at,
            removed: 0,
            ids,
            ..Sync::default()
        },
    ))
}

fn paste_in(
    txn: &mut TransactionMut,
    v: &View,
    from: Pos,
    to: Pos,
    data: Vec<NodeData>,
) -> Option<(Pos, Sync)> {
    let mut done = None;
    let mut caret = from;
    if from != to {
        let (c, s) = delete_in(txn, v, from, to)?;
        (caret, done) = (c, Some(s));
    } else if from.node >= v.nodes.len()
        || (v.nodes[from.node].kind.is_text() && !bound(&v.nodes[from.node], from.at))
    {
        return None;
    }
    let deleted = done.clone().map(|s| (caret, s));
    if data.is_empty() {
        return deleted;
    }
    // The delete is already written, so a failed splice must still report it.
    splice_in(txn, v, caret, done, data).or(deleted)
}

fn splice_in(
    txn: &mut TransactionMut,
    v: &View,
    caret: Pos,
    done: Option<Sync>,
    mut data: Vec<NodeData>,
) -> Option<(Pos, Sync)> {
    let a = caret.node;
    let id = v.id(done.as_ref(), a)?;
    let an = read_node(txn, id, &record(txn, &v.records, id)?)?;
    let join = |s: Sync, next: Sync| match s.ids.is_empty() {
        true => next,
        false => s.then(next),
    };
    let sync0 = done.clone().unwrap_or(Sync {
        at: a,
        ..Sync::default()
    });
    let before = |txn: &mut TransactionMut, j| v.slot(txn, done.as_ref(), j, None);
    if !an.kind.is_text() {
        let slot = before(txn, a);
        let (pos, s) = insert_all(txn, v, slot, a, &data, &Vec::new())?;
        return Some((pos, join(sync0, s)));
    }
    let x = caret.at;
    if !bound(&an, x) {
        return None;
    }
    let ta = match record(txn, &v.records, id)?.get(txn, "text") {
        Some(Out::YText(t)) => t,
        _ => return None,
    };
    let tail = an.data().slice(x, an.text.len());
    let one = |pos: Pos| Some((pos, done.clone().unwrap_or(Sync::one(a, id))));
    if data.len() == 1 && data[0].kind == Kind::Para {
        let f = data.remove(0).retarget(&an.kind);
        write_frag(txn, &ta, x, &f);
        return one(Pos {
            node: a,
            at: x + f.text.len(),
        });
    }
    let (kept, slot);
    if x > 0 && data[0].kind.is_text() {
        let first = data.remove(0).retarget(&an.kind);
        if data.is_empty() {
            write_frag(txn, &ta, x, &first);
            return one(Pos {
                node: a,
                at: x + first.text.len(),
            });
        }
        ta.remove_range(txn, x as u32, (an.text.len() - x) as u32);
        write_frag(txn, &ta, x, &first);
        (kept, slot) = (1, before(txn, a + 1));
    } else if x == 0 {
        v.remove(txn, &[id]);
        // `done` still counts the removed node, so the next one is at `a + 1`.
        (kept, slot) = (0, v.slot(txn, done.as_ref(), a, Some(id)));
    } else {
        ta.remove_range(txn, x as u32, (an.text.len() - x) as u32);
        (kept, slot) = (1, before(txn, a + 1));
    }
    let mut joined = None;
    if !tail.text.is_empty() {
        match data.last_mut() {
            Some(l) if l.kind.is_text() => {
                let off = l.text.len();
                let t = tail.retarget(&l.kind);
                l.append(&t);
                joined = Some((data.len() - 1, off));
            }
            _ => {
                data.push(NodeData {
                    kind: an.kind.clone(),
                    ..tail
                });
                joined = Some((data.len() - 1, 0));
            }
        }
    }
    let style = if kept == 0 {
        an.style.clone()
    } else {
        Vec::new()
    };
    let (end, mut s) = insert_all(txn, v, slot, a + kept, &data, &style)?;
    let caret = match joined {
        Some((i, off)) => Pos {
            node: a + kept + i,
            at: off,
        },
        None => end,
    };
    if kept == 1 {
        s.ids.insert(0, id);
    }
    let s = Sync {
        at: a,
        removed: 1,
        ids: s.ids,
        ..Sync::default()
    };
    Some((caret, join(sync0, s)))
}

fn set_prop(txn: &mut TransactionMut, holder: &MapRef, key: &str, v: Option<&Prop>) {
    match v {
        Some(p) => drop(holder.insert(txn, key, node::prop_any(p))),
        None => drop(holder.remove(txn, key)),
    }
}

impl Document {
    pub fn nodes(&self, page: BlockId) -> &[Node] {
        match self.find_block(page) {
            Some((
                _,
                Block {
                    kind: BlockKind::Page(p),
                    ..
                },
            )) => &p.nodes,
            _ => &[],
        }
    }

    pub(super) fn node_storage(
        &self,
        layer: LayerId,
        page: BlockId,
    ) -> Option<(ArrayRef, MapRef)> {
        block::node_storage(&self.doc.transact(), &self.block_map(layer, page)?)
    }

    /// Runs `f` in one transaction; it must check everything before it writes.
    pub(super) fn edit<R>(
        &mut self,
        page: BlockId,
        f: impl FnOnce(&mut TransactionMut, &View) -> Option<(R, Sync)>,
    ) -> Option<R> {
        self.edit_as(page, LOCAL, f)
    }

    pub(super) fn edit_as<R>(
        &mut self,
        page: BlockId,
        origin: &'static str,
        f: impl FnOnce(&mut TransactionMut, &View) -> Option<(R, Sync)>,
    ) -> Option<R> {
        if self.is_locked(&ElementHandle::Block(page)) {
            return None;
        }
        let (layer, _) = self.find_block(page)?;
        let (order, records) = self.node_storage(layer, page)?;
        self.enable_canvas_history();
        let out = {
            let p = page_of(&self.layers, layer, page)?;
            let v = View {
                order,
                records,
                nodes: &p.nodes,
            };
            let mut txn = self.doc.transact_mut_with(origin);
            f(&mut txn, &v).map(|(r, s)| (r, v.keep_numbers(&mut txn, s)))
        };
        let (r, s) = out?;
        self.resync(layer, page, s);
        Some(r)
    }

    fn resync(&mut self, layer: LayerId, page: BlockId, s: Sync) {
        if let Some((from, to)) = s.moved {
            let Some(p) = page_of_mut(&mut self.layers, layer, page) else {
                return;
            };
            if from < to {
                p.nodes[from..=to].rotate_left(1);
            } else {
                p.nodes[to..=from].rotate_right(1);
            }
            self.blocks_rev += 1;
            let written = s.ids.into_iter().collect();
            if !self.reread_some(layer, page, &written) {
                self.reread_all(layer, page);
            }
            return;
        }
        let Some((_, records)) = self.node_storage(layer, page) else {
            return;
        };
        let txn = self.doc.transact();
        let fresh: Option<Vec<Node>> = s
            .ids
            .iter()
            .map(|id| read_node(&txn, *id, &record(&txn, &records, *id)?))
            .collect();
        drop(txn);
        let ok = page_of(&self.layers, layer, page)
            .is_some_and(|p| s.at + s.removed <= p.nodes.len());
        let (true, Some(mut fresh)) = (ok, fresh) else {
            self.reread_all(layer, page);
            return;
        };
        let Some(p) = page_of_mut(&mut self.layers, layer, page) else {
            return;
        };
        let range = s.at..s.at + s.removed;
        stamp(&mut self.node_rev, &p.nodes[range.clone()], &mut fresh);
        let changed = p.nodes[range.clone()] != fresh[..];
        p.nodes.splice(range, fresh);
        self.blocks_rev += changed as u64;
    }

    /// Rebuilds a page's node order, re-reading only `dirty` and new records; `None` re-reads all.
    pub(super) fn reorder_nodes(
        &mut self,
        layer: LayerId,
        page: BlockId,
        dirty: Option<&HashSet<Id>>,
    ) -> bool {
        let Some((order, records)) = self.node_storage(layer, page) else {
            return false;
        };
        let txn = self.doc.transact();
        let Some(p) = page_of_mut(&mut self.layers, layer, page) else {
            return false;
        };
        let was: Vec<Id> = p.nodes.iter().map(|n| n.id).collect();
        let mut old: HashMap<Id, Node> = std::mem::take(&mut p.nodes)
            .into_iter()
            .map(|n| (n.id, n))
            .collect();
        let mut changed = false;
        let mut nodes = Vec::with_capacity(was.len());
        for (id, _, record) in ordered(&txn, &order, &records) {
            let node = match old.remove(&id) {
                Some(n) if dirty.is_some_and(|d| !d.contains(&id)) => Some(n),
                kept => read_node(&txn, id, &record).map(|mut n| {
                    stamp(
                        &mut self.node_rev,
                        kept.as_slice(),
                        std::slice::from_mut(&mut n),
                    );
                    changed |= kept.as_ref() != Some(&n);
                    n
                }),
            };
            nodes.extend(node);
        }
        changed |= !was.iter().eq(nodes.iter().map(|n| &n.id));
        p.nodes = nodes;
        self.blocks_rev += changed as u64;
        changed
    }

    pub(super) fn reread_all(&mut self, layer: LayerId, page: BlockId) -> bool {
        self.reorder_nodes(layer, page, None)
    }

    /// Re-reads just these nodes; false when the cache and the records no longer line up.
    pub(super) fn reread_some(
        &mut self,
        layer: LayerId,
        page: BlockId,
        ids: &HashSet<Id>,
    ) -> bool {
        let Some((_, records)) = self.node_storage(layer, page) else {
            return false;
        };
        let Some(p) = page_of_mut(&mut self.layers, layer, page) else {
            return false;
        };
        let txn = self.doc.transact();
        let fresh: Vec<(usize, Node)> = p
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| ids.contains(&n.id))
            .filter_map(|(i, n)| {
                Some((i, read_node(&txn, n.id, &record(&txn, &records, n.id)?)?))
            })
            .collect();
        if fresh.len() != ids.len() {
            return false;
        }
        for (i, mut n) in fresh {
            stamp(
                &mut self.node_rev,
                std::slice::from_ref(&p.nodes[i]),
                std::slice::from_mut(&mut n),
            );
            if p.nodes[i] != n {
                p.nodes[i] = n;
                self.blocks_rev += 1;
            }
        }
        true
    }

    fn fresh_columns(kind: &mut Kind) {
        if let Kind::Table(t) = kind {
            let n = t.columns.len().max(1);
            t.columns = (0..n).map(|_| Id::new().to_string()).collect();
            t.align.resize(n, Default::default());
            t.col_style.resize(n, Vec::new());
        }
    }

    /// Ends the current undo step so the next edit starts a new one.
    pub fn page_undo_boundary(&mut self, _id: BlockId) {
        self.canvas_undo_boundary();
    }

    /// Undoes one step in the editing session's chronological history.
    pub fn page_undo(&mut self, id: BlockId, redo: bool) -> bool {
        self.find_block(id).is_some()
            && !self.is_locked(&ElementHandle::Block(id))
            && self.canvas_undo(redo)
    }

    /// Single-line text; returns the position after it. Marks are set explicitly so neighbours never leak in; code, math and mermaid ignore them.
    pub fn insert(&mut self, page: BlockId, at: Pos, s: &str, marks: &Marks) -> Option<Pos> {
        let color = self.text_colors(marks.extra().color);
        self.edit(page, |txn, v| {
            let n = v.text_node(at)?;
            let s = clean(s, n.kind.is_rich());
            fits(n.text.len() + s.len())?;
            let attrs = if n.kind.is_rich() {
                mark_attrs(marks)
            } else {
                Attrs::new()
            };
            v.text(txn, at.node)?
                .insert_with_attributes(txn, at.at as u32, &s, attrs);
            if n.kind.is_rich() {
                color.iter().for_each(|c| c.write(txn));
            }
            Some((
                Pos {
                    node: at.node,
                    at: at.at + s.len(),
                },
                Sync::one(at.node, n.id),
            ))
        })
    }

    /// Removes the range; the tail of `to.node` merges into `from.node`, whose kind wins. A range ending at a non-text node leaves that node alone.
    pub fn delete(&mut self, page: BlockId, from: Pos, to: Pos) -> Option<Pos> {
        self.edit(page, |txn, v| delete_in(txn, v, from, to))
    }

    pub fn split(&mut self, page: BlockId, at: Pos) -> Option<Pos> {
        let kind = match self.nodes(page).get(at.node)?.kind.clone() {
            Kind::Heading(_) => Kind::Para,
            Kind::Quote { .. } => Kind::Quote { callout: None },
            Kind::Ordered { level, .. } => Kind::Ordered { level, start: 1 },
            k => k,
        };
        self.split_as(page, at, kind)
    }

    pub fn split_as(&mut self, page: BlockId, at: Pos, mut kind: Kind) -> Option<Pos> {
        kind = kind.clamped();
        let id = Id::new();
        self.edit(page, |txn, v| split_in(txn, v, at, kind, id))
    }

    /// Merges the node into the previous text node; the caret lands at the join.
    pub fn join_prev(&mut self, page: BlockId, node: usize) -> Option<Pos> {
        self.edit(page, |txn, v| {
            let (prev, cur) = (v.nodes.get(node.checked_sub(1)?)?, v.nodes.get(node)?);
            if !prev.kind.is_text() || !cur.kind.is_text() {
                return None;
            }
            write_frag(
                txn,
                &v.text(txn, node - 1)?,
                prev.text.len(),
                &cur.data().retarget(&prev.kind),
            );
            v.remove(txn, &[cur.id]);
            Some((
                Pos {
                    node: node - 1,
                    at: prev.text.len(),
                },
                Sync {
                    at: node - 1,
                    removed: 2,
                    ids: vec![prev.id],
                    ..Sync::default()
                },
            ))
        })
    }

    pub fn set_node_kind(&mut self, page: BlockId, node: usize, kind: Kind) -> Option<()> {
        let mut kind = kind.clamped();
        Self::fresh_columns(&mut kind);
        self.edit(page, |txn, v| {
            let n = v.nodes.get(node)?;
            if n.kind == kind {
                return None;
            }
            let m = v.map(txn, node)?;
            if n.kind.is_text() && kind.is_text() && n.kind.is_rich() != kind.is_rich() {
                let t = v.text(txn, node)?;
                t.remove_range(txn, 0, n.text.len() as u32);
                write_frag(txn, &t, 0, &n.data().retarget(&kind));
            }
            node::set_kind(txn, &m, &n.kind, &kind);
            Some(((), Sync::one(node, n.id)))
        })
    }

    /// Applies one mark change to every rich node's part of the range.
    pub fn set_marks(
        &mut self,
        page: BlockId,
        from: Pos,
        to: Pos,
        edit: &MarkEdit,
    ) -> Option<()> {
        let color = match edit {
            MarkEdit::Color(c) => self.text_colors(c.iter().copied()),
            _ => Vec::new(),
        };
        self.edit(page, |txn, v| {
            if from.node > to.node
                || to.node >= v.nodes.len()
                || (from.node == to.node && from.at > to.at)
            {
                return None;
            }
            let mut any = false;
            for i in from.node..=to.node {
                let n = &v.nodes[i];
                let (s, e) = (
                    if i == from.node { from.at } else { 0 },
                    if i == to.node { to.at } else { n.text.len() },
                );
                if !n.kind.is_rich() || e <= s || !bound(n, s) || !bound(n, e) {
                    continue;
                }
                node::format_marks(
                    txn,
                    &v.text(txn, i)?,
                    s as u32..e as u32,
                    edit,
                    edit.attrs(),
                );
                any = true;
            }
            if any {
                color.iter().for_each(|c| c.write(txn));
            }
            any.then(|| {
                let ids = v.nodes[from.node..=to.node].iter().map(|n| n.id).collect();
                (
                    (),
                    Sync {
                        at: from.node,
                        removed: to.node - from.node + 1,
                        ids,
                        ..Sync::default()
                    },
                )
            })
        })
    }

    pub fn insert_inline_object(
        &mut self,
        page: BlockId,
        at: Pos,
        object: crate::node::InlineObject,
    ) -> Option<Pos> {
        let value = object.wire()?;
        self.edit(page, |txn, v| {
            let n = v.text_node(at).filter(|n| n.kind.is_rich())?;
            fits(n.text.len() + 1)?;
            v.text(txn, at.node)?.insert_embed_with_attributes(
                txn,
                at.at as u32,
                value,
                Attrs::new(),
            );
            Some((
                Pos {
                    node: at.node,
                    at: at.at + 1,
                },
                Sync::one(at.node, n.id),
            ))
        })
    }

    pub fn insert_object(&mut self, page: BlockId, at: Pos, latex: &str) -> Option<Pos> {
        self.edit(page, |txn, v| {
            let n = v.text_node(at).filter(|n| n.kind.is_rich())?;
            fits(n.text.len() + 1)?;
            v.text(txn, at.node)?.insert_embed_with_attributes(
                txn,
                at.at as u32,
                embed(latex),
                Attrs::new(),
            );
            Some((
                Pos {
                    node: at.node,
                    at: at.at + 1,
                },
                Sync::one(at.node, n.id),
            ))
        })
    }

    /// Replaces the formula whose object char is at byte `offset`, keeping its marks.
    pub fn set_object(
        &mut self,
        page: BlockId,
        node: usize,
        offset: usize,
        latex: &str,
    ) -> Option<()> {
        self.edit(page, |txn, v| {
            let n = v.nodes.get(node)?;
            n.objects.iter().find(|(o, _)| *o == offset)?;
            let mut at = 0;
            let marks = n.data().runs().into_iter().find(|(len, _)| {
                at += len;
                at > offset
            })?;
            let t = v.text(txn, node)?;
            t.remove_range(txn, offset as u32, 1);
            t.insert_embed_with_attributes(
                txn,
                offset as u32,
                embed(latex),
                mark_attrs(&marks.1),
            );
            Some(((), Sync::one(node, v.nodes[node].id)))
        })
    }

    pub fn insert_node(
        &mut self,
        page: BlockId,
        index: usize,
        mut data: NodeData,
    ) -> Option<usize> {
        data.kind = data.kind.clamped();
        Self::fresh_columns(&mut data.kind);
        let id = Id::new();
        let color = self.node_colors(std::slice::from_ref(&data));
        self.edit(page, |txn, v| {
            (index <= v.nodes.len()).then_some(())?;
            color.iter().for_each(|c| c.write(txn));
            let d = if data.kind.is_text() {
                data.clone()
            } else {
                NodeData::new(data.kind.clone())
            };
            let d = if d.kind.is_rich() {
                d
            } else {
                NodeData {
                    objects: Vec::new(),
                    inline: Vec::new(),
                    marks: Vec::new(),
                    ..d
                }
            };
            let slot = v.slot(txn, None, index, None);
            v.insert(txn, slot, id, &d, &Vec::new());
            Some((
                index,
                Sync {
                    at: index,
                    removed: 0,
                    ids: vec![id],
                    ..Sync::default()
                },
            ))
        })
    }

    pub fn remove_node(&mut self, page: BlockId, index: usize) -> Option<()> {
        self.edit(page, |txn, v| {
            v.remove(txn, &[v.nodes.get(index)?.id]);
            Some((
                (),
                Sync {
                    at: index,
                    removed: 1,
                    ..Sync::default()
                },
            ))
        })
    }

    /// `to` is the node's index after the move.
    pub fn move_node(&mut self, page: BlockId, from: usize, to: usize) -> Option<()> {
        self.edit(page, |txn, v| {
            (from < v.nodes.len() && to < v.nodes.len() && to != from).then_some(())?;
            let id = v.nodes[from].id;
            remove_markers(txn, &v.order, &[id]);
            let slot = v.slot(txn, None, to, Some(id));
            v.place(txn, id, slot);
            Some((
                (),
                Sync {
                    moved: Some((from, to)),
                    ids: v.move_starts(txn, from, to),
                    ..Sync::default()
                },
            ))
        })
    }

    /// Replaces the source of a code, math or mermaid node, touching only the part that differs.
    pub fn set_node_text(&mut self, page: BlockId, node: usize, text: &str) -> Option<()> {
        self.edit(page, |txn, v| {
            let n = v
                .nodes
                .get(node)
                .filter(|n| matches!(n.kind, Kind::Code { .. } | Kind::Math | Kind::Mermaid))?;
            let new = clean(text, false);
            fits(new.len())?;
            let old = &n.text;
            let mut p = 0;
            for ((i, a), b) in old.char_indices().zip(new.chars()) {
                if a != b {
                    break;
                }
                p = i + a.len_utf8();
            }
            let mut s = 0;
            for (a, b) in old[p..].chars().rev().zip(new[p..].chars().rev()) {
                if a != b {
                    break;
                }
                s += a.len_utf8();
            }
            let t = v.text(txn, node)?;
            if old.len() - s > p {
                t.remove_range(txn, p as u32, (old.len() - s - p) as u32);
            }
            if new.len() - s > p {
                t.insert_with_attributes(txn, p as u32, &new[p..new.len() - s], Attrs::new());
            }
            Some(((), Sync::one(node, v.nodes[node].id)))
        })
    }

    pub fn set_figure(
        &mut self,
        page: BlockId,
        node: usize,
        src: &str,
        alt: &str,
        caption: &str,
    ) -> Option<()> {
        let caption = markdown::parse_caption(caption);
        self.edit(page, |txn, v| {
            let Kind::Figure {
                src: old,
                width,
                aspect,
                ..
            } = &v.nodes.get(node)?.kind
            else {
                return None;
            };
            set_kind_fields(
                txn,
                &v.map(txn, node)?,
                &Kind::Figure {
                    src: src.into(),
                    alt: alt.into(),
                    width: *width,
                    // Another picture has its own shape.
                    aspect: aspect.filter(|_| old == src),
                    caption,
                },
            );
            Some(((), Sync::one(node, v.nodes[node].id)))
        })
    }

    /// The share of the column a figure takes; `None` or anything from 1 up is all of it.
    pub fn set_figure_width(
        &mut self,
        page: BlockId,
        node: usize,
        width: Option<f32>,
    ) -> Option<()> {
        let width = width
            .filter(|w| w.is_finite() && *w < 1.)
            .map(|w| w.max(node::MIN_FIGURE_WIDTH));
        self.set_figure_number(page, node, LOCAL, "width", width)
    }

    /// Records the loaded picture's shape so layout can reserve it; not an undo step.
    pub fn set_figure_aspect(&mut self, page: BlockId, node: usize, aspect: f32) -> Option<()> {
        (aspect.is_finite() && aspect > 0.).then_some(())?;
        self.set_figure_number(page, node, LAYOUT, "aspect", Some(aspect))
    }

    fn set_figure_number(
        &mut self,
        page: BlockId,
        node: usize,
        origin: &'static str,
        key: &str,
        value: Option<f32>,
    ) -> Option<()> {
        self.edit_as(page, origin, |txn, v| {
            let n = v.nodes.get(node)?;
            let Kind::Figure { width, aspect, .. } = &n.kind else {
                return None;
            };
            let old = if key == "width" { *width } else { *aspect };
            (old != value).then_some(())?;
            let map = v.map(txn, node)?;
            match value {
                Some(value) => {
                    map.insert(txn, key, Any::from(f64::from(value)));
                }
                None => {
                    map.remove(txn, key);
                }
            }
            Some(((), Sync::one(node, n.id)))
        })
    }

    /// `None` removes the key; a non-finite number is refused.
    pub fn set_node_style(
        &mut self,
        page: BlockId,
        node: usize,
        key: &str,
        value: Option<Prop>,
    ) -> Option<()> {
        self.edit(page, |txn, v| {
            v.nodes.get(node)?;
            if matches!(value, Some(Prop::Num(n)) if !n.is_finite()) {
                return None;
            }
            let m = v.map(txn, node)?;
            set_prop(txn, &m, &format!("{}{key}", node::STYLE), value.as_ref());
            Some(((), Sync::one(node, v.nodes[node].id)))
        })
    }

    pub fn set_node_line_spacing(
        &mut self,
        page: BlockId,
        node: usize,
        value: Option<crate::block::LineSpacing>,
    ) -> Option<()> {
        self.set_node_style(
            page,
            node,
            Node::LINE_SPACING,
            value.map(|spacing| Prop::Str(spacing.as_str().into())),
        )
    }

    pub fn set_col_style(
        &mut self,
        page: BlockId,
        node: usize,
        col: &str,
        key: &str,
        value: Option<Prop>,
    ) -> Option<()> {
        self.edit(page, |txn, v| {
            let Kind::Table(t) = &v.nodes.get(node)?.kind else {
                return None;
            };
            t.columns.iter().any(|c| c == col).then_some(())?;
            if matches!(value, Some(Prop::Num(n)) if !n.is_finite()) {
                return None;
            }
            let m = v.map(txn, node)?;
            set_prop(txn, &m, &crate::table::col_key(col, key), value.as_ref());
            Some(((), Sync::one(node, v.nodes[node].id)))
        })
    }

    /// Replaces the range with markdown: one inline paragraph merges into the current node, otherwise nodes are spliced in.
    pub fn paste_markdown(
        &mut self,
        page: BlockId,
        from: Pos,
        to: Pos,
        md: &str,
    ) -> Option<Pos> {
        self.paste_nodes(page, from, to, markdown::parse(md))
    }

    pub fn paste_nodes(
        &mut self,
        page: BlockId,
        from: Pos,
        to: Pos,
        mut data: Vec<NodeData>,
    ) -> Option<Pos> {
        for d in &mut data {
            Self::fresh_columns(&mut d.kind);
        }
        let color = self.node_colors(&data);
        self.edit(page, |txn, v| {
            let done = paste_in(txn, v, from, to, data)?;
            color.iter().for_each(|c| c.write(txn));
            Some(done)
        })
    }
}

impl Document {
    /// Runs `f` on the table node's shared map in one transaction; it must check before writing, since a `None` still commits what it wrote.
    pub(super) fn edit_table_node<R>(
        &mut self,
        page: BlockId,
        node: usize,
        f: impl FnOnce(&mut TransactionMut, &MapRef, &crate::table::Table) -> Option<R>,
    ) -> Option<R> {
        self.edit(page, |txn, v| {
            let Kind::Table(before) = &v.nodes.get(node)?.kind else {
                return None;
            };
            let m = v.map(txn, node)?;
            let r = f(txn, &m, before);
            Some((r, Sync::one(node, v.nodes[node].id)))
        })
        .flatten()
    }
}
