use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

use gpui::{Context, PathPromptOptions, Window};
use hayro::{
    RenderCache, RenderSettings, render_into,
    hayro_interpret::{InterpreterSettings, util::TransformExt},
    hayro_syntax::Pdf,
    kurbo::Affine,
    vello_cpu::{
        self, Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit,
        color::palette::css::WHITE,
    },
};
use myelin_core::{doc::ElementHandle, block::{BlobId, BlockKind}};

use super::{RendererInit, PrepareCtx};
use crate::{
    render::Quad,
    textures::{Raster, bucket},
    session::Tool,
    view::CanvasView,
};
use layout::Tile;

mod layout;
mod parse;

const MARGIN_PX: f32 = 256.0;
const MAX_ANCESTOR: i32 = 3;
// Frames a parsed doc survives without being visible.
const DOC_TTL: u64 = 1000;

struct CachedPdf {
    // None: the blob failed to parse, so don't retry every frame.
    pdf: Option<Arc<Pdf>>,
    seen: u64,
}

pub struct PdfRenderer {
    docs: HashMap<BlobId, CachedPdf>,
    tick: u64,
}

impl PdfRenderer {
    pub fn new(_init: &RendererInit) -> Self {
        Self { docs: HashMap::new(), tick: 0 }
    }

    pub fn prepare(&mut self, ctx: &mut PrepareCtx) {
        let ppu = ctx.px_per_unit();
        let m = MARGIN_PX / ppu;
        let min = [-ctx.offset[0] - m, -ctx.offset[1] - m];
        let max = [ctx.viewport_px[0] / ppu - ctx.offset[0] + m, ctx.viewport_px[1] / ppu - ctx.offset[1] + m];
        for item in ctx.blocks {
            let BlockKind::Pdf { blob, pages } = &item.el.kind else { continue };
            let Some(pdf) = self.doc(blob, ctx) else { continue };
            let s = layout::scale(pages, item.rect);
            if !(s.is_finite() && s > 0.0) {
                continue;
            }
            let rects = layout::page_rects(pages, item.rect);
            let b = bucket(ppu * s);
            for i in layout::visible_pages(&rects, min, max) {
                let (r, size) = (rects[i], pages[i]);
                ctx.quads.push(Quad::solid(r, [1.0; 4]));
                let base = layout::base_density(size);
                let key = key(blob, i, None);
                let job = pdf.clone();
                ctx.textures.request(key, 0, move || render(&job, i, base, [0.0; 2], base_px(size, base)));
                if let Some(e) = ctx.textures.best(key, 0) {
                    let mut q = Quad::textured(r, e.key, 1.0);
                    q.uv = layout::sub_uv([0.0; 2], base, [e.width, e.height], [0.0, 0.0, size[0], size[1]]);
                    ctx.quads.push(q);
                }
                let vis = [(min[0] - r[0]) / s, (min[1] - r[1]) / s, (max[0] - r[0]) / s, (max[1] - r[1]) / s];
                for t in layout::tiles(size, vis, b) {
                    let pts = t.pts(size);
                    let at = |p: [f32; 4]| [r[0] + p[0] * s, r[1] + p[1] * s, (p[2] - p[0]) * s, (p[3] - p[1]) * s];
                    let exact = key_of(blob, i, t);
                    let (px, d) = (t.px(size), layout::density(b));
                    let job = pdf.clone();
                    ctx.textures.request(exact, 0, move || render(&job, i, d, [pts[0], pts[1]], px));
                    // Draw this tile, else the nearest coarser tile that already has pixels.
                    let found = (0..=MAX_ANCESTOR).find_map(|l| {
                        let a = t.ancestor(l);
                        ctx.textures.best(key_of(blob, i, a), 0).map(|e| (a, e))
                    });
                    if let Some((a, e)) = found {
                        let origin = a.pts(size);
                        let uv = layout::sub_uv([origin[0], origin[1]], layout::density(a.bucket), [e.width, e.height], pts);
                        let mut q = Quad::textured(at(pts), e.key, 1.0);
                        q.uv = uv;
                        ctx.quads.push(q);
                    }
                }
            }
        }
    }

