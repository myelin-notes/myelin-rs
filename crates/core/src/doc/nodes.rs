use std::collections::BTreeSet;

use super::*;
use crate::{
    markdown,
    node::{
        self, Kind, MarkEdit, Marks, NodeData, OBJECT, Pos, Prop, Props, embed, insert_node,
        mark_attrs, read_node, set_kind_fields, write_frag,
    },
};
use yrs::{
    Text,
    types::{AsPrelim, Attrs},
};

/// The cached nodes `at..at + removed` were replaced by `added` nodes now at `at`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Sync {
    pub at: usize,
    pub removed: usize,
    pub added: usize,
}

impl Sync {
    pub(super) fn one(at: usize) -> Self {
        Self {
            at,
            removed: 1,
            added: 1,
        }
    }

    /// `self` followed by `next`, which is in the coordinates `self` left behind.
    fn then(self, next: Self) -> Self {
        let lo = self.at.min(next.at);
        let hi_mid = (self.at + self.added).max(next.at + next.removed);
        let (hi_old, hi_new) = (
            hi_mid - self.added + self.removed,
            hi_mid - next.removed + next.added,
        );
        Self {
            at: lo,
            removed: hi_old - lo,
            added: hi_new - lo,
        }
    }
}

pub(super) struct View<'a> {
    pub arr: ArrayRef,
    pub nodes: &'a [Node],
    skips: &'a [u32],
}

