use super::*;
use crate::anchor::{BlockAnchor, Placement, Slot};
use yrs::{Assoc, IndexedSequence};

impl Document {
    pub fn origins(&self) -> &HashMap<Id, [f32; 2]> {
        &self.origins
    }

    /// Frame-local origin of an anchored element's coordinates; zero until the editor has laid its page out.
    pub fn origin(&self, id: Id) -> [f32; 2] {
        self.origins.get(&id).copied().unwrap_or_default()
    }

    fn frame_rect(&self, page: BlockId) -> Option<[f32; 4]> {
        match self.find_block(page)? {
            (
                _,
                Block {
                    kind: BlockKind::Page(_),
                    rect,
                    ..
                },
            ) => Some(*rect),
            _ => None,
        }
    }

    /// World position of an anchored ink's origin, and the ink.
    pub(super) fn ink_origin(&self, page: BlockId, id: Id) -> Option<([f32; 2], &Ink)> {
        let (
            _,
            Block {
                kind: BlockKind::Page(p),
                rect,
                ..
            },
        ) = self.find_block(page)?
        else {
            return None;
        };
        let o = self.origin(id);
        Some((
            [rect[0] + o[0], rect[1] + o[1]],
            p.ink.iter().find(|i| i.id == id)?,
        ))
    }

    /// An anchored stroke by its page and id.
    pub fn ink(&self, page: BlockId, id: Id) -> Option<&Ink> {
        self.ink_origin(page, id).map(|o| o.1)
    }

    /// World position of an anchored block's origin.
    pub(super) fn anchor_origin(&self, id: BlockId) -> Option<[f32; 2]> {
        let f = self.frame_rect(self.find_block(id)?.1.anchor.as_ref()?.frame)?;
        let o = self.origin(id);
        Some([f[0] + o[0], f[1] + o[1]])
    }

    pub(super) fn anchored_blocks(&self, frame: BlockId) -> Vec<BlockId> {
        self.layers
            .iter()
            .flat_map(|l| &l.blocks)
            .filter(|b| b.anchor.as_ref().is_some_and(|a| a.frame == frame))
            .map(|b| b.id)
            .collect()
    }

    /// Recomputes the world rect of every anchored block from its frame and origin.
    pub(super) fn relocate(&mut self) {
        if !self
            .layers
            .iter()
            .flat_map(|l| &l.blocks)
            .any(|b| b.anchor.is_some())
        {
            return;
        }
        let frames: HashMap<BlockId, [f32; 2]> = self
            .layers
            .iter()
            .flat_map(|l| &l.blocks)
            .filter(|b| matches!(b.kind, BlockKind::Page(_)))
            .map(|b| (b.id, [b.rect[0], b.rect[1]]))
            .collect();
        for b in self.layers.iter_mut().flat_map(|l| &mut l.blocks) {
            let Some(a) = &b.anchor else { continue };
            let (Some(f), o) = (
                frames.get(&a.frame),
                self.origins.get(&b.id).copied().unwrap_or_default(),
            ) else {
                continue;
            };
            (b.rect[0], b.rect[1]) = (f[0] + o[0] + a.d[0], f[1] + o[1] + a.d[1]);
        }
    }

    /// Stores the editor's resolved origins of anchored elements; true when any moved.
    pub fn set_origins(&mut self, origins: &[(Id, [f32; 2])]) -> bool {
        let mut changed = false;
        for &(id, o) in origins {
            changed |= self.origins.insert(id, o) != Some(o);
        }
        if changed {
            self.relocate();
        }
        changed
    }

    /// The page an element hangs in and whether it makes space; `None` when it is not anchored.
    pub fn anchored(&self, e: &ElementHandle) -> Option<(BlockId, bool)> {
        match e {
            ElementHandle::Stroke { .. } => None,
            ElementHandle::Ink { page, id } => {
                Some((*page, self.ink_origin(*page, *id)?.1.place.makes_space))
            }
            ElementHandle::Block(id) => self
                .find_block(*id)?
                .1
                .anchor
                .as_ref()
                .map(|a| (a.frame, a.place.makes_space)),
        }
    }

