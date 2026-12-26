use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    sync::Arc,
};

use myelin_core::{
    anchor::Slot,
    block::{Block, BlockId, BlockKind, Id, Layout, Page},
    doc::Document,
    node::Kind,
};

use super::{
    layout::{Gap, Geometry, Laid, ShapeCache, Shaper, layout_gaps_with_spacing, number_pages},
    para::Widget,
};

type Slots = HashMap<BlockId, Vec<Slot>>;

const MAX_LAYOUTS: usize = 64;

pub fn geometry(w: f32, p: &Page) -> Geometry {
    Geometry {
        width: w,
        page_h: p.page_h,
        margin: p.margin,
        continuous: p.layout == Layout::Continuous,
    }
}

fn with_ratios(page: &Page, resizing: Resizing) -> Page {
    let mut page = page.clone();
    if let Some(Kind::Table(t)) = page
        .nodes
        .iter_mut()
        .find(|n| n.id == resizing.table)
        .map(|n| &mut n.kind)
    {
        t.ratios = resizing.ratios;
    }
    page
}

fn lay_out(
    page: &Page,
    g: &Geometry,
    slots: &[Slot],
    shaper: &dyn Shaper,
    cache: &mut ShapeCache,
) -> Laid {
    let gaps = reservations(slots).0;
    let mut laid =
        layout_gaps_with_spacing(&page.nodes, g, &gaps, shaper, cache, page.line_spacing);
    if page.page_numbers {
        number_pages(&mut laid, g, shaper);
    }
    laid
}

/// The gaps to flow, and which of them each slot sits in. A shared gap takes its last member's place and height.
pub fn reservations(slots: &[Slot]) -> (Vec<Gap>, Vec<Option<usize>>) {
    let mut gaps = Vec::new();
    let mut shared = HashMap::new();
    let at = slots
        .iter()
        .map(|s| {
            let gap = Gap {
                node: s.node,
                h: s.gap?,
            };
            let i = match s.shared {
                Some(id) => *shared.entry(id).or_insert(gaps.len()),
                None => gaps.len(),
            };
            if i == gaps.len() {
                gaps.push(gap);
            } else {
                gaps[i] = gap;
            }
            Some(i)
        })
        .collect();
    (gaps, at)
}

/// Frame-local origin of each slot's coordinates: x 0, y at its gap, or at the node it hangs from, moved as far as its line moved.
/// shortcut: a gap opens before the whole node even when its anchor holds a spot in the text. Splitting a node's lines around it needs layout work.
fn solve(slots: &[Slot], laid: &Laid) -> Vec<(Id, [f32; 2])> {
    slots
        .iter()
        .zip(reservations(slots).1)
        .map(|(s, gap)| {
            let y = match gap {
                Some(i) => laid.gaps.get(i).copied().unwrap_or(0.0),
                None => laid.hang_top(s.node, s.spot.as_ref()),
            };
            (s.id, [0.0, y])
        })
        .collect()
}

struct Entry {
    sig: u64,
    laid: Arc<Laid>,
    origins: Vec<(Id, [f32; 2])>,
    shapes: ShapeCache,
    used: u64,
    unsent: bool,
}

#[derive(Default)]
struct State {
    shaper: Option<Rc<dyn Shaper>>,
    pages: HashMap<BlockId, Entry>,
    slots: Option<(u64, Rc<Slots>)>,
    tick: u64,
    resizing: Option<Resizing>,
}

/// Column widths of a table while a boundary is dragged.
#[derive(Clone, PartialEq)]
pub struct Resizing {
    pub page: BlockId,
    pub table: Id,
    pub ratios: Vec<f64>,
}

/// Page flow: the layout of each page frame and the origins of its anchored elements, solved with one shaper. Clones share the cache.
#[derive(Clone, Default)]
pub struct Flow(Rc<RefCell<State>>);

impl Flow {
    pub fn set_shaper(&self, shaper: Rc<dyn Shaper>) {
        self.0.borrow_mut().shaper = Some(shaper);
    }

    pub fn shaper(&self) -> Option<Rc<dyn Shaper>> {
        self.0.borrow().shaper.clone()
    }

    pub fn set_resizing(&self, resizing: Option<Resizing>) {
        self.0.borrow_mut().resizing = resizing;
    }

    /// `Document::all_slots`, re-read when the blocks change.
    pub fn slots(&self, doc: &Document) -> Rc<Slots> {
        let mut s = self.0.borrow_mut();
        match &s.slots {
            Some((rev, v)) if *rev == doc.blocks_rev() => v.clone(),
            _ => {
                let v = Rc::new(doc.all_slots());
                s.slots = Some((doc.blocks_rev(), v.clone()));
                v
            }
        }
    }

