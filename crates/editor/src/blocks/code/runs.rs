use std::{collections::HashMap, time::Duration};

use gpui::{App, Context, Global, Task};
use myelin_core::{
    block::{BlockId, BlockKind, Id, OutputPlacement, OutputSource, Sizing},
    code::{self, CodeAt},
    doc::{Document, ElementHandle},
    node::{Kind, Node},
};
use web_time::Instant;

use super::{
    card,
    html::Frames,
    media::Media,
    store::{OutputId, Store},
};
use crate::{
    blocks::page::layout::{CellRef, Laid},
    session::Session,
    view::CanvasView,
};

const POLL: Duration = Duration::from_millis(50);
const FLUSH: Duration = Duration::from_millis(64);

/// Installed by the app where code can run; its answer says whether this user may run it.
pub struct Gate(pub fn(&App) -> bool);

impl Global for Gate {}

/// The id a code block's runs are kept under; a cell block that never ran has none.
pub(super) fn run_id(nodes: &[Node], at: CodeAt) -> Option<Id> {
    let n = nodes.get(at.node)?;
    let Some((row, col, start)) = at.cell else {
        return Some(n.id);
    };
    let Kind::Table(t) = &n.kind else { return None };
    t.code_blocks()
        .find(|c| (c.row, c.column, c.at) == (row, col, start))?
        .id
}

/// What the overlay keeps per card between frames.
pub struct Card {
    /// Output scrolled past the top, in world px.
    pub scroll: f32,
    pub max_scroll: f32,
    /// Stick to the bottom as output arrives, until the user scrolls up.
    pub follow: bool,
    /// What fitting the card needs, as body width and height.
    pub content: Option<[f32; 2]>,
    /// Decoded rich items by their number in the run, dropped ones included.
    pub media: HashMap<u64, Media>,
    /// The output `media` belongs to.
    pub output_id: Option<OutputId>,
}

impl Default for Card {
    fn default() -> Self {
        Self {
            scroll: 0.0,
            max_scroll: 0.0,
            follow: true,
            content: None,
            media: HashMap::new(),
            output_id: None,
        }
    }
}

pub struct Runs {
    pub store: Store,
    pub cards: HashMap<BlockId, Card>,
    pub frames: Frames,
    task: Option<Task<()>>,
    dirty: bool,
    last_notify: Instant,
    pub t0: Instant,
}

impl Default for Runs {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            store: Store::default(),
            cards: HashMap::new(),
            frames: Frames::default(),
            task: None,
            dirty: false,
            last_notify: now,
            t0: now,
        }
    }
}

impl Runs {
    pub fn live(&self) -> bool {
        self.store.live()
    }

    pub fn running(&self, node: Id) -> bool {
        self.store.get(node).is_some_and(|s| s.running())
    }

    pub fn stop(&mut self, node: Id) {
        self.store.cancel(node);
    }

    /// Resolve card positions and fitted sizes for this session without editing shared geometry.
    pub fn layout_cards(&self, doc: &Document, session: &mut Session) -> bool {
        let mut next = HashMap::new();
        for b in doc.layers().iter().flat_map(|l| doc.blocks(l.id)) {
            let BlockKind::CodeOutput { source, sizing } = &b.kind else {
                continue;
            };
            let mut rect = b.rect;
            if let OutputSource::Live {
                frame,
                node,
                placement: OutputPlacement::Attached,
            } = source
                && let Some((fr, bx)) = code_box(doc, session, *frame, *node)
            {
                // Group previews already translate the card along with the page.
                if session.group_moving()
                    && session.group().contains(&ElementHandle::Block(b.id))
                {
                    rect = session.output_rects.get(&b.id).copied().unwrap_or(rect);
                } else {
                    [rect[0], rect[1]] = card::attached_pos(fr, bx[1]);
                }
            }
            if *sizing == Sizing::Automatic
                && let Some(content) = self.cards.get(&b.id).and_then(|c| c.content)
            {
                let prev = session.output_rects.get(&b.id).unwrap_or(&b.rect);
                let cur = [prev[2], prev[3]];
                let running = source.node().is_some_and(|node| self.running(node));
                [rect[2], rect[3]] = card::fit(cur, content, running, *sizing).unwrap_or(cur);
            }
            if rect != b.rect {
                next.insert(b.id, rect);
            }
        }
        let changed = session.output_rects != next;
        session.output_rects = next;
        changed
    }

    /// Ends the runs of code blocks that are gone, and forgets their sessions.
    pub fn prune(&mut self, doc: &Document) {
        self.store.retain(|id| {
            doc.layers().iter().flat_map(|l| doc.blocks(l.id)).any(|b| {
                matches!(&b.kind, BlockKind::Page(page) if code::find(&page.nodes, id).is_some())
            })
        });
    }
}