    /// A node boundary that follows the nodes through edits: `node == nodes.len()` is after the last. `after` ties it to the node at `node` rather than the one before.
    pub fn page_anchor(&self, id: BlockId, node: usize, after: bool) -> Option<Anchor> {
        let (layer, _) = self.find_block(id)?;
        let arr = self.nodes_array(layer, id)?;
        let p = page_of(&self.layers, layer, id)?;
        (node <= p.nodes.len()).then_some(())?;
        let y = self.skips.get(&id).map_or(node, |s| {
            s.iter()
                .fold(node, |y, k| y + usize::from(*k as usize <= y))
        });
        let assoc = if after { Assoc::After } else { Assoc::Before };
        arr.sticky_index(&self.doc.transact(), u32::try_from(y).ok()?, assoc)
            .map(Anchor)
    }

    /// The node index an anchor sits at; a deleted node collapses to where it was.
    pub fn page_resolve(&self, id: BlockId, a: &Anchor) -> Option<usize> {
        self.find_block(id)?;
        let at = a.0.get_offset(&self.doc.transact())?.index as usize;
        Some(
            at - self
                .skips
                .get(&id)
                .map_or(0, |s| s.iter().filter(|k| (**k as usize) < at).count()),
        )
    }

    fn resolve(&self, page: BlockId, pos: &Anchor, len: usize) -> usize {
        // Deleted nodes collapse to where they were; only a position that cannot be found at all falls back to the start.
        self.page_resolve(page, pos).map_or(0, |o| o.min(len))
    }

    /// The elements anchored to `page` with their node indices resolved, ink first then blocks by id.
    pub fn page_slots(&self, page: BlockId) -> Vec<Slot> {
        let Some((
            _,
            Block {
                kind: BlockKind::Page(p),
                ..
            },
        )) = self.find_block(page)
        else {
            return Vec::new();
        };
        let len = p.nodes.len();
        let gap =
            |place: &Placement, h: f32| place.makes_space.then_some(h + place.space_before);
        let ink = p.ink.iter().map(|i| Slot {
            id: i.id,
            node: self.resolve(page, &i.place.pos, len),
            gap: gap(&i.place, i.height()),
        });
        let blocks = self.layers.iter().flat_map(|l| &l.blocks).filter_map(|b| {
            let a = b.anchor.as_ref().filter(|a| a.frame == page)?;
            Some(Slot {
                id: b.id,
                node: self.resolve(page, &a.place.pos, len),
                gap: gap(&a.place, b.rect[3]),
            })
        });
        ink.chain(blocks).collect()
    }

    /// `page_slots` of every page that has anchored elements.
    pub fn all_slots(&self) -> HashMap<BlockId, Vec<Slot>> {
        let mut frames: HashSet<BlockId> = self
            .layers
            .iter()
            .flat_map(|l| &l.blocks)
            .filter_map(|b| b.anchor.as_ref().map(|a| a.frame))
            .collect();
        frames.extend(
            self.layers
                .iter()
                .flat_map(|l| &l.blocks)
                .filter(|b| matches!(&b.kind, BlockKind::Page(p) if !p.ink.is_empty()))
                .map(|b| b.id),
        );
        frames
            .into_iter()
            .map(|f| (f, self.page_slots(f)))
            .filter(|(_, s)| !s.is_empty())
            .collect()
    }

    pub(super) fn hit_ink(
        &self,
        b: &Block,
        world: [f32; 2],
        tol: f32,
    ) -> Option<ElementHandle> {
        let BlockKind::Page(p) = &b.kind else {
            return None;
        };
        p.ink.iter().rev().find_map(|i| {
            let o = self.origin(i.id);
            let q = [world[0] - b.rect[0] - o[0], world[1] - b.rect[1] - o[1]];
            let near = q[0] >= i.bounds[0] - tol
                && q[0] <= i.bounds[2] + tol
                && q[1] >= i.bounds[1] - tol
                && q[1] <= i.bounds[3] + tol;
            (near && stroke::hits(&i.points, q, tol)).then_some(ElementHandle::Ink {
                page: b.id,
                id: i.id,
            })
        })
    }