    /// The page laid out at `width`, reflowed only when its content or `slots` changed; `None` until a shaper is set.
    pub fn laid(
        &self,
        id: BlockId,
        page: &Page,
        width: f32,
        slots: &[Slot],
    ) -> Option<Arc<Laid>> {
        let mut s = self.0.borrow_mut();
        let shaper = s.shaper.clone()?;
        let g = geometry(width, page);
        let mut hasher = DefaultHasher::new();
        (
            width.to_bits(),
            page.page_h.to_bits(),
            page.margin.to_bits(),
            g.continuous,
            page.page_numbers,
            page.line_spacing,
            shaper.version(),
        )
            .hash(&mut hasher);
        page.nodes
            .iter()
            .for_each(|n| (n.id, n.rev, n.line_spacing()).hash(&mut hasher));
        for s in slots {
            (s.id, s.node, s.gap.map(f32::to_bits), s.shared).hash(&mut hasher);
            s.spot
                .map(|t| (t.cell, t.at, t.drop.to_bits()))
                .hash(&mut hasher);
        }
        let resizing = s.resizing.clone().filter(|r| r.page == id);
        if let Some(r) = &resizing {
            r.ratios.iter().for_each(|w| w.to_bits().hash(&mut hasher));
        }
        let sig = hasher.finish();
        let tick = s.tick;
        let e = s.pages.entry(id).or_insert_with(|| Entry {
            sig: !sig,
            laid: Arc::default(),
            origins: Vec::new(),
            shapes: ShapeCache::default(),
            used: 0,
            unsent: false,
        });
        if e.sig != sig {
            // ponytail: every node is turned into a para and flowed per change; only shaping is cached per node. Upgrade: reuse the paras of nodes whose rev is unchanged.
            let preview = resizing.map(|r| with_ratios(page, r));
            let page = preview.as_ref().unwrap_or(page);
            e.laid = Arc::new(lay_out(page, &g, slots, &*shaper, &mut e.shapes));
            e.origins = solve(slots, &e.laid);
            (e.sig, e.unsent) = (sig, true);
        }
        e.used = tick;
        Some(e.laid.clone())
    }

    /// `laid` for a page read from `doc`, at its frame's width.
    pub fn laid_of(&self, doc: &Document, id: BlockId) -> Option<Arc<Laid>> {
        let (
            _,
            Block {
                kind: BlockKind::Page(p),
                rect,
                ..
            },
        ) = doc.find_block(id)?
        else {
            return None;
        };
        let slots = self.slots(doc);
        self.laid(id, p, rect[2], slots.get(&id).map_or(&[], |s| s))
    }

    /// An anchored element's origin in its page's latest layout.
    pub fn origin(&self, page: BlockId, id: Id) -> Option<[f32; 2]> {
        self.0
            .borrow()
            .pages
            .get(&page)?
            .origins
            .iter()
            .find(|o| o.0 == id)
            .map(|o| o.1)
    }

    pub fn origins(&self, page: BlockId) -> HashMap<Id, [f32; 2]> {
        let state = self.0.borrow();
        let entry = state.pages.get(&page);
        entry.map_or_else(HashMap::new, |e| e.origins.iter().copied().collect())
    }

    /// Changes with the page's latest layout, and so whenever an origin in it moves.
    pub fn signature(&self, page: BlockId) -> u64 {
        self.0.borrow().pages.get(&page).map_or(0, |e| e.sig)
    }

    pub fn contains(&self, page: BlockId) -> bool {
        self.0.borrow().pages.contains_key(&page)
    }

    /// Reflows visible pages with cached layout or anchors, and hidden pages needed by visible
    /// anchored blocks. The frame width can differ from the stored width during a drag.
    pub fn sync(&self, doc: &mut Document, rect: impl Fn(&Block) -> [f32; 4]) -> bool {
        let slots = self.slots(doc);
        let mut ids: Vec<BlockId> = slots.keys().copied().collect();
        ids.extend(
            self.0
                .borrow()
                .pages
                .keys()
                .filter(|id| !slots.contains_key(*id)),
        );
        let visible: HashSet<_> = doc
            .layers()
            .iter()
            .filter(|l| l.visible)
            .map(|l| l.id)
            .collect();
        let visible_targets: HashSet<_> = if visible.len() == doc.layers().len() {
            HashSet::new()
        } else {
            doc.layers()
                .iter()
                .filter(|l| l.visible)
                .flat_map(|l| doc.blocks(l.id))
                .filter_map(|b| b.anchor.as_ref().map(|a| a.frame))
                .collect()
        };
        ids.retain(|id| {
            let Some((
                layer,
                b @ Block {
                    kind: BlockKind::Page(p),
                    ..
                },
            )) = doc.find_block(*id)
            else {
                return false;
            };
            if !visible.contains(&layer) && !visible_targets.contains(id) {
                return false;
            }
            self.laid(
                *id,
                p,
                rect(b)[2],
                slots.get(id).map_or(&[][..], Vec::as_slice),
            );
            true
        });
        let mut s = self.0.borrow_mut();
        s.pages.retain(|id, _| {
            matches!(
                doc.find_block(*id),
                Some((
                    _,
                    Block {
                        kind: BlockKind::Page(_),
                        ..
                    }
                ))
            )
        });
        if s.pages.len() > MAX_LAYOUTS {
            let mut used: Vec<u64> = s.pages.values().map(|e| e.used).collect();
            used.sort_unstable();
            let cutoff = used[used.len() / 2];
            s.pages.retain(|_, e| e.used >= cutoff);
        }
        let mut moved = false;
        for id in ids {
            let Some(e) = s.pages.get_mut(&id) else {
                continue;
            };
            if std::mem::take(&mut e.unsent) {
                moved |= doc.set_origins(&e.origins);
            }
            let Some((_, b)) = doc.find_block(id) else {
                continue;
            };
            if (b.rect[3] - e.laid.height).abs() > 0.01 {
                moved |= doc.set_block_layout_height(id, e.laid.height);
            }
            // A loaded picture's shape is kept, so the page doesn't shift the next time it opens.
            for o in e.laid.objects.iter().filter(|o| o.sized && o.at.is_none()) {
                if let Some(Widget::Figure { aspect: None, .. }) = &e.laid.paras[o.node].widget
                {
                    let aspect = (o.rect[2] / o.rect[3] * 10_000.0).round() / 10_000.0;
                    moved |= doc.set_figure_aspect(id, o.node, aspect).is_some();
                }
            }
        }
        s.tick += 1;
        moved
    }
}
