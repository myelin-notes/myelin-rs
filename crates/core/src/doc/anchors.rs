use super::*;
use crate::{
    anchor::{
        BlockAnchor, BlockAnchorTarget, Hang, PageInkPlacement, PdfAnchor, Placement,
        PreviousInkLocation, Slot, Spot, TextSpot,
    },
    node::Kind,
    table,
    transform::Transform,
};
use std::{cell::OnceCell, collections::hash_map::Entry};
use yrs::{Assoc, BranchID, IndexScope, IndexedSequence, Text, TextRef, branch::Branch};

/// One shared text of a page node.
pub(super) struct NodeText {
    text: TextRef,
    /// The row record and column key of a cell's text.
    home: CellHome,
    /// The row and column that show it.
    shown: Option<(usize, usize)>,
}

/// The texts of the nodes that anchors were made in, by the row and column that show them. Valid
/// while the document does not change.
pub(super) type SpotTexts = HashMap<(BlockId, usize), HashMap<Option<(usize, usize)>, TextRef>>;

pub(super) type CellHome = Option<(Id, Arc<str>)>;

impl NodeText {
    fn all(txn: &impl ReadTxn, records: &MapRef, node: &Node) -> Vec<Self> {
        let Kind::Table(t) = &node.kind else {
            // A changed kind can leave its old text behind.
            if matches!(node.kind, Kind::Figure { .. } | Kind::Rule | Kind::Break) {
                return Vec::new();
            }
            let text = node_text(txn, records, node.id, &None);
            let whole = |text| Self {
                text,
                home: None,
                shown: None,
            };
            return text.map(whole).into_iter().collect();
        };
        let Some(Out::YMap(table)) = records.get(txn, &node.id.to_string()) else {
            return Vec::new();
        };
        let Some((order, rows)) = table::row_storage(txn, &table) else {
            return Vec::new();
        };
        let ids = table::live_rows(txn, &order, &rows);
        let cells = ids.iter().enumerate().flat_map(|(r, row)| {
            let columns = t.columns.iter().enumerate();
            columns.map(move |(c, key)| (r, c, row.0, key))
        });
        cells
            .filter(|&(r, c, ..)| t.anchor(r, c) == (r, c))
            .filter_map(|(r, c, row, key)| {
                let source = t.data(r, c).and_then(|d| d.source.clone());
                let (row, key) = source.unwrap_or_else(|| (row, key.as_str().into()));
                let Some(Out::YMap(record)) = rows.get(txn, &row.to_string()) else {
                    return None;
                };
                let Some(Out::YText(text)) = record.get(txn, &key) else {
                    return None;
                };
                Some(Self {
                    text,
                    home: Some((row, key)),
                    shown: Some((r, c)),
                })
            })
            .collect()
    }
}

/// The shared text of a node, or of the cell `home` names in it.
fn node_text(
    txn: &impl ReadTxn,
    records: &MapRef,
    node: Id,
    home: &CellHome,
) -> Option<TextRef> {
    let Out::YMap(record) = records.get(txn, &node.to_string())? else {
        return None;
    };
    let text = match home {
        None => record.get(txn, "text")?,
        Some((row, key)) => {
            let (_, rows) = table::row_storage(txn, &record)?;
            let Out::YMap(row) = rows.get(txn, &row.to_string())? else {
                return None;
            };
            row.get(txn, key)?
        }
    };
    match text {
        Out::YText(text) => Some(text),
        _ => None,
    }
}

impl Spot {
    fn new(txn: &impl ReadTxn, text: &TextRef, at: usize, drop: f32) -> Option<Self> {
        let at = u32::try_from(at).ok()?.min(text.len(txn));
        Some(Self {
            sticky: text.sticky_index(txn, at, Assoc::After)?,
            drop,
        })
    }

