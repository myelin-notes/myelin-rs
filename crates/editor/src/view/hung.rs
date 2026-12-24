use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    sync::Arc,
};

use gpui_wgpu::wgpu;
use myelin_core::{
    anchor,
    block::{Block, BlockId, BlockKind, Id},
    doc::{Document, FallbackInk},
    stroke,
};

use crate::{
    blocks::page::flow::Flow, gpu::GpuInk, ink::Ink, render::Renderer,
    session::world_ink_geometry,
};

/// The ink attached to one page or PDF, uploaded where the document places it.
pub(super) struct Hung {
    pub ink: Ink,
    pub gpu: GpuInk,
    /// The paint runs that name it, each with its first slot.
    runs: Vec<(Arc<[Id]>, u32)>,
    seen: Option<(u64, u64)>,
    strokes: Vec<(Id, u64)>,
}

pub(super) enum Source<'a> {
    Pdf(Arc<FallbackInk>),
    Page(&'a anchor::Ink, [f32; 2]),
}

impl Source<'_> {
    pub fn geometry(&self) -> Option<stroke::Geometry> {
        match self {
            Self::Pdf(ink) => Some(world_ink_geometry(ink)),
            Self::Page(ink, at) => ink
                .geometry()
                .mapped(|[x, y, r]| [x + at[0], y + at[1], r], None),
        }
    }

    /// Changes whenever the stroke would be uploaded differently.
    fn mark(&self) -> u64 {
        let (points, wide, at) = match self {
            Self::Pdf(ink) => (&ink.points, &ink.wide, [0.; 2]),
            Self::Page(ink, at) => (&ink.points, &ink.wide, *at),
        };
        let mut hasher = DefaultHasher::new();
        hasher.write(bytemuck::cast_slice(points));
        for sample in wide {
            hasher.write(bytemuck::cast_slice(&sample.gpu_words()));
        }
        at.map(f32::to_bits).hash(&mut hasher);
        hasher.finish()
    }
}

impl Hung {
    pub fn new(device: &wgpu::Device, renderer: &Renderer) -> Self {
        Self {
            ink: Ink::default(),
            gpu: GpuInk::new(device, renderer.points_layout().clone()),
            runs: Vec::new(),
            seen: None,
            strokes: Vec::new(),
        }
    }

    /// Uploads what changed since the last frame. `runs` are the paint runs that name `frame`.
    pub fn sync(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        doc: &Document,
        frame: &Block,
        runs: Vec<Arc<[Id]>>,
        flow: &Flow,
    ) {
        let now = Some((doc.blocks_rev(), flow.signature(frame.id)));
        // The runs are held, so another document's can't take their addresses.
        let same = self.runs.len() == runs.len()
            && self
                .runs
                .iter()
                .zip(&runs)
                .all(|(a, b)| Arc::ptr_eq(&a.0, b));
        if same && self.seen == now {
            return;
        }
        self.seen = now;
        let sources = sources(doc, frame, flow);
        let mut start = 0;
        self.runs = runs
            .into_iter()
            .map(|ids| {
                let first = start;
                start += ids.len() as u32;
                (ids, first)
            })
            .collect();
        let ids = self.runs.iter().flat_map(|run| run.0.iter());
        let strokes: Vec<_> = ids
            .map(|id| (*id, sources.get(id).map_or(0, Source::mark)))
            .collect();
        self.ink.follow(&mut self.strokes, strokes, |id| {
            sources.get(&id).and_then(Source::geometry)
        });
        self.gpu.sync(device, queue, &mut self.ink);
    }

    pub fn slots(&self, ids: &Arc<[Id]>) -> Range<u32> {
        let run = self.runs.iter().find(|run| Arc::ptr_eq(&run.0, ids));
        run.map_or(0..0, |(ids, start)| *start..*start + ids.len() as u32)
    }
}

/// The ink of `frame` where the document places it.
pub(super) fn sources<'a>(
    doc: &Document,
    frame: &'a Block,
    flow: &Flow,
) -> HashMap<Id, Source<'a>> {
    match &frame.kind {
        BlockKind::Page(page) => {
            let origins = flow.origins(frame.id);
            let place = |ink: &anchor::Ink| {
                let [x, y] = origins.get(&ink.id).copied().unwrap_or_default();
                [frame.rect[0] + x, frame.rect[1] + y]
            };
            let source = |ink| (ink, place(ink));
            page.ink
                .iter()
                .map(source)
                .map(|(ink, at)| (ink.id, Source::Page(ink, at)))
                .collect()
        }
        _ => doc
            .pdf_ink()
            .into_iter()
            .filter(|ink| ink.page == frame.id)
            .map(|ink| (ink.id, Source::Pdf(ink)))
            .collect(),
    }
}

pub(super) fn frame_of(doc: &Document, id: BlockId) -> Option<&Block> {
    doc.find_block(id).map(|(_, block)| block)
}