    fn ink_map(&self, page: BlockId) -> Option<MapRef> {
        let (layer, _) = self.find_block(page)?;
        match self
            .block_map(layer, page)?
            .get(&self.doc.transact(), "ink")
        {
            Some(Out::YMap(m)) => Some(m),
            _ => None,
        }
    }

    fn ink_mut(&mut self, page: BlockId, id: Id) -> Option<&mut Ink> {
        let (layer, _) = self.find_block(page)?;
        self.page_mut(layer, page)?
            .ink
            .iter_mut()
            .find(|i| i.id == id)
    }

    pub(super) fn set_ink_points(&mut self, page: BlockId, id: Id, points: Vec<[u32; 2]>) {
        let Some(m) = self.ink_map(page) else { return };
        let Some(Out::YMap(e)) = m.get(&self.doc.transact(), &id.to_string()) else {
            return;
        };
        e.insert(&mut self.doc.transact_mut(), "points", blob_bytes(&points));
        if let Some(i) = self.ink_mut(page, id) {
            (i.bounds, i.points) = (stroke::bounds(&points), points);
            self.blocks_rev += 1;
        }
    }

    pub fn recolor_ink(&mut self, page: BlockId, id: Id, color: u8) {
        let Some(ink) = self.ink(page, id) else {
            return;
        };
        let points = ink
            .points
            .iter()
            .map(|w| {
                let (p, old, cont) = stroke::unpack(*w);
                stroke::pack(p, stroke::recolor(old, color), cont)
            })
            .collect();
        self.set_ink_points(page, id, points);
    }

    pub fn remove_ink(&mut self, page: BlockId, id: Id) {
        if let Some(m) = self.ink_map(page) {
            m.remove(&mut self.doc.transact_mut(), &id.to_string());
        }
        if let Some((layer, _)) = self.find_block(page)
            && let Some(p) = self.page_mut(layer, page)
        {
            p.ink.retain(|i| i.id != id);
        }
        self.origins.remove(&id);
        self.blocks_rev += 1;
    }

    /// Adds a world-space stroke to `page` above node `node`, its points made relative to `origin` (frame-local).
    pub fn add_anchored_stroke(
        &mut self,
        page: BlockId,
        world: &[[u32; 2]],
        node: usize,
        origin: [f32; 2],
        makes_space: bool,
        space_before: f32,
    ) -> Option<ElementHandle> {
        let (
            layer,
            Block {
                kind: BlockKind::Page(_),
                rect,
                ..
            },
        ) = self.find_block(page)?
        else {
            return None;
        };
        let at = [rect[0] + origin[0], rect[1] + origin[1]];
        let points: Vec<[u32; 2]> = world
            .iter()
            .map(|w| {
                let (p, color, cont) = stroke::unpack(*w);
                stroke::pack([p[0] - at[0], p[1] - at[1], p[2]], color, cont)
            })
            .collect();
        let place = Placement {
            pos: self.page_anchor(page, node, true)?,
            space_before,
            makes_space,
        };
        let map = self.block_map(layer, page)?;
        let id = self.new_id();
        let fields = place
            .fields()
            .into_iter()
            .map(|(k, v)| (k, In::from(v)))
            .chain([("points", In::from(blob_bytes(&points)))]);
        let mut txn = self.doc.transact_mut();
        let ink = match map.get(&txn, "ink") {
            Some(Out::YMap(m)) => m,
            _ => map.insert(&mut txn, "ink", MapPrelim::default()),
        };
        ink.insert(&mut txn, id.to_string(), MapPrelim::from_iter(fields));
        drop(txn);
        let bounds = stroke::bounds(&points);
        self.page_mut(layer, page)?.ink.push(Ink {
            id,
            place,
            points,
            bounds,
        });
        self.origins.insert(id, origin);
        self.blocks_rev += 1;
        Some(ElementHandle::Ink { page, id })
    }