impl View<'_> {
    /// Array index of cache index `i`; `nodes.len()` maps to the array's length.
    pub fn y(&self, i: usize) -> u32 {
        let mut y = i as u32;
        for s in self.skips {
            if *s <= y {
                y += 1;
            } else {
                break;
            }
        }
        y
    }

    pub fn map(&self, txn: &impl ReadTxn, i: usize) -> Option<MapRef> {
        match self.arr.get(txn, self.y(i))? {
            Out::YMap(m) => Some(m),
            _ => None,
        }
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
        return Some((from, Sync::one(a)));
    }
    if (na.kind.is_text() && !bound(na, from.at)) || (nb.kind.is_text() && !bound(nb, to.at)) {
        return None;
    }
    let b_text = nb.kind.is_text();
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
        if last > a {
            let (y0, y1) = (v.y(a + 1), v.y(last) + 1);
            v.arr.remove_range(txn, y0, y1 - y0);
        }
        Some((
            from,
            Sync {
                at: a,
                removed: last - a + 1,
                added: 1,
            },
        ))
    } else {
        if b_text {
            v.text(txn, b)?.remove_range(txn, 0, to.at as u32);
        }
        let (y0, y1) = (v.y(a), v.y(b));
        v.arr.remove_range(txn, y0, y1 - y0);
        Some((
            Pos { node: a, at: 0 },
            Sync {
                at: a,
                removed: b - a + 1,
                added: 1,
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
    insert_node(txn, &v.arr, v.y(at.node + 1), id, &tail, &n.style);
    Some((
        Pos {
            node: at.node + 1,
            at: 0,
        },
        Sync {
            at: at.node,
            removed: 1,
            added: 2,
        },
    ))
}

fn insert_all(
    txn: &mut TransactionMut,
    v: &View,
    at_arr: u32,
    at: usize,
    data: &[NodeData],
    first_style: &Props,
) -> Option<(Pos, Sync)> {
    let none = Props::new();
    for (k, d) in data.iter().enumerate() {
        insert_node(
            txn,
            &v.arr,
            at_arr + k as u32,
            Id::new(),
            d,
            if k == 0 { first_style } else { &none },
        );
    }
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
            added: data.len(),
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
    let deleted = done.map(|s| (caret, s));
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
    let (a, ya) = (caret.node, v.y(caret.node));
    let an = read_node(txn, v.arr.get(txn, ya)?)?;
    let join = |s: Sync, next: Sync| match done {
        Some(_) => s.then(next),
        None => next,
    };
    let sync0 = done.unwrap_or(Sync::one(a));
    if !an.kind.is_text() {
        let (pos, s) = insert_all(txn, v, ya, a, &data, &Vec::new())?;
        return Some((pos, join(sync0, s)));
    }
    let x = caret.at;
    if !bound(&an, x) {
        return None;
    }
    let ta = v.text(txn, a)?;
    let tail = an.data().slice(x, an.text.len());
    let one = |pos: Pos| Some((pos, join(sync0, Sync::one(a))));
    if data.len() == 1 && data[0].kind == Kind::Para {
        let f = data.remove(0).retarget(&an.kind);
        write_frag(txn, &ta, x, &f);
        return one(Pos {
            node: a,
            at: x + f.text.len(),
        });
    }
    let (kept, at_arr);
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
        (kept, at_arr) = (1, ya + 1);
    } else if x == 0 {
        v.arr.remove(txn, ya);
        (kept, at_arr) = (0, ya);
    } else {
        ta.remove_range(txn, x as u32, (an.text.len() - x) as u32);
        (kept, at_arr) = (1, ya + 1);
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
    let (end, _) = insert_all(txn, v, at_arr, a + kept, &data, &style)?;
    let caret = match joined {
        Some((i, off)) => Pos {
            node: a + kept + i,
            at: off,
        },
        None => end,
    };
    let s = Sync {
        at: a,
        removed: 1,
        added: kept + data.len(),
    };
    Some((caret, join(sync0, s)))
}

fn style_map(txn: &mut TransactionMut, m: &MapRef) -> MapRef {
    match m.get(txn, "style") {
        Some(Out::YMap(s)) => s,
        _ => m.insert(txn, "style", MapPrelim::default()),
    }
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

    pub(super) fn nodes_array(&self, layer: LayerId, page: BlockId) -> Option<ArrayRef> {
        match self
            .block_map(layer, page)?
            .get(&self.doc.transact(), "nodes")
        {
            Some(Out::YArray(a)) => Some(a),
            _ => None,
        }
    }

    /// Runs `f` in one transaction; it must check everything before it writes.
    pub(super) fn edit<R>(
        &mut self,
        page: BlockId,
        f: impl FnOnce(&mut TransactionMut, &View) -> Option<(R, Sync)>,
    ) -> Option<R> {
        if self.is_locked(&ElementHandle::Block(page)) {
            return None;
        }
        let (layer, _) = self.find_block(page)?;
        let arr = self.nodes_array(layer, page)?;
        self.enable_canvas_history();
        let out = {
            let p = page_of(&self.layers, layer, page)?;
            let skips = self.skips.get(&page).map_or(&[][..], Vec::as_slice);
            let v = View {
                arr,
                nodes: &p.nodes,
                skips,
            };
            f(&mut self.doc.transact_mut_with(LOCAL), &v)
        };
        let (r, s) = out?;
        self.resync(layer, page, s);
        Some(r)
    }

    fn resync(&mut self, layer: LayerId, page: BlockId, s: Sync) {
        let Some(arr) = self.nodes_array(layer, page) else {
            return;
        };
        let txn = self.doc.transact();
        let fresh: Option<Vec<Node>> = (s.at..s.at + s.added)
            .map(|i| arr.get(&txn, i as u32).and_then(|v| read_node(&txn, v)))
            .collect();
        drop(txn);
        let ok = !self.skips.contains_key(&page)
            && page_of(&self.layers, layer, page)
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

    pub(super) fn reread_all(&mut self, layer: LayerId, page: BlockId) -> bool {
        let Some(arr) = self.nodes_array(layer, page) else {
            return false;
        };
        let (mut nodes, skipped) = node::read_nodes(&self.doc.transact(), &arr);
        if skipped.is_empty() {
            self.skips.remove(&page);
        } else {
            self.skips.insert(page, skipped);
        }
        let Some(p) = page_of_mut(&mut self.layers, layer, page) else {
            return false;
        };
        stamp(&mut self.node_rev, &p.nodes, &mut nodes);
        let changed = p.nodes != nodes;
        p.nodes = nodes;
        self.blocks_rev += changed as u64;
        changed
    }

    /// Re-reads just the nodes at these array indices; false when the cache and the array no longer line up.
    pub(super) fn reread_some(
        &mut self,
        layer: LayerId,
        page: BlockId,
        idx: &BTreeSet<usize>,
    ) -> bool {
        let Some(arr) = self.nodes_array(layer, page) else {
            return false;
        };
        let txn = self.doc.transact();
        let aligned = !self.skips.contains_key(&page)
            && page_of(&self.layers, layer, page)
                .is_some_and(|p| p.nodes.len() == arr.len(&txn) as usize);
        let fresh: Option<Vec<(usize, Node)>> = aligned
            .then(|| {
                idx.iter()
                    .map(|i| {
                        Some((
                            *i,
                            arr.get(&txn, *i as u32).and_then(|v| read_node(&txn, v))?,
                        ))
                    })
                    .collect()
            })
            .flatten();
        drop(txn);
        let (Some(fresh), Some(p)) = (fresh, page_of_mut(&mut self.layers, layer, page)) else {
            return false;
        };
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
            Some((
                Pos {
                    node: at.node,
                    at: at.at + s.len(),
                },
                Sync::one(at.node),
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
            let y = v.y(node);
            v.arr.remove(txn, y);
            Some((
                Pos {
                    node: node - 1,
                    at: prev.text.len(),
                },
                Sync {
                    at: node - 1,
                    removed: 2,
                    added: 1,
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
            if n.kind.is_text() && kind.is_text() {
                let m = v.map(txn, node)?;
                if n.kind.is_rich() != kind.is_rich() {
                    let t = v.text(txn, node)?;
                    t.remove_range(txn, 0, n.text.len() as u32);
                    write_frag(txn, &t, 0, &n.data().retarget(&kind));
                }
                set_kind_fields(txn, &m, &kind);
            } else {
                let y = v.y(node);
                v.arr.remove(txn, y);
                insert_node(txn, &v.arr, y, n.id, &NodeData::new(kind.clone()), &n.style);
            }
            Some(((), Sync::one(node)))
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
                v.text(txn, i)?
                    .format(txn, s as u32, (e - s) as u32, edit.attrs());
                any = true;
            }
            any.then_some((
                (),
                Sync {
                    at: from.node,
                    removed: to.node - from.node + 1,
                    added: to.node - from.node + 1,
                },
            ))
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
                Sync::one(at.node),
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
                Sync::one(at.node),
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
            Some(((), Sync::one(node)))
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
        self.edit(page, |txn, v| {
            (index <= v.nodes.len()).then_some(())?;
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
            insert_node(txn, &v.arr, v.y(index), id, &d, &Vec::new());
            Some((
                index,
                Sync {
                    at: index,
                    removed: 0,
                    added: 1,
                },
            ))
        })
    }

    pub fn remove_node(&mut self, page: BlockId, index: usize) -> Option<()> {
        self.edit(page, |txn, v| {
            (index < v.nodes.len()).then_some(())?;
            v.arr.remove(txn, v.y(index));
            Some((
                (),
                Sync {
                    at: index,
                    removed: 1,
                    added: 0,
                },
            ))
        })
    }

    // ponytail: a move recreates the node under its id, so edits made to it concurrently with the move are lost; yrs has no array move yet.
    /// `to` is the node's index after the move.
    pub fn move_node(&mut self, page: BlockId, from: usize, to: usize) -> Option<()> {
        self.edit(page, |txn, v| {
            (from < v.nodes.len() && to < v.nodes.len() && to != from).then_some(())?;
            // A deep copy of the raw map keeps fields this version does not read.
            let copy = v.map(txn, from)?.as_prelim(txn);
            let yf = v.y(from);
            v.arr.remove(txn, yf);
            let at = if to == v.nodes.len() - 1 {
                v.arr.len(txn)
            } else {
                let o = if to < from { to } else { to + 1 };
                let yo = v.y(o);
                yo - u32::from(yf < yo)
            };
            v.arr.insert(txn, at, copy);
            let (lo, hi) = (from.min(to), from.max(to));
            Some((
                (),
                Sync {
                    at: lo,
                    removed: hi - lo + 1,
                    added: hi - lo + 1,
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
            Some(((), Sync::one(node)))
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
        self.edit(page, |txn, v| {
            v.nodes
                .get(node)
                .filter(|n| matches!(n.kind, Kind::Figure { .. }))?;
            set_kind_fields(
                txn,
                &v.map(txn, node)?,
                &Kind::Figure {
                    src: src.into(),
                    alt: alt.into(),
                    caption: caption.into(),
                },
            );
            Some(((), Sync::one(node)))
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
            let holder = style_map(txn, &m);
            set_prop(txn, &holder, key, value.as_ref());
            Some(((), Sync::one(node)))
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
            let styles = match m.get(txn, "col_style") {
                Some(Out::YMap(s)) => s,
                _ => m.insert(txn, "col_style", MapPrelim::default()),
            };
            let holder = match styles.get(txn, col) {
                Some(Out::YMap(h)) => h,
                _ => styles.insert(txn, col, MapPrelim::default()),
            };
            set_prop(txn, &holder, key, value.as_ref());
            Some(((), Sync::one(node)))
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
        self.edit(page, |txn, v| paste_in(txn, v, from, to, data))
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
            Some((r, Sync::one(node)))
        })
        .flatten()
    }
}