/// A page's rect and, in world space, the box of the code block `id` in it, a node's or a cell's.
pub fn code_box(
    doc: &Document,
    session: &Session,
    frame: BlockId,
    id: Id,
) -> Option<([f32; 4], [f32; 4])> {
    let laid = session.flow.laid_of(doc, frame)?;
    let b = match laid.code_box_of(id) {
        Some(b) => b,
        None => {
            let nodes = doc.nodes(frame);
            cell_box(&laid, nodes, code::find(nodes, id)?)?
        }
    };
    place(doc, session, frame, b)
}

/// The box of a cell's code block, in frame space.
pub(super) fn cell_box(laid: &Laid, nodes: &[Node], at: CodeAt) -> Option<[f32; 4]> {
    let (row, col, start) = at.cell?;
    let Kind::Table(t) = &nodes.get(at.node)?.kind else {
        return None;
    };
    let cell = CellRef {
        node: at.node,
        row,
        col,
    };
    laid.cell_code_box(cell, start..start + t.block_text(row, col, start).len())
}

fn place(
    doc: &Document,
    session: &Session,
    frame: BlockId,
    b: [f32; 4],
) -> Option<([f32; 4], [f32; 4])> {
    let (_, fb) = doc.find_block(frame)?;
    let fr = session.block_rect(fb);
    let b = [fr[0] + b[0], fr[1] + b[1], b[2], b[3]];
    Some((fr, session.block_affine(fb).map_or(b, |a| a.bounds(b))))
}

impl CanvasView {
    /// Runs or stops the code block at `at`; `block` is its node, or the table holding it.
    pub(crate) fn toggle_run(
        &mut self,
        frame: BlockId,
        block: Id,
        cell: Option<(usize, usize, usize)>,
        cx: &mut Context<Self>,
    ) {
        let nodes = self.doc.nodes(frame);
        let Some(node) = nodes.iter().position(|n| n.id == block) else {
            return;
        };
        let at = CodeAt { node, cell };
        if let Some(id) = run_id(nodes, at).filter(|&id| self.runs.running(id)) {
            self.runs.stop(id);
            return cx.notify();
        }
        if !cx.try_global::<Gate>().is_some_and(|g| (g.0)(cx)) {
            return;
        }
        let Some((lang, source)) = code::concat(nodes, at) else {
            return;
        };
        let Some(laid) = self.session.flow.laid_of(&self.doc, frame) else {
            return;
        };
        let local = match cell {
            None => laid.code_box_of(block),
            Some(_) => cell_box(&laid, nodes, at),
        };
        let Some((_, b)) = local.and_then(|b| place(&self.doc, &self.session, frame, b)) else {
            return;
        };
        drop(laid);
        // A cell block takes an id the first time it runs, so that its card can name it.
        let id = match cell {
            None => Some(block),
            Some((row, col, start)) => {
                let Some(Kind::Table(t)) = nodes.get(node).map(|n| &n.kind) else {
                    return;
                };
                let Some(col) = t.columns.get(col).cloned() else {
                    return;
                };
                self.doc
                    .identify_table_cell_code(frame, node, row, &col, start)
            }
        };
        let Some(id) = id else { return };
        card::ensure_card(&mut self.doc, frame, id, b[1]);
        self.runs.store.execute(id, lang, &source);
        self.poll_runs(cx);
        cx.notify();
    }

    fn poll_runs(&mut self, cx: &mut Context<Self>) {
        if self.runs.task.is_some() || !self.runs.live() {
            return;
        }
        self.runs.task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let more = this.update(cx, |v, cx| {
                    let r = &mut v.runs;
                    r.dirty |= r.store.poll();
                    let live = r.live();
                    if r.dirty && (!live || r.last_notify.elapsed() >= FLUSH) {
                        (r.dirty, r.last_notify) = (false, Instant::now());
                        cx.notify();
                    }
                    if !live {
                        r.task = None;
                    }
                    live
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Whether the selected card can detach, and if so whether it is disabled; `None` when there is nothing to detach.
    pub(crate) fn detach_ui(&self) -> Option<bool> {
        let Some(ElementHandle::Block(id)) = self
            .session
            .selected
            .as_ref()
            .filter(|_| self.session.group().is_empty())
        else {
            return None;
        };
        let (_, b) = self.doc.find_block(*id)?;
        let BlockKind::CodeOutput {
            source: OutputSource::Live { node: n, .. },
            ..
        } = b.kind
        else {
            return None;
        };
        self.runs.store.get(n).map(|s| s.running())
    }

    pub(crate) fn detach_card(&mut self) {
        let Some(ElementHandle::Block(id)) = self.session.selected.clone() else {
            return;
        };
        let Some((_, b)) = self.doc.find_block(id) else {
            return;
        };
        let rect = self.session.block_rect(b);
        if card::detach(&mut self.doc, &self.runs.store, id, rect) {
            self.session.output_rects.remove(&id);
        }
    }
}