    /// The text that holds the spot and its offset there; `None` once that text is gone.
    fn find<'a>(
        &self,
        txn: &impl ReadTxn,
        texts: &'a [NodeText],
    ) -> Option<(&'a NodeText, usize)> {
        fn branch(text: &NodeText) -> &Branch {
            text.text.as_ref()
        }
        if let IndexScope::Nested(id) = self.sticky.scope() {
            // Compared by id: yrs would follow an undo that only this replica knows about.
            let id = BranchID::Nested(*id);
            let text = (texts.iter()).find(|t| branch(t).id() == id)?;
            return Some((text, text.text.len(txn) as usize));
        }
        let offset = self.sticky.get_offset_unredone(txn)?;
        let text = texts
            .iter()
            .find(|t| std::ptr::eq(branch(t), offset.branch.as_ref()))?;
        Some((text, offset.index as usize))
    }

    /// Where a copy of the page holds the same spot.
    pub(super) fn portable(
        &self,
        txn: &impl ReadTxn,
        records: &MapRef,
        node: &Node,
    ) -> Option<(CellHome, usize)> {
        let texts = NodeText::all(txn, records, node);
        let (text, at) = self.find(txn, &texts)?;
        Some((text.home.clone(), at))
    }

    pub(super) fn pasted(
        &self,
        txn: &impl ReadTxn,
        records: &MapRef,
        node: Id,
        (home, at): &(CellHome, usize),
    ) -> Option<Self> {
        Self::new(txn, &node_text(txn, records, node, home)?, *at, self.drop)
    }
}

impl Document {
    /// Points anchors at the text an undo restored: only this replica knows which copy replaced what.
    pub(super) fn follow_restored_text(&mut self) -> bool {
        let txn = self.doc.transact();
        let restored = |place: &Placement| {
            let spot = place.pos.spot.as_deref()?;
            let sticky = spot.sticky.redone(&txn)?;
            let mut place = place.clone();
            place.pos.spot = Some(Box::new(Spot {
                sticky,
                drop: spot.drop,
            }));
            Some(place)
        };
        let mut writes = Vec::new();
        for layer in &self.layers {
            for block in &layer.blocks {
                let Some(anchor) = &block.anchor else {
                    continue;
                };
                if let Some(place) = anchor.text().and_then(restored)
                    && let Some(map) = self.block_map(layer.id, block.id)
                {
                    let target = BlockAnchorTarget::Text(place);
                    let anchor = BlockAnchor {
                        target,
                        ..anchor.clone()
                    };
                    writes.push((map, "anchorTarget".to_owned(), anchor.encode()));
                }
            }
        }
        for (owner, _) in self.buckets.iter(&txn) {
            let Some((_, register)) = Self::page_ink_maps(&txn, &self.buckets, owner) else {
                continue;
            };
            for (id, value) in register.iter(&txn) {
                if let Out::Any(Any::Buffer(bytes)) = value
                    && let Some(mut ink) = PageInkPlacement::decode(&bytes)
                    && let Some(place) = restored(&ink.placement)
                {
                    ink.placement = place;
                    let value = ink.encode().map(|bytes| Any::Buffer(bytes.into()));
                    writes.push((register.clone(), id.to_owned(), value));
                }
            }
        }
        drop(txn);
        if writes.is_empty() {
            return false;
        }
        let mut txn = self.doc.transact_mut_with(UNTRACKED);
        for (map, key, value) in writes {
            if let Some(value) = value {
                map.supersede(&mut txn, key, value);
            }
        }
        true
    }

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

