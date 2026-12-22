use super::*;
use crate::{
    anchor::{BlockAnchor, BlockAnchorTarget, PdfAnchor, Placement, PreviousInkLocation, Slot},
    transform::Transform,
};
use std::cell::OnceCell;
use yrs::{Assoc, IndexedSequence};

fn mapped_points(points: &[[u32; 2]], map: crate::transform::Affine) -> Option<Vec<[u32; 2]>> {
    let body = map.override_record(&stroke::sample_bytes(points))?;
    match stroke::Body::parse(&body)?.line()? {
        stroke::Geometry::Packed(words) => Some(words),
        stroke::Geometry::Wide(_) => None,
    }
}

impl Document {
    pub fn origins(&self) -> &HashMap<Id, [f32; 2]> {
        &self.origins
    }

    /// Frame-local origin of an anchored element's coordinates; zero until the editor has laid its page out.
    pub fn origin(&self, id: Id) -> [f32; 2] {
        self.origins.get(&id).copied().unwrap_or_default()
    }

    pub(super) fn frame_rect(&self, page: BlockId) -> Option<[f32; 4]> {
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
        // Projected ink is sorted by (order, id), which its placement names.
        let sorted = match self.registered_ink.get(&id).map(|entry| &entry.placement) {
            Some(page_ink::AttachedInk::Text(place)) => p
                .ink
                .binary_search_by_key(&(place.order, id), |i| (i.order, i.id))
                .ok()
                .map(|at| &p.ink[at]),
            _ => None,
        };
        Some((
            [rect[0] + o[0], rect[1] + o[1]],
            sorted.or_else(|| p.ink.iter().find(|i| i.id == id))?,
        ))
    }

    /// An anchored stroke by its page and id.
    pub fn ink(&self, page: BlockId, id: Id) -> Option<&Ink> {
        self.ink_origin(page, id).map(|o| o.1)
    }

    /// Maps world into the layout space of the transformed frame `id` hangs in.
    pub(super) fn anchor_inverse(&self, id: BlockId) -> Option<crate::transform::Affine> {
        let frame = self.find_block(id)?.1.anchor.as_ref()?.frame;
        self.frame_affine(frame)?.inverse()
    }

    /// Layout position of an anchored block's origin.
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