    // ponytail: anchoring a stroke is two transactions (add to the page, remove from the layer); batch them if remote peers must see them atomically.
    /// Hangs `e` in `page`'s flow above node `node`, keeping its world position; `origin` is the frame-local point its coordinates become relative to.
    /// A space-making element's `space_before` is its distance below `origin`.
    pub fn anchor(
        &mut self,
        e: &ElementHandle,
        page: BlockId,
        node: usize,
        origin: [f32; 2],
        makes_space: bool,
    ) -> Option<ElementHandle> {
        let frame = self.frame_rect(page)?;
        let bounds = self.bounds(e)?;
        let space_before = if makes_space {
            (bounds[1] - frame[1] - origin[1]).max(0.0)
        } else {
            0.0
        };
        match e {
            ElementHandle::Stroke { layer, index } => {
                let world = self.stroke(*layer, *index)?;
                let h = self.add_anchored_stroke(
                    page,
                    &world,
                    node,
                    origin,
                    makes_space,
                    space_before,
                )?;
                self.remove_stroke(*layer, *index);
                Some(h)
            }
            ElementHandle::Ink { .. } => {
                let h = self.unanchor(e)?;
                self.anchor(&h, page, node, origin, makes_space)
            }
            ElementHandle::Block(id) => {
                let (layer, el) = self.find_block(*id)?;
                if matches!(el.kind, BlockKind::Page(_)) || *id == page {
                    return None;
                }
                let place = Placement {
                    pos: self.page_anchor(page, node, true)?,
                    space_before,
                    makes_space,
                };
                let d = [
                    bounds[0] - frame[0] - origin[0],
                    bounds[1] - frame[1] - origin[1],
                ];
                let map = self.block_map(layer, *id)?;
                let mut txn = self.doc.transact_mut();
                for (k, v) in place.fields().into_iter().chain([
                    ("frame", Any::from(page.to_string())),
                    ("x", Any::from(f64::from(d[0]))),
                    ("y", Any::from(f64::from(d[1]))),
                ]) {
                    map.insert(&mut txn, k, v);
                }
                drop(txn);
                let el = self
                    .layers
                    .iter_mut()
                    .flat_map(|l| &mut l.blocks)
                    .find(|b| b.id == *id)?;
                el.anchor = Some(BlockAnchor {
                    frame: page,
                    place,
                    d,
                });
                self.origins.insert(*id, origin);
                self.blocks_rev += 1;
                Some(e.clone())
            }
        }
    }

    /// Releases an anchored element where it stands: ink becomes a stroke on its page's layer.
    pub fn unanchor(&mut self, e: &ElementHandle) -> Option<ElementHandle> {
        match e {
            ElementHandle::Stroke { .. } => None,
            ElementHandle::Ink { page, id } => {
                let layer = self.find_block(*page)?.0;
                let ([ox, oy], ink) = self.ink_origin(*page, *id)?;
                let world: Vec<[u32; 2]> = ink
                    .points
                    .iter()
                    .map(|w| {
                        let (p, color, cont) = stroke::unpack(*w);
                        stroke::pack([p[0] + ox, p[1] + oy, p[2]], color, cont)
                    })
                    .collect();
                self.remove_ink(*page, *id);
                self.add_stroke(layer, &world);
                Some(ElementHandle::Stroke {
                    layer,
                    index: self.layers.iter().find(|l| l.id == layer)?.strokes() - 1,
                })
            }
            ElementHandle::Block(id) => {
                let (layer, el) = self.find_block(*id)?;
                el.anchor.as_ref()?;
                let rect = el.rect;
                let map = self.block_map(layer, *id)?;
                let mut txn = self.doc.transact_mut();
                for k in ["frame", "pos", "space_before", "makes_space"] {
                    map.remove(&mut txn, k);
                }
                for (k, v) in block::rect_fields(rect).into_iter().take(2) {
                    map.insert(&mut txn, k, v);
                }
                drop(txn);
                self.layers
                    .iter_mut()
                    .flat_map(|l| &mut l.blocks)
                    .find(|b| b.id == *id)?
                    .anchor = None;
                self.origins.remove(id);
                self.blocks_rev += 1;
                Some(e.clone())
            }
        }
    }
}
