use std::{collections::HashMap, time::Duration};

use gpui::{App, Context, Global, Task};
use myelin_core::{
    block::{BlockId, BlockKind, Id, OutputPlacement, OutputSource, Sizing},
    code,
    doc::{Document, ElementHandle},
};
use web_time::Instant;

use super::{
    card,
    html::Frames,
    media::Media,
    store::{OutputId, Store},
};
use crate::{session::Session, view::CanvasView};

const POLL: Duration = Duration::from_millis(50);
const FLUSH: Duration = Duration::from_millis(64);

/// Installed by the app where code can run; its answer says whether this user may run it.
pub struct Gate(pub fn(&App) -> bool);

impl Global for Gate {}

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

    /// Ends the runs of code nodes that are gone, and forgets their sessions.
    pub fn prune(&mut self, doc: &Document) {
        self.store.retain(|id| {
            doc.layers().iter().flat_map(|l| doc.blocks(l.id)).any(|b| {
                matches!(&b.kind, BlockKind::Page(page) if page.nodes.iter().any(|n| n.id == id))
            })
        });
    }
}

/// A page's rect and, in world space, the box of the code node `node` in it.
pub fn code_box(
    doc: &Document,
    session: &Session,
    frame: BlockId,
    node: Id,
) -> Option<([f32; 4], [f32; 4])> {
    let (_, fb) = doc.find_block(frame)?;
    let fr = session.block_rect(fb);
    let b = session.flow.laid_of(doc, frame)?.code_box_of(node)?;
    let b = [fr[0] + b[0], fr[1] + b[1], b[2], b[3]];
    Some((fr, session.block_affine(fb).map_or(b, |a| a.bounds(b))))
}

impl CanvasView {
    pub(crate) fn toggle_run(&mut self, frame: BlockId, node: Id, cx: &mut Context<Self>) {
        if self.runs.running(node) {
            self.runs.stop(node);
            return cx.notify();
        }
        if !cx.try_global::<Gate>().is_some_and(|g| (g.0)(cx)) {
            return;
        }
        let nodes = self.doc.nodes(frame);
        let Some((lang, source)) = nodes
            .iter()
            .position(|n| n.id == node)
            .and_then(|i| code::concat(nodes, i))
        else {
            return;
        };
        let Some((_, b)) = code_box(&self.doc, &self.session, frame, node) else {
            return;
        };
        card::ensure_card(&mut self.doc, frame, node, b[1]);
        self.runs.store.execute(node, lang, &source);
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