        // A transformed frame carries its dependents' positions with it, not their sizes.
        let turned: HashMap<BlockId, crate::transform::Affine> = self
            .layers
            .iter()
            .flat_map(|l| &l.blocks)
            .filter(|b| b.kind.is_background())
            .filter_map(|b| Some((b.id, b.affine()?)))
            .collect();
        let pdf: HashMap<_, _> = self
            .layers
            .iter()
            .flat_map(|l| &l.blocks)
            .filter_map(|b| {
                let anchor = b.anchor.as_ref()?;
                let BlockAnchorTarget::Pdf(target) = anchor.target else {
                    return None;
                };
                let rect = self
                    .pdf_page_rect(anchor.frame, target.page)
                    .and_then(|([x, y, _, _], scale)| {
                        let rect = [
                            x + target.point[0] * scale,
                            y + target.point[1] * scale,
                            target.world[2] * (scale / target.reference_scale),
                            target.world[3] * (scale / target.reference_scale),
                        ];
                        let mut rect = rect;
                        if let Some(affine) = turned.get(&anchor.frame) {
                            [rect[0], rect[1]] = affine.apply([rect[0], rect[1]]);
                        }
                        rect.iter().all(|v| v.is_finite()).then_some(rect)
                    })
                    .unwrap_or(target.world);
                Some((b.id, rect))
            })
            .collect();
        for b in self.layers.iter_mut().flat_map(|l| &mut l.blocks) {
            if let Some(rect) = pdf.get(&b.id) {
                b.rect = *rect;
                continue;
            }
            let Some(a) = &b.anchor else { continue };
            let [x, y] = if let Some(frame) = frames.get(&a.frame) {
                let origin = self.origins.get(&b.id).copied().unwrap_or_default();
                let at = [frame[0] + origin[0] + a.d[0], frame[1] + origin[1] + a.d[1]];
                turned.get(&a.frame).map_or(at, |affine| affine.apply(at))
            } else {
                a.fallback
            };
            (b.rect[0], b.rect[1]) = (x, y);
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
                if self.pdf_ink_target(*page, *id).is_some() {
                    Some((*page, false))
                } else {
                    Some((*page, self.ink_origin(*page, *id)?.1.place.makes_space))
                }
            }
            ElementHandle::Block(id) => self
                .find_block(*id)?
                .1
                .anchor
                .as_ref()
                .map(|a| (a.frame, a.text().is_some_and(|p| p.makes_space))),
        }
    }

    /// A boundary tied to a node: `node == nodes.len()` is after the last. `after` ties it to the node at `node` rather than the one before.
    pub fn page_anchor(&self, id: BlockId, node: usize, after: bool) -> Option<Anchor> {
        let (layer, _) = self.find_block(id)?;
        let (order, records) = self.node_storage(layer, id)?;
        let p = page_of(&self.layers, layer, id)?;
        (node <= p.nodes.len()).then_some(())?;
        let target = if after {
            p.nodes.get(node)
        } else {
            node.checked_sub(1).map(|i| &p.nodes[i])
        }
        .map(|n| n.id);
        let txn = self.doc.transact();
        let sticky = target.and_then(|target| {
            let at = placement::marker_at(&txn, &order, &records, target)?;
            let (index, assoc) = if after {
                (at, Assoc::After)
            } else {
                (at + 1, Assoc::Before)
            };
            order.sticky_index(&txn, index, assoc)
        });
        Some(Anchor {
            node: target,
            sticky,
            trailing: !after,
        })
    }

    /// The node index an anchor sits at; a deleted node collapses to where it was. `None` until its node has arrived.
    pub fn page_resolve(&self, id: BlockId, a: &Anchor) -> Option<usize> {
        let p = page_of(&self.layers, self.find_block(id)?.0, id)?;
        self.boundary(id, a, p.nodes.len(), &OnceCell::new(), |node| {
            p.nodes.iter().position(|n| n.id == node)
        })
    }

    fn boundary(
        &self,
        page: BlockId,
        a: &Anchor,
        len: usize,
        placed: &OnceCell<Vec<u32>>,
        index_of: impl FnOnce(Id) -> Option<usize>,
    ) -> Option<usize> {
        let Some(node) = a.node else {
            return Some(if a.trailing { 0 } else { len });
        };
        if let Some(i) = index_of(node) {
            return Some(i + usize::from(a.trailing));
        }
        let sticky = a.sticky.as_ref()?;
        let txn = self.doc.transact();
        let id = sticky.id()?;
        // An unknown marker has not arrived; a known one outside this array collapses to the start.
        (txn.state_vector().get(&id.client) > id.clock).then_some(())?;
        let (order, records) = self.node_storage(self.find_block(page)?.0, page)?;
        let Some(offset) = sticky
            .get_offset_unredone(&txn)
            .filter(|o| std::ptr::eq(o.branch.as_ref(), order.as_ref()))
        else {
            return Some(0);
        };
        let placed = placed.get_or_init(|| {
            placement::ordered(&txn, &order, &records)
                .into_iter()
                .filter_map(|(_, at, _)| at)
                .collect()
        });
        Some(placed.partition_point(|at| *at < offset.index).min(len))
    }

    /// Whether text ink can be placed: its node is here, or was and is now deleted.
    pub(super) fn anchor_resolves(txn: &impl ReadTxn, page: &MapRef, a: &Anchor) -> bool {
        let Some(node) = a.node else { return true };
        block::node_storage(txn, page).is_some_and(|(_, records)| {
            records.contains_key(txn, &node.to_string())
                || a.sticky
                    .as_ref()
                    .and_then(|s| s.id())
                    .is_some_and(|id| txn.state_vector().get(&id.client) > id.clock)
        })
    }

    /// The elements anchored to `page` with their node indices resolved, ink first then blocks in layer order.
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
        let (index, placed) = (OnceCell::new(), OnceCell::new());
        let resolve = |pos: &Anchor| {
            self.boundary(page, pos, len, &placed, |node| {
                index
                    .get_or_init(|| {
                        p.nodes
                            .iter()
                            .enumerate()
                            .map(|(i, n)| (n.id, i))
                            .collect::<HashMap<_, _>>()
                    })
                    .get(&node)
                    .copied()
            })
            // Only a node that has not arrived is unknown; its element waits at the start.
            .map_or(0, |i| i.min(len))
        };
        let slot = |id, place: &Placement, height: f32| {
            let shared = place.shared.as_deref().filter(|_| place.makes_space);
            Slot {
                id,
                node: resolve(&place.pos),
                gap: shared
                    .map(|s| s.height)
                    .or_else(|| place.makes_space.then_some(height + place.space_before)),
                shared: shared.map(|s| s.id),
            }
        };
        let ink = p.ink.iter().map(|i| slot(i.id, &i.place, i.height()));
        let blocks = self.layers.iter().flat_map(|l| &l.blocks).filter_map(|b| {
            let a = b.anchor.as_ref().filter(|a| a.frame == page)?;
            let height = b.visual_bounds().map_or(b.rect[3], |v| v[3]);
            Some(slot(b.id, a.text()?, height))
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
            (near && i.hits(q, tol)).then_some(ElementHandle::Ink {
                page: b.id,
                id: i.id,
            })
        })
    }

    pub(super) fn ink_map(&self, page: BlockId) -> Option<MapRef> {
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
        if self.is_locked(&ElementHandle::Ink { page, id }) {
            return;
        }
        let points = stroke::Geometry::Packed(points);
        self.set_ink_geometry(page, id, points);
    }

    pub(super) fn set_ink_geometry(&mut self, page: BlockId, id: Id, points: stroke::Geometry) {
        let stroke::Geometry::Packed(points) = points else {
            return;
        };
        let Some(m) = self.ink_map(page) else { return };
        let Some(Out::YMap(e)) = m.get(&self.doc.transact(), &id.to_string()) else {
            return;
        };
        let color = points
            .first()
            .and_then(|w| self.color_entry(stroke::unpack(*w).1));
        let mut txn = self.doc.transact_mut_with(LOCAL);
        if let Some(color) = &color {
            color.write(&mut txn);
        }
        e.insert(&mut txn, "points", blob_bytes(&points));
        drop(txn);
        if let Some(i) = self.ink_mut(page, id) {
            (i.bounds, i.points) = (stroke::bounds(&points), points);
            self.blocks_rev += 1;
        }
    }

    pub fn recolor_ink(&mut self, page: BlockId, id: Id, color: u8) {
        if self.is_locked(&ElementHandle::Ink { page, id })
            || self.recolor_registered_ink(page, id, color)
        {
            return;
        }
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
        if self.is_locked(&ElementHandle::Ink { page, id }) {
            return;
        }
        if self.registered_ink_visible(page, id) {
            let mut txn = self.doc.transact_mut_with(CUT);
            self.dead_page_ink(&mut txn, id);
            drop(txn);
            self.origins.remove(&id);
            self.project_pending();
            return;
        }
        if let Some(m) = self.ink_map(page) {
            m.remove(&mut self.doc.transact_mut_with(LOCAL), &id.to_string());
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
        self.insert_ink(
            Id::new(),
            page,
            &stroke::Geometry::Packed(world.to_vec()),
            node,
            origin,
            makes_space,
            space_before,
        )
    }

    pub fn add_anchored_stroke_geometry(
        &mut self,
        page: BlockId,
        world: &impl stroke::Record,
        node: usize,
        origin: [f32; 2],
    ) -> Option<ElementHandle> {
        self.insert_ink(Id::new(), page, world, node, origin, false, 0.)
    }

    fn insert_ink(
        &mut self,
        id: Id,
        page: BlockId,
        world: &impl stroke::Record,
        node: usize,
        origin: [f32; 2],
        makes_space: bool,
        space_before: f32,
    ) -> Option<ElementHandle> {
        if self.is_locked(&ElementHandle::Block(page)) {
            return None;
        }
        let frame = self.frame_rect(page)?;
        let layer = self.find_block(page)?.0;
        let owner = self.owner(layer, page);
        let place = Placement {
            pos: self.page_anchor(page, node, true)?,
            space_before,
            makes_space,
            shared: None,
        };
        let displacement = [-frame[0] - origin[0], -frame[1] - origin[1]];
        let body = world.record();
        stroke::Body::parse(&body)?.display(None)?.mapped(
            |[x, y, r]| [x + displacement[0], y + displacement[1], r],
            None,
        )?;
        let placement = self.prepare_page_ink(
            page,
            id,
            PreviousInkLocation::Layer(layer),
            place,
            displacement,
            [0.; 2],
            1.,
        )?;
        let color = stroke::first_color(&body).and_then(|color| self.color_entry(color));
        let mut txn = self.doc.transact_mut_with(CUT);
        if let Some(color) = &color {
            color.write(&mut txn);
        }
        self.write_page_ink(&mut txn, owner, page, id, &body, placement)?;
        drop(txn);
        self.origins.insert(id, origin);
        self.project_pending();
        Some(ElementHandle::Ink { page, id })
    }

    fn prepare_ink(
        &self,
        page: BlockId,
        id: Id,
        points: &[[u32; 2]],
        shift: [f32; 2],
        place: Placement,
    ) -> Option<(LayerId, MapRef, Ink)> {
        let (layer, _) = self.find_block(page)?;
        let p = page_of(&self.layers, layer, page)?;
        let order = match p.ink.iter().find(|i| i.id == id) {
            Some(ink) => ink.order,
            None => p
                .ink
                .last()
                .map_or(Some(0), |ink| ink.order.checked_add(1))?,
        };
        let points = Self::translate_ink(points, shift)?;
        let bounds = stroke::bounds(&points);
        Some((
            layer,
            self.block_map(layer, page)?,
            Ink {
                id,
                order,
                place,
                points,
                wide: Vec::new(),
                bounds,
            },
        ))
    }

    pub(super) fn translate_ink(points: &[[u32; 2]], shift: [f32; 2]) -> Option<Vec<[u32; 2]>> {
        if points.len() < 2 {
            return None;
        }
        let transform = Transform::new(shift, [1.; 2], 0.)?;
        points
            .iter()
            .map(|&word| {
                let ([x, y, r], color, cont) = stroke::unpack(word);
                let at = transform.to_world([x, y])?;
                at.iter()
                    .all(|v| (-2097152.0..2097152.0).contains(&(v * 16.).round()))
                    .then(|| stroke::pack([at[0], at[1], r], color, cont))
            })
            .collect()
    }

    fn write_ink(txn: &mut TransactionMut, page: &MapRef, value: &Ink) {
        let fields = value.place.fields().into_iter().chain([
            ("order", Any::from(f64::from(value.order))),
            ("points", blob_bytes(&value.points)),
        ]);
        let ink = match page.get(txn, "ink") {
            Some(Out::YMap(map)) => map,
            _ => page.insert(txn, "ink", MapPrelim::default()),
        };
        let key = value.id.to_string();
        if let Some(Out::YMap(record)) = ink.get(txn, &key) {
            for (key, value) in fields {
                record.insert(txn, key, value);
            }
        } else {
            ink.insert(
                txn,
                key,
                MapPrelim::from_iter(fields.map(|(k, v)| (k, In::from(v)))),
            );
        }
    }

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
        if !origin.iter().all(|value| value.is_finite())
            || self.is_locked(e)
            || self.is_locked(&ElementHandle::Block(page))
        {
            return None;
        }
        let frame = self.frame_rect(page)?;
        let into_frame = match self.frame_affine(page) {
            Some(affine) => Some(affine.inverse()?),
            None => None,
        };
        let mut bounds = self.bounds(e)?;
        if let Some(inverse) = into_frame {
            bounds = inverse.bounds(bounds);
        }
        let space_before = if makes_space {
            (bounds[1] - frame[1] - origin[1]).max(0.0)
        } else {
            0.0
        };
        let place = Placement {
            pos: self.page_anchor(page, node, true)?,
            space_before,
            makes_space,
            shared: None,
        };
        let at = [frame[0] + origin[0], frame[1] + origin[1]];
        match *e {
            ElementHandle::Stroke { layer, index } => {
                let id = self.stroke_id(layer, index)?;
                let world = self.display_stroke(layer, index)?;
                let source = self.layers.iter().find(|l| l.id == layer)?;
                let (fallback, scale) = source
                    .bases
                    .conversions
                    .get(&id)
                    .copied()
                    .unwrap_or(([0.; 2], 1.));
                let owner = self.owner(layer, id);
                let displacement = [fallback[0] - at[0], fallback[1] - at[1]];
                world.mapped(|[x, y, r]| [x - at[0], y - at[1], r], None)?;
                let write = match self.frame_change(None, Some(page))? {
                    Some(map) => Some(self.stroke_override(layer, index, map)?),
                    None => None,
                };
                let placement = self.prepare_page_ink(
                    page,
                    id,
                    PreviousInkLocation::Layer(layer),
                    place,
                    displacement,
                    fallback,
                    scale,
                )?;
                let mut txn = self.doc.transact_mut_with(CUT);
                let register = self.ink_placement(&txn, owner)?;
                self.forget_routes_markers(&mut txn, &HashSet::from([id]));
                register.insert(&mut txn, id.to_string(), placement);
                if let Some(write) = write {
                    page_ink::write_override(&mut txn, write);
                }
                drop(txn);
                self.origins.insert(id, origin);
                self.project_pending();
                Some(ElementHandle::Ink { page, id })
            }
            ElementHandle::Ink { page: previous, id } => {
                if self.registered_ink_visible(previous, id) {
                    return self.reanchor_registered(id, previous, page, at, place);
                }
                let (from, ink) = self.ink_origin(previous, id)?;
                let shift = [from[0] - at[0], from[1] - at[1]];
                let points = match self.frame_change(Some(previous), Some(page))? {
                    Some(change) => mapped_points(&ink.points, change.seen_from(from, 1.))?,
                    None => ink.points.clone(),
                };
                let (_, map, ink) = self.prepare_ink(page, id, &points, shift, place)?;
                let previous_map = self.ink_map(previous)?;
                let key = id.to_string();
                let mut txn = self.doc.transact_mut_with(CUT);
                if previous != page {
                    if self.ink_record_exists(&txn, &map, id)
                        || !previous_map.contains_key(&txn, &key)
                    {
                        return None;
                    }
                    previous_map.remove(&mut txn, &key);
                }
                Self::write_ink(&mut txn, &map, &ink);
                drop(txn);
                self.origins.insert(id, origin);
                self.project_pending();
                Some(ElementHandle::Ink { page, id })
            }
            ElementHandle::Block(id) => {
                let (layer, el) = self.find_block(id)?;
                if matches!(el.kind, BlockKind::Page(_)) || id == page {
                    return None;
                }
                let rect = el.rect;
                let local = into_frame.map_or([rect[0], rect[1]], |inverse| {
                    inverse.apply([rect[0], rect[1]])
                });
                let d = [
                    local[0] - frame[0] - origin[0],
                    local[1] - frame[1] - origin[1],
                ];
                let map = self.block_map(layer, id)?;
                let mut txn = self.doc.transact_mut_with(LOCAL);
                let anchor = BlockAnchor {
                    frame: page,
                    target: BlockAnchorTarget::Text(place),
                    d,
                    fallback: [rect[0], rect[1]],
                };
                let payload = anchor.encode()?;
                Self::write_unanchor(&mut txn, &map, rect);
                map.insert(&mut txn, "anchorTarget", payload);
                drop(txn);
                let el = self
                    .layers
                    .iter_mut()
                    .flat_map(|l| &mut l.blocks)
                    .find(|b| b.id == id)?;
                el.anchor = Some(anchor);
                self.origins.insert(id, origin);
                self.blocks_rev += 1;
                Some(e.clone())
            }
        }
    }

    /// Attach a block to a stable PDF page without moving it in world space.
    pub fn anchor_block_to_pdf(&mut self, id: BlockId, frame: BlockId, page: Id) -> bool {
        if self.is_locked(&ElementHandle::Block(id))
            || self.is_locked(&ElementHandle::Block(frame))
        {
            return false;
        }
        let Some((_, block)) = self.find_block(id) else {
            return false;
        };
        if matches!(block.kind, BlockKind::Page(_) | BlockKind::Pdf { .. }) {
            return false;
        }
        let Some(([x, y, _, _], scale)) = self.pdf_page_rect(frame, page) else {
            return false;
        };
        let world = block.rect;
        let Some([at_x, at_y]) = self.frame_point(frame, [world[0], world[1]]) else {
            return false;
        };
        let target = PdfAnchor {
            page,
            point: [(at_x - x) / scale, (at_y - y) / scale],
            reference_scale: scale,
            world,
        };
        self.write_pdf_anchor(id, frame, target, LOCAL)
    }

    fn write_pdf_anchor(
        &mut self,
        id: BlockId,
        frame: BlockId,
        target: PdfAnchor,
        origin: &'static str,
    ) -> bool {
        let Some(value) = target.encode(frame) else {
            return false;
        };
        self.edit_block(id, origin, |block, write| {
            write("anchorTarget", value);
            block.anchor = Some(BlockAnchor {
                frame,
                target: BlockAnchorTarget::Pdf(target),
                d: target.point,
                fallback: [target.world[0], target.world[1]],
            });
        });
        self.relocate();
        true
    }

    pub(super) fn updated_pdf_anchor(
        &self,
        id: BlockId,
        rect: [f32; 4],
    ) -> Option<BlockAnchor> {
        let Some(anchor) = self.find_block(id).and_then(|(_, b)| b.anchor.as_ref()) else {
            return None;
        };
        let BlockAnchorTarget::Pdf(mut pdf) = anchor.target else {
            return None;
        };
        let frame = anchor.frame;
        if let Some(([x, y, _, _], scale)) = self.pdf_page_rect(frame, pdf.page) {
            let [at_x, at_y] = self.frame_point(frame, [rect[0], rect[1]])?;
            pdf.point = [(at_x - x) / scale, (at_y - y) / scale];
            pdf.reference_scale = scale;
        } else {
            for axis in 0..2 {
                pdf.point[axis] += (rect[axis] - pdf.world[axis]) / pdf.reference_scale;
            }
        }
        pdf.world = rect;
        pdf.encode(frame)?;
        Some(BlockAnchor {
            frame,
            target: BlockAnchorTarget::Pdf(pdf),
            d: pdf.point,
            fallback: [rect[0], rect[1]],
        })
    }

    pub(super) fn set_pdf_anchor_rect(
        &mut self,
        id: BlockId,
        rect: [f32; 4],
        origin: &'static str,
    ) -> bool {
        let Some(anchor) = self.updated_pdf_anchor(id, rect) else {
            return false;
        };
        let BlockAnchorTarget::Pdf(pdf) = anchor.target else {
            unreachable!()
        };
        self.write_pdf_anchor(id, anchor.frame, pdf, origin)
    }
    fn ink_record_exists(&self, txn: &impl ReadTxn, page: &MapRef, id: Id) -> bool {
        matches!(page.get(txn, "ink"), Some(Out::YMap(map)) if map.contains_key(txn, &id.to_string()))
    }

    pub(super) fn attachments_to(
        &self,
        pages: &HashSet<BlockId>,
        deleting_layer: Option<LayerId>,
    ) -> Vec<(BlockId, MapRef, [f32; 4])> {
        if pages.is_empty() {
            return Vec::new();
        }
        self.layers
            .iter()
            .filter(|layer| Some(layer.id) != deleting_layer)
            .flat_map(|layer| layer.blocks.iter().map(move |block| (layer.id, block)))
            .filter_map(|(layer, block)| {
                let anchor = block.anchor.as_ref()?;
                if anchor.text().is_none() || !pages.contains(&anchor.frame) {
                    return None;
                }
                Some((block.id, self.block_map(layer, block.id)?, block.rect))
            })
            .collect()
    }

    pub(super) fn write_unanchor(txn: &mut TransactionMut, map: &MapRef, rect: [f32; 4]) {
        for field in [
            "anchorTarget",
            "frame",
            "pos",
            "space_before",
            "makes_space",
            "fallbackX",
            "fallbackY",
        ] {
            map.remove(txn, field);
        }
        for (key, value) in block::rect_fields(rect) {
            map.insert(txn, key, value);
        }
    }

    /// Releases an anchored element where it stands: ink becomes a stroke on its page's layer.
    pub fn unanchor(&mut self, e: &ElementHandle) -> Option<ElementHandle> {
        if self.is_locked(e) {
            return None;
        }
        match e {
            ElementHandle::Stroke { .. } => None,
            ElementHandle::Ink { page, id } => {
                if self.registered_ink_visible(*page, *id) {
                    return self.release_registered(*page, *id);
                }
                let layer = self.find_block(*page)?.0;
                let ([ox, oy], ink) = self.ink_origin(*page, *id)?;
                let mut world = Self::translate_ink(&ink.points, [ox, oy])?;
                if let Some(affine) = self.frame_affine(*page) {
                    world = mapped_points(&world, affine)?;
                }
                let bucket = self.bucket_map(layer)?;
                let source = self.ink_map(*page);
                let key = id.to_string();
                let mut txn = self.doc.transact_mut_with(CUT);
                let strokes = stroke_array(&txn, &bucket)?;
                let source = source?;
                if !source.contains_key(&txn, &key) {
                    return None;
                }
                source.remove(&mut txn, &key);
                if let Some(Out::YMap(active)) = bucket.get(&txn, placement::ACTIVE) {
                    active.remove(&mut txn, &key);
                }
                strokes.push_back(&mut txn, stroke_blob(*id, &world));
                drop(txn);
                self.origins.remove(id);
                self.project_pending();
                Some(ElementHandle::Stroke {
                    layer,
                    index: self
                        .layers
                        .iter()
                        .find(|l| l.id == layer)?
                        .stroke_index(*id)?,
                })
            }
            ElementHandle::Block(id) => {
                let (layer, el) = self.find_block(*id)?;
                el.anchor.as_ref()?;
                let rect = el.rect;
                let map = self.block_map(layer, *id)?;
                let mut txn = self.doc.transact_mut_with(LOCAL);
                Self::write_unanchor(&mut txn, &map, rect);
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