    /// What hangs from a page or PDF, or from one page of a PDF, including what hangs from an attached PDF.
    pub fn attached(&self, frame: BlockId, pdf_page: Option<Id>) -> Vec<ElementHandle> {
        let Some((_, on)) = self.find_block(frame) else {
            return Vec::new();
        };
        let ink: Vec<Id> = match &on.kind {
            BlockKind::Page(page) => page.ink.iter().map(|ink| ink.id).collect(),
            BlockKind::Pdf { .. } => self.resolved_pdf_ink_ids(&self.doc.transact(), frame),
            _ => return Vec::new(),
        };
        let mut out: Vec<_> = ink
            .into_iter()
            .filter(|&id| pdf_page.is_none() || self.pdf_ink_target(frame, id) == pdf_page)
            .map(|id| ElementHandle::Ink { page: frame, id })
            .collect();
        for block in self.layers.iter().flat_map(|l| &l.blocks) {
            let Some(anchor) = block.anchor.as_ref().filter(|a| a.frame == frame) else {
                continue;
            };
            // A PDF hangs only from a page and a page from nothing, so the recursion ends, whatever a peer wrote.
            let hangs = match (&on.kind, &anchor.target) {
                (BlockKind::Page(_), BlockAnchorTarget::Text(_)) => pdf_page.is_none(),
                (BlockKind::Pdf { .. }, BlockAnchorTarget::Pdf(at)) => {
                    pdf_page.is_none_or(|page| at.page == page)
                }
                _ => false,
            };
            if hangs {
                out.push(ElementHandle::Block(block.id));
                out.extend(self.attached(block.id, None));
            }
        }
        out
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

        // A transformed frame carries its dependents' positions with it. Only a PDF also scales them.
        let turned = |layers: &[Layer]| -> HashMap<BlockId, crate::transform::Affine> {
            let blocks = layers.iter().flat_map(|l| &l.blocks);
            blocks
                .filter(|b| b.kind.is_background())
                .filter_map(|b| Some((b.id, b.affine()?)))
                .collect()
        };
        let pages = turned(&self.layers);
        // What hangs in pages moves first: a PDF may be among it, and blocks hang on PDFs.
        for b in self.layers.iter_mut().flat_map(|l| &mut l.blocks) {
            let Some(a) = &b.anchor else { continue };
            if matches!(a.target, BlockAnchorTarget::Pdf(_)) {
                continue;
            }
            let [x, y] = if let Some(frame) = frames.get(&a.frame) {
                let origin = self.origins.get(&b.id).copied().unwrap_or_default();
                let at = [frame[0] + origin[0] + a.d[0], frame[1] + origin[1] + a.d[1]];
                pages.get(&a.frame).map_or(at, |affine| affine.apply(at))
            } else {
                a.fallback
            };
            (b.rect[0], b.rect[1]) = (x, y);
        }
        // Read again, as the loop above can move a PDF.
        let pdfs = turned(&self.layers);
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
                        let shown = self.pdf_shown_scale(anchor.frame, scale)?;
                        let rect = [
                            x + target.point[0] * scale,
                            y + target.point[1] * scale,
                            target.world[2] * (shown[0] / target.reference_scale[0]),
                            target.world[3] * (shown[1] / target.reference_scale[1]),
                        ];
                        let mut rect = rect;
                        if let Some(affine) = pdfs.get(&anchor.frame) {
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
            }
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
            spot: None,
        })
    }

    pub(super) fn hang_anchor(&self, page: BlockId, hang: Hang) -> Option<Anchor> {
        self.hang_anchor_in(page, hang, &mut SpotTexts::new())
    }

    pub(super) fn hang_anchor_in(
        &self,
        page: BlockId,
        hang: Hang,
        texts: &mut SpotTexts,
    ) -> Option<Anchor> {
        let mut anchor = self.page_anchor(page, hang.node, true)?;
        anchor.spot = hang
            .spot
            .and_then(|spot| self.spot_at(page, hang.node, spot, texts))
            .map(Box::new);
        Some(anchor)
    }

    /// `None` where there is no text to hold on to; the element then hangs from its node alone.
    fn spot_at(
        &self,
        page: BlockId,
        node: usize,
        spot: TextSpot,
        texts: &mut SpotTexts,
    ) -> Option<Spot> {
        let txn = self.doc.transact();
        let texts = match texts.entry((page, node)) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(free) => {
                let (layer, _) = self.find_block(page)?;
                let (_, records) = self.node_storage(layer, page)?;
                let texts = NodeText::all(&txn, &records, self.nodes(page).get(node)?);
                free.insert(texts.into_iter().map(|t| (t.shown, t.text)).collect())
            }
        };
        Spot::new(&txn, texts.get(&spot.cell)?, spot.at, spot.drop)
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
        index_of: impl Fn(Id) -> Option<usize>,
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
                // Hidden nodes keep their markers and are not counted.
                .filter_map(|(id, at, _)| index_of(id).and(at))
                .collect()
        });
        Some(placed.partition_point(|at| *at < offset.index))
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
        // Opened once: a page can hold thousands of spots.
        let store = OnceCell::new();
        let mut texts = HashMap::new();
        let mut spot = |node: usize, pos: &Anchor| {
            let spot = pos.spot.as_deref()?;
            let node = p.nodes.get(node).filter(|n| Some(n.id) == pos.node)?;
            let (txn, records) = store
                .get_or_init(|| {
                    let (layer, _) = self.find_block(page)?;
                    let (_, records) = self.node_storage(layer, page)?;
                    Some((self.doc.transact(), records))
                })
                .as_ref()?;
            let texts = texts
                .entry(node.id)
                .or_insert_with(|| NodeText::all(txn, records, node));
            let (text, at) = spot.find(txn, texts)?;
            Some(TextSpot {
                cell: text.shown,
                at,
                drop: spot.drop,
            })
        };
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
        let mut slot = |id, place: &Placement, height: f32| {
            let shared = place.shared.as_deref().filter(|_| place.makes_space);
            let node = resolve(&place.pos);
            Slot {
                id,
                node,
                spot: spot(node, &place.pos),
                gap: shared
                    .map(|s| s.height)
                    .or_else(|| place.makes_space.then_some(height + place.space_before)),
                shared: shared.map(|s| s.id),
            }
        };
        let mut slots: Vec<_> = (p.ink.iter())
            .map(|i| slot(i.id, &i.place, i.height()))
            .collect();
        slots.extend(self.layers.iter().flat_map(|l| &l.blocks).filter_map(|b| {
            let a = b.anchor.as_ref().filter(|a| a.frame == page)?;
            let height = b.visual_bounds().map_or(b.rect[3], |v| v[3]);
            Some(slot(b.id, a.text()?, height))
        }));
        slots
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

    /// The topmost of one paint run's `ids`, attached to frame `b`, under `world`.
    pub(super) fn hit_ink(
        &self,
        b: &Block,
        // `b`'s own ink by id, empty unless it is a page.
        page: &HashMap<Id, &Ink>,
        pdf: &HashMap<Id, Arc<FallbackInk>>,
        ids: &[Id],
        world: [f32; 2],
        tol: f32,
    ) -> Option<Id> {
        let near = |q: [f32; 2], r: &[f32; 4]| {
            q[0] >= r[0] - tol && q[0] <= r[2] + tol && q[1] >= r[1] - tol && q[1] <= r[3] + tol
        };
        ids.iter().rev().copied().find(|id| {
            if let Some(i) = page.get(id) {
                let o = self.origin(*id);
                let q = [world[0] - b.rect[0] - o[0], world[1] - b.rect[1] - o[1]];
                near(q, &i.bounds) && i.hits(q, tol)
            } else {
                pdf.get(id).is_some_and(|ink| {
                    near(world, &ink.bounds)
                        && if ink.wide.is_empty() {
                            stroke::hits(&ink.points, world, tol)
                        } else {
                            stroke::Geometry::Wide(ink.wide.clone()).hits(world, tol)
                        }
                })
            }
        })
    }

    pub fn recolor_ink(&mut self, page: BlockId, id: Id, color: u8) {
        if !self.is_locked(&ElementHandle::Ink { page, id }) {
            self.recolor_registered_ink(page, id, color);
        }
    }

    pub fn remove_ink(&mut self, page: BlockId, id: Id) {
        if self.is_locked(&ElementHandle::Ink { page, id })
            || !self.registered_ink_visible(page, id)
        {
            return;
        }
        let mut txn = self.doc.transact_mut_with(CUT);
        self.dead_page_ink(&mut txn, id);
        drop(txn);
        self.origins.remove(&id);
        self.project_pending();
    }

    /// Adds a world-space stroke to `page` above node `node`, its points made relative to `origin` (frame-local).
    pub fn add_anchored_stroke(
        &mut self,
        page: BlockId,
        world: &[[u32; 2]],
        at: impl Into<Hang>,
        origin: [f32; 2],
        makes_space: bool,
        space_before: f32,
    ) -> Option<ElementHandle> {
        self.insert_ink(
            Id::new(),
            page,
            &stroke::Geometry::Packed(world.to_vec()),
            at,
            origin,
            makes_space,
            space_before,
        )
    }

    pub fn add_anchored_stroke_geometry(
        &mut self,
        page: BlockId,
        world: &impl stroke::Record,
        at: impl Into<Hang>,
        origin: [f32; 2],
    ) -> Option<ElementHandle> {
        self.insert_ink(Id::new(), page, world, at, origin, false, 0.)
    }

    fn insert_ink(
        &mut self,
        id: Id,
        page: BlockId,
        world: &impl stroke::Record,
        at: impl Into<Hang>,
        origin: [f32; 2],
        makes_space: bool,
        space_before: f32,
    ) -> Option<ElementHandle> {
        let place = Placement {
            pos: self.hang_anchor(page, at.into())?,
            space_before,
            makes_space,
            shared: None,
        };
        self.insert_placed_ink(id, page, world, place, origin)
    }

    pub(super) fn insert_placed_ink(
        &mut self,
        id: Id,
        page: BlockId,
        world: &impl stroke::Record,
        place: Placement,
        origin: [f32; 2],
    ) -> Option<ElementHandle> {
        if self.is_locked(&ElementHandle::Block(page)) {
            return None;
        }
        let frame = self.frame_rect(page)?;
        let layer = self.find_block(page)?.0;
        let owner = self.owner(layer, page);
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
        self.origins.insert(id, origin);
        self.insert_attached(owner, layer, id, &body, placement)?;
        Some(ElementHandle::Ink { page, id })
    }

    /// Hangs `e` in `page`'s flow above node `node`, keeping its world position; `origin` is the frame-local point its coordinates become relative to.
    /// A space-making element's `space_before` is its distance below `origin`.
    pub fn anchor(
        &mut self,
        e: &ElementHandle,
        page: BlockId,
        at: impl Into<Hang>,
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
            pos: self.hang_anchor(page, at.into())?,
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
                let pins = self.pin_followers(&mut txn, owner, id);
                self.pinned.extend(pins);
                let shows = self.find_block(page).map(|(layer, _)| layer);
                self.forget_markers_outside(&mut txn, &HashSet::from([id]), shows);
                register.insert(&mut txn, id.to_string(), placement);
                if let Some(write) = write {
                    page_ink::write_override(&mut txn, write);
                }
                if let Some(shows) = shows.filter(|&shows| shows != layer) {
                    Self::mark_top(&self.buckets, &mut txn, shows, id);
                }
                drop(txn);
                self.origins.insert(id, origin);
                self.project_pending();
                Some(ElementHandle::Ink { page, id })
            }
            ElementHandle::Ink { page: previous, id } => {
                if !self.registered_ink_visible(previous, id) {
                    return None;
                }
                self.reanchor_registered(id, previous, page, at, place)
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

    /// A PDF's page scale with its own transform applied, per axis; `None` when an axis has collapsed.
    fn pdf_shown_scale(&self, frame: BlockId, scale: f32) -> Option<[f32; 2]> {
        let stretch = self.find_block(frame)?.1.transform.scale();
        let shown = stretch.map(|v| scale * v.abs());
        shown
            .iter()
            .all(|v| v.is_finite() && *v > 0.)
            .then_some(shown)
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
        let Some(target) = self.pdf_anchor(block.rect, frame, page) else {
            return false;
        };
        self.write_pdf_anchor(id, frame, target, LOCAL)
    }

    pub(super) fn pdf_anchor(
        &self,
        world: [f32; 4],
        frame: BlockId,
        page: Id,
    ) -> Option<PdfAnchor> {
        let ([x, y, _, _], scale) = self.pdf_page_rect(frame, page)?;
        let reference_scale = self.pdf_shown_scale(frame, scale)?;
        let [at_x, at_y] = self.frame_point(frame, [world[0], world[1]])?;
        Some(PdfAnchor {
            page,
            point: [(at_x - x) / scale, (at_y - y) / scale],
            reference_scale,
            world,
        })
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
            pdf.reference_scale = self.pdf_shown_scale(frame, scale)?;
        } else {
            // Without the page its scale is unknown, but the PDF's turn and mirroring still apply.
            let turn = self.find_block(frame).and_then(|(_, b)| {
                let scale = b.transform.scale().map(f32::signum);
                Transform::new([0.; 2], scale, b.transform.radians())
            });
            let moved = [rect[0] - pdf.world[0], rect[1] - pdf.world[1]];
            let moved = turn.map_or(Some(moved), |turn| turn.to_local(moved))?;
            for axis in 0..2 {
                pdf.point[axis] += moved[axis] / pdf.reference_scale[axis];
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
        map.remove(txn, "anchorTarget");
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
                if !self.registered_ink_visible(*page, *id) {
                    return None;
                }
                self.release_registered(*page, *id)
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

pub(super) fn page_ink_by_id(block: &Block) -> HashMap<Id, &Ink> {
    match &block.kind {
        BlockKind::Page(page) => page.ink.iter().map(|ink| (ink.id, ink)).collect(),
        _ => HashMap::new(),
    }
}