    pub fn end_frame(&mut self) {
        self.tick += 1;
        let tick = self.tick;
        self.docs.retain(|_, d| tick - d.seen < DOC_TTL);
    }

    fn doc(&mut self, blob: &BlobId, ctx: &PrepareCtx) -> Option<Arc<Pdf>> {
        let tick = self.tick;
        let doc = self.docs.entry(blob.clone()).or_insert_with(|| {
            let pdf = ctx.blobs.get(blob).and_then(|b| catch_unwind(|| Pdf::new(Arc::new(b)).ok()).ok().flatten());
            CachedPdf { pdf: pdf.map(Arc::new), seen: tick }
        });
        doc.seen = tick;
        doc.pdf.clone()
    }

    /// Prompts for a PDF and adds it to the active layer; may complete asynchronously through `cx`.
    pub fn import(&mut self, window: &mut Window, cx: &mut Context<CanvasView>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        let vp = window.viewport_size();
        let vp = [vp.width.as_f32(), vp.height.as_f32()];
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let bytes: Arc<[u8]> = std::fs::read(&path).map_err(|e| e.to_string())?.into();
                    let pages = parse::page_sizes(&bytes)?;
                    Ok::<_, String>((bytes, pages))
                })
                .await;
            let (bytes, pages) = match loaded {
                Ok(l) => l,
                Err(e) => return log::error!("PDF import failed: {e}"),
            };
            let _ = this.update(cx, |view, cx| {
                let (doc, s) = (&mut view.doc, &mut view.session);
                let [w, h] = layout::natural_size(&pages);
                let (min, max) = s.camera.visible(vp);
                let x = (min[0] + max[0] - w) / 2.0;
                // A tall document starts at the top of the view rather than its middle.
                let y = if h > max[1] - min[1] { min[1] + 24.0 / s.camera.zoom } else { (min[1] + max[1] - h) / 2.0 };
                let layer = s.active_layer(doc).unwrap_or_else(|| doc.add_layer());
                s.set_active_layer(doc, layer);
                let blob = doc.blobs.insert(bytes);
                if let Some(id) = doc.add_block(layer, [x, y, w, h], BlockKind::Pdf { blob, pages }) {
                    s.set_tool(Tool::Select);
                    s.selected = Some(ElementHandle::Block(id));
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn base_px(size: [f32; 2], d: f32) -> [u32; 2] {
    [((size[0] * d).ceil() as u32).max(1), ((size[1] * d).ceil() as u32).max(1)]
}

fn key(blob: &str, page: usize, tile: Option<Tile>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (blob, page, tile.map(|t| (t.bucket, t.tx, t.ty))).hash(&mut h);
    h.finish()
}

fn key_of(blob: &str, page: usize, tile: Tile) -> u64 {
    key(blob, page, Some(tile))
}

/// Renders the page region whose top-left is `origin` (points) at `density` px/pt into a white `px` raster.
fn render(pdf: &Pdf, page: usize, density: f32, origin: [f32; 2], px: [u32; 2]) -> Option<Raster> {
    let (w, h) = (u16::try_from(px[0]).ok()?, u16::try_from(px[1]).ok()?);
    catch_unwind(AssertUnwindSafe(|| {
        let page = pdf.pages().get(page)?;
        let cache = RenderCache::new();
        // Single-threaded: the cache already runs jobs in parallel.
        let mut ctx = RenderContext::new_with(w, h, vello_cpu::RenderSettings { num_threads: 0, ..Default::default() });
        let mut pixmap = Pixmap::new(w, h);
        let transform = Affine::scale(f64::from(density))
            * Affine::translate((-f64::from(origin[0]), -f64::from(origin[1])))
            * page.initial_transform(true).to_kurbo();
        render_into(page, &cache, &InterpreterSettings::default(), &RenderSettings::default(), &mut ctx, transform);
        ctx.flush();
        ctx.render_with(
            &mut pixmap,
            &mut Resources::default(),
            RasterizerSettings { target_init: TargetInit::Clear(WHITE), ..Default::default() },
        );
        Some(Raster { width: px[0], height: px[1], rgba: pixmap.data_as_u8_slice().to_vec() })
    }))
    .ok()
    .flatten()
}
