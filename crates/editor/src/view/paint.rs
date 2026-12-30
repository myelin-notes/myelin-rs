use std::{collections::HashMap, ops::Range, sync::Arc};

use gpui::App;
use gpui_wgpu::wgpu;
use myelin_core::{
    block::{Block, BlockId, BlockKind, Id},
    camera::{Camera, Rect},
    doc::{CanvasPattern, Document, Layer, LayerId, PaintRun},
    stroke,
    transform::Affine,
};
use ui::Theme;

use super::{
    Gpu, LayerGpu,
    hud::{self, CanvasAppearance, CanvasTileSource, DeviceCanvasStyle},
    hung::{self, Hung},
};
use crate::{
    blocks::{PrepareCtx, VisibleBlock, audio::AudioIo, page::widget, shape},
    gpu::GpuInk,
    ink::{self, Ink, StrokeDrag},
    palette::{self, Palette},
    render::{FillVertex, Frame, LayerDraw, Placed, Quad, target_color},
    session::{Session, world_ink_geometry},
    textures::TextureKey,
};

const MARGIN_PX: f32 = 2.0;
const CULL_MARGIN_PX: f32 = 64.0;

/// World-space corners.
type Area = [[f32; 2]; 2];

fn overlaps([min, max]: Area, [x, y, right, bottom]: [f32; 4]) -> bool {
    x <= max[0] && y <= max[1] && right >= min[0] && bottom >= min[1]
}

/// What one render shows of the canvas besides the document itself.
pub(super) struct Scene {
    camera: Camera,
    /// In logical pixels.
    viewport: [f32; 2],
    scale: f32,
    style: CanvasAppearance,
    /// The stroke being drawn, and the colour it previews.
    live: Option<stroke::Geometry>,
    live_color: Option<(u8, [u8; 3])>,
    drags: Vec<StrokeDrag>,
    editing: Option<BlockId>,
    /// Blocks draw without what only the window can show.
    still: bool,
}

impl Scene {
    pub fn window(
        doc: &Document,
        session: &Session,
        origin: [f32; 2],
        viewport: [f32; 2],
        scale: f32,
        cx: &App,
    ) -> Self {
        let mut camera = Camera::default();
        camera.zoom = session.camera.zoom;
        camera.offset = [0, 1].map(|i| session.camera.offset[i] - origin[i] / camera.zoom);
        let defaults = cx
            .try_global::<DeviceCanvasStyle>()
            .cloned()
            .unwrap_or_default();
        let pen = session.live_pen().unwrap_or_default();
        let mut points: Vec<_> = session.live_points().copied().collect();
        stroke::dedupe(&mut points);
        Self {
            camera,
            viewport,
            scale,
            style: hud::appearance(&doc.canvas_style(), &doc.blobs, &defaults),
            live: stroke::from_pen_points(&points, pen.color, pen.dashed.then_some(pen.width)),
            live_color: session.live_color(),
            drags: session.stroke_drags(doc),
            editing: session.editing(),
            still: false,
        }
    }

    /// A thumbnail: the document alone, on the theme's plain background as in the legacy app.
    pub fn still(camera: Camera, viewport: [f32; 2]) -> Self {
        Self {
            camera,
            viewport,
            scale: 1.0,
            style: CanvasAppearance {
                pattern: CanvasPattern::Blank,
                background: None,
                pattern_color: None,
                tile: None,
            },
            live: None,
            live_color: None,
            drags: Vec::new(),
            editing: None,
            still: true,
        }
    }

    /// The world area that shows, grown by `margin` px.
    fn area(&self, margin: f32) -> Area {
        let Rect { min, max } = self.camera.visible(Rect::sized(self.viewport));
        let m = margin / self.camera.zoom;
        [[min[0] - m, min[1] - m], [max[0] + m, max[1] + m]]
    }
}

/// What a frame is built in, kept for its allocations.
#[derive(Default)]
pub(super) struct Buffers {
    live: Vec<[u32; 2]>,
    /// Page ink and shape outlines.
    anchored: Vec<[u32; 2]>,
    full: Vec<[u32; 4]>,
    fills: Vec<FillVertex>,
    fill_scratch: Vec<[f32; 2]>,
    quads: Vec<Quad>,
    placed: Vec<Placed>,
    /// Ranges of uploaded ink, by the position of the group that draws them.
    ranges: Vec<Vec<Range<u32>>>,
    /// Per visible layer, the ranges of its strokes being moved, drawn from its buffer at an offset.
    moved: Vec<Vec<Range<u32>>>,
    pub drag: ink::DragPlan,
}

/// One submission: a visible block or a contiguous run of ink. Culled blocks don't break ink runs.
#[derive(Default)]
struct Group {
    /// Index into `Painter::layers`.
    layer: usize,
    /// Index into `Buffers::placed`.
    transform: Option<usize>,
    quads: Range<usize>,
    anchored: Range<u32>,
    fills: Range<u32>,
    full: Vec<Range<u32>>,
    /// Draws the uploaded ink in `Buffers::ranges` at this group's position.
    stored: bool,
    /// The frame whose attached ink `stored` means, and its level of detail; `None` is the layer's own.
    hung: Option<(BlockId, usize)>,
    /// The layer's top group, which its live and dragged ink draws with.
    last: bool,
}

fn append_full(
    stream: &mut Vec<[u32; 4]>,
    samples: impl IntoIterator<Item = stroke::Sample>,
) -> Range<u32> {
    let start = stream.len() as u32;
    stream.extend(samples.into_iter().map(stroke::Sample::gpu_words));
    start..stream.len() as u32
}

/// Adds ink that isn't uploaded to the end of `runs`.
fn push_ink(runs: &mut Vec<Group>, geometry: stroke::Geometry, buf: &mut Buffers) {
    match geometry {
        stroke::Geometry::Packed(words) => {
            let start = buf.anchored.len() as u32;
            buf.anchored.extend(words);
            let end = buf.anchored.len() as u32;
            if let Some(last) = runs.last_mut()
                && !last.anchored.is_empty()
                && last.anchored.end == start
            {
                last.anchored.end = end;
            } else {
                runs.push(Group {
                    anchored: start..end,
                    ..Default::default()
                });
            }
        }
        stroke::Geometry::Wide(samples) => {
            let range = append_full(&mut buf.full, samples);
            if let Some(last) = runs.last_mut()
                && !last.full.is_empty()
            {
                last.full.push(range);
            } else {
                runs.push(Group {
                    full: vec![range],
                    ..Default::default()
                });
            }
        }
    }
}

struct Painter<'a> {
    doc: &'a Document,
    session: &'a Session,
    scene: &'a Scene,
    th: &'a Theme,
    srgb: bool,
    layers: Vec<&'a Layer>,
    orders: Vec<Vec<PaintRun>>,
    /// What shows of the ink, and of the blocks, which may draw past their rects.
    area: Area,
    block_area: Area,
    lod: usize,
}

#[derive(Default)]
struct Blocks {
    groups: HashMap<(LayerId, BlockId), Group>,
    /// Visible blocks with a transform: their slot in `Buffers::placed` and the layout area that shows.
    transformed: HashMap<BlockId, (usize, Area)>,
}

impl Gpu {
    fn sync_layers(&mut self, doc: &Document) {
        self.layers.retain(|id, c| {
            doc.layers()
                .iter()
                .any(|l| l.id == *id && l.epoch() == c.ink.epoch())
        });
        let (device, queue) = (self.ctx.device(), self.ctx.queue());
        for l in doc.layers() {
            let cache = self.layers.entry(l.id).or_insert_with(|| LayerGpu {
                ink: Ink::default(),
                gpu: GpuInk::new(device, self.renderer.points_layout().clone()),
            });
            cache.ink.sync(doc, l);
            cache.gpu.sync(device, queue, &mut cache.ink);
        }
    }

    /// Draws `scene` to `target`, `size` px large, and returns how many instances that took.
    pub fn paint(
        &mut self,
        buf: &mut Buffers,
        (doc, session, audio): (&Document, &Session, &AudioIo),
        scene: &Scene,
        (target, size): (&wgpu::TextureView, [u32; 2]),
        th: &Theme,
        cx: &App,
    ) -> u32 {
        self.sync_layers(doc);
        let srgb = self.ctx.texture_format().is_srgb();
        let mut colors = Palette::of(doc);
        if let Some((index, rgb)) = scene.live_color {
            colors.preview(index, rgb);
        }
        self.renderer
            .set_palette(self.ctx.queue(), &colors, palette::ink(th), srgb);
        session.flow.set_shaper(self.page.shaper(&doc.blobs));

        let layers: Vec<_> = doc.layers().iter().filter(|l| l.visible).collect();
        let painter = Painter {
            doc,
            session,
            scene,
            th,
            srgb,
            orders: layers.iter().map(|l| l.paint_order()).collect(),
            layers,
            area: scene.area(MARGIN_PX),
            block_area: scene.area(CULL_MARGIN_PX),
            lod: ink::lod_level(scene.camera.zoom),
        };
        let live_full = painter.start(buf);
        let tile = painter.tile(self, buf);
        let mut blocks = painter.prepare_blocks(self, buf, audio, cx);
        painter.sync_attached(self);
        painter.shapes(self.renderer.colors(), &mut blocks, buf);
        let loose = painter.loose_ink(buf);
        let groups = Grouping::new(&painter, self, buf, blocks).run(loose, live_full);
        painter.submit(self, buf, &groups, tile, (target, size))
    }
}

impl<'a> Painter<'a> {
    /// Empties the buffers and puts the live stroke in them; its range in `full` if it is full precision.
    fn start(&self, buf: &mut Buffers) -> Option<Range<u32>> {
        buf.live.clear();
        buf.anchored.clear();
        buf.full.clear();
        buf.fills.clear();
        buf.quads.clear();
        buf.placed.clear();
        buf.moved.resize_with(self.layers.len(), Vec::new);
        // Like myelin's per-element offset: a pure move redraws the strokes' uploaded records shifted, so a drag costs nothing per point.
        buf.drag.start(&self.scene.drags, self.lod);
        match self.scene.live.as_ref()? {
            stroke::Geometry::Packed(words) => {
                buf.live.extend(words.iter().copied());
                buf.live.extend([[0; 2]; 2]);
                None
            }
            stroke::Geometry::Wide(samples) => {
                Some(append_full(&mut buf.full, samples.iter().copied()))
            }
        }
    }

    /// The canvas's background image, as the first quad.
    fn tile(&self, gpu: &mut Gpu, buf: &mut Buffers) -> Option<TextureKey> {
        let CanvasTileSource {
            blob,
            bytes,
            world_size: [tw, th],
        } = self.scene.style.tile.clone()?;
        let key = widget::key("canvas-tile", &blob, false);
        if let Some(bytes) = bytes {
            gpu.textures
                .request(key, 0, move || widget::decode_raster(&bytes));
        }
        gpu.textures.best(key, 0)?;
        let camera = &self.scene.camera;
        let [w, h] = self.scene.viewport.map(|v| v / camera.zoom);
        let [x, y] = camera.offset.map(|v| -v);
        let [u, v] = [(x.rem_euclid(tw) / tw), (y.rem_euclid(th) / th)];
        if ![w / tw, h / th].iter().all(|size| size.is_finite()) {
            return None;
        }
        let mut quad = Quad::textured([x, y, w, h], (key, 0), 1.0);
        quad.uv = [u, v, u + w / tw, v + h / th];
        buf.quads.push(quad);
        Some((key, 0))
    }

    /// The layer's blocks that show, with the transforms of those that have one.
    fn visible_blocks(
        &self,
        l: &Layer,
        placed: &mut Vec<Placed>,
        transformed: &mut HashMap<BlockId, (usize, Area)>,
    ) -> Vec<VisibleBlock<'a>> {
        let mut blocks = Vec::new();
        for e in self.doc.blocks(l.id) {
            let rect = self.session.block_rect(e);
            let mut bounds = if matches!(e.kind, BlockKind::Pdf { .. }) {
                self.doc.pdf_display_rect(e.id, rect).unwrap_or(rect)
            } else {
                rect
            };
            let affine = self.session.block_affine(e);
            if let Some(affine) = affine {
                bounds = affine.bounds(bounds);
            }
            let [x, y, w, h] = bounds;
            if !overlaps(self.block_area, [x, y, x + w, y + h]) {
                continue;
            }
            if let Some(affine) = affine {
                // A collapsed or unrepresentable transform draws nothing.
                let Some((slot, inverse)) =
                    Placed::new(affine, [rect[0], rect[1]]).zip(affine.inverse())
                else {
                    continue;
                };
                transformed.insert(e.id, (placed.len(), mapped(inverse, self.block_area)));
                placed.push(slot);
            }
            blocks.push(VisibleBlock { el: e, rect });
        }
        blocks
    }

    fn prepare_blocks(
        &self,
        gpu: &mut Gpu,
        buf: &mut Buffers,
        audio: &AudioIo,
        cx: &App,
    ) -> Blocks {
        let Scene {
            camera,
            viewport,
            scale,
            ..
        } = self.scene;
        let (scale, viewport_px) = (*scale, viewport.map(|v| v * scale));
        let [card, soft] =
            [self.th.tokens.palette.card, self.th.tokens.palette.fg_soft].map(|h| {
                let [r, g, b, _] = rgba(h);
                target_color([r, g, b, 1.0], self.srgb)
            });
        let slots = self.session.flow.slots(self.doc);
        let mut out = Blocks::default();
        for l in &self.layers {
            let blocks = self.visible_blocks(l, &mut buf.placed, &mut out.transformed);
            let mut ctx = PrepareCtx {
                layer: l.id,
                blocks: &[],
                offset: camera.offset,
                zoom: camera.zoom,
                scale,
                viewport_px,
                device: gpu.ctx.device(),
                queue: gpu.ctx.queue(),
                textures: &mut gpu.textures,
                blobs: &self.doc.blobs,
                blocks_rev: self.doc.blocks_rev(),
                slots: &slots,
                flow: &self.session.flow,
                quads: &mut buf.quads,
                colors: gpu.renderer.colors(),
                dark: self.th.dark,
                card,
                soft,
                editing: self.scene.editing,
                still: self.scene.still,
            };
            for block in blocks.chunks(1) {
                let VisibleBlock { el, rect } = &block[0];
                let start = ctx.quads.len();
                ctx.blocks = block;
                // A transformed block is prepared against a camera over its own layout space.
                (ctx.offset, ctx.zoom, ctx.viewport_px) = match out.transformed.get(&el.id) {
                    Some(&(slot, [min, max])) => {
                        let zoom = camera.zoom * buf.placed[slot].stretch;
                        let size = [0, 1].map(|i| (max[i] - min[i]) * zoom * scale);
                        ([-min[0], -min[1]], zoom, size)
                    }
                    None => (camera.offset, camera.zoom, viewport_px),
                };
                match el.kind {
                    BlockKind::Pdf { .. } => gpu.pdf.prepare(&mut ctx, self.doc),
                    BlockKind::Latex { .. } => gpu.latex.prepare(&mut ctx),
                    BlockKind::Audio { .. } => gpu.audio.prepare(
                        &mut ctx,
                        &mut gpu.text,
                        audio,
                        self.doc,
                        self.th,
                        self.srgb,
                        cx,
                    ),
                    BlockKind::Text { .. } => gpu.text.prepare(&mut ctx, self.doc),
                    BlockKind::Image(_) => {
                        let crop = self.session.crop_of(self.doc, el.id);
                        let crop = crop.filter(|_| !self.scene.still);
                        crate::blocks::image::prepare(&mut ctx, crop)
                    }
                    // The legacy app's thumbnails leave flags out.
                    BlockKind::Flag { .. } if ctx.still => {}
                    BlockKind::Flag { .. } => {
                        crate::blocks::flag::prepare(&mut ctx, &self.session.flag_types)
                    }
                    BlockKind::Page(_) => gpu.page.prepare(&mut ctx, &mut gpu.text.glyphs),
                    // Its output is a web view or gpui elements, which a still can't hold.
                    BlockKind::CodeOutput { .. } if ctx.still => {
                        let fill = ctx.soft.map(|v| v * 0.13);
                        ctx.quads.push(Quad::rounded(*rect, 10.0, fill));
                    }
                    BlockKind::CodeOutput { .. } => {}
                    BlockKind::Widget { .. } => {
                        crate::blocks::widget::prepare(&mut ctx, self.srgb)
                    }
                    BlockKind::Shape { .. } => {} // drawn with the ink so it layers and previews drags like a stroke
                }
                if start < ctx.quads.len() {
                    let quads = start..ctx.quads.len();
                    out.groups.entry((l.id, el.id)).or_default().quads = quads;
                }
            }
        }
        out
    }

    fn sync_attached(&self, gpu: &mut Gpu) {
        let mut runs = HashMap::<BlockId, Vec<_>>::new();
        for run in self.orders.iter().flatten() {
            if let PaintRun::Ink(frame, ids) = run {
                runs.entry(*frame).or_default().push(ids.clone());
            }
        }
        gpu.hung.retain(|frame, _| runs.contains_key(frame));
        let (device, queue) = (gpu.ctx.device(), gpu.ctx.queue());
        for (id, runs) in runs {
            if let Some(frame) = hung::frame_of(self.doc, id) {
                gpu.hung
                    .entry(id)
                    .or_insert_with(|| Hung::new(device, &gpu.renderer))
                    .sync((device, queue), self.doc, frame, runs, &self.session.flow);
            }
        }
    }

    fn shapes(&self, colors: &[[f32; 4]; 256], blocks: &mut Blocks, buf: &mut Buffers) {
        for l in &self.layers {
            for b in self.doc.blocks(l.id) {
                let Some(geom) = self.session.block_shape(b) else {
                    continue;
                };
                let start = (buf.anchored.len() as u32, buf.fills.len() as u32);
                let transformed = blocks.transformed.get(&b.id);
                let [min, max] = transformed.map_or(self.block_area, |t| t.1);
                shape::draw(
                    b,
                    geom,
                    (min, max),
                    colors,
                    &mut buf.fill_scratch,
                    &mut buf.anchored,
                    &mut buf.fills,
                );
                let end = (buf.anchored.len() as u32, buf.fills.len() as u32);
                if start != end {
                    let group = blocks.groups.entry((l.id, b.id)).or_default();
                    (group.anchored, group.fills) = (start.0..end.0, start.1..end.1);
                }
            }
        }
    }

    /// Ink whose frame can't draw it, by the layer it shows on.
    fn loose_ink(&self, buf: &mut Buffers) -> HashMap<LayerId, Vec<Group>> {
        let mut out = HashMap::<_, Vec<Group>>::new();
        for ink in self.doc.fallback_ink() {
            let geometry = match self.session.ink_preview(self.doc, ink.page, ink.id) {
                Some(map) => world_ink_geometry(&ink).mapped(map, None),
                None => Some(world_ink_geometry(&ink)),
            };
            if let Some(geometry) = geometry
                && overlaps(self.block_area, geometry.bounds())
            {
                push_ink(out.entry(ink.layer).or_default(), geometry, buf);
            }
        }
        out
    }

    fn submit(
        &self,
        gpu: &mut Gpu,
        buf: &mut Buffers,
        groups: &[Group],
        tile: Option<TextureKey>,
        (target, size): (&wgpu::TextureView, [u32; 2]),
    ) -> u32 {
        // The shader reads two records past the last stroke, where older frames leave theirs.
        if !buf.anchored.is_empty() {
            buf.anchored.extend([[0; 2]; 2]);
        }
        if !buf.full.is_empty() {
            buf.full.extend([[0; 4]; 2]);
        }
        let Scene {
            camera,
            scale,
            style,
            drags,
            ..
        } = self.scene;
        let active = self.session.active_layer(self.doc);
        let preview = self
            .layers
            .iter()
            .rposition(|l| drags.iter().any(|d| d.layer == l.id));
        let draws: Vec<_> = groups
            .iter()
            .enumerate()
            .filter(|(i, g)| g.last || !g.stored || !buf.ranges[*i].is_empty())
            .map(|(i, g)| {
                let layer = self.layers[g.layer].id;
                let (ink, buffers, lod) = match g.hung {
                    Some((frame, lod)) => {
                        let hung = &gpu.hung[&frame];
                        (&hung.ink, &hung.gpu, lod)
                    }
                    None => {
                        let own = &gpu.layers[&layer];
                        (&own.ink, &own.gpu, self.lod)
                    }
                };
                LayerDraw {
                    quads: g.quads.clone(),
                    anchored: g.anchored.clone(),
                    fills: g.fills.clone(),
                    full_ranges: &g.full,
                    bind_group: buffers.bind_group(lod),
                    highlights: ink.highlights(lod),
                    ranges: if g.stored { &buf.ranges[i] } else { &[] },
                    moved: if g.last { &buf.moved[g.layer] } else { &[] },
                    live: g.last && active == Some(layer),
                    preview: g.last && preview == Some(g.layer),
                    transform: g.transform,
                }
            })
            .collect();
        let color = |custom: Option<[u8; 3]>, inherited| {
            let rgba = match custom {
                Some([r, g, b]) => [r as f32 / 255., g as f32 / 255., b as f32 / 255., 1.],
                None => rgba(inherited),
            };
            target_color(rgba, self.srgb)
        };
        let [r, g, b, _] = color(style.background, self.th.tokens.palette.page);
        let frame = Frame {
            offset: camera.offset,
            zoom: camera.zoom,
            scale: *scale,
            viewport_px: size.map(|v| v as f32),
            // Opaque even in a still: the highlighter passes keep their coverage in the target's alpha.
            background: [r, g, b, 1.0],
            pattern: style.pattern,
            grid_color: color(style.pattern_color, self.th.tokens.palette.canvas_grid),
            tile,
            layers: &draws,
            live: &buf.live,
            preview: &buf.drag.preview,
            moved_by: buf.drag.by,
            anchored: &buf.anchored,
            full: &buf.full,
            quads: &buf.quads,
            fills: &buf.fills,
            textures: &gpu.textures,
            glyph_atlas: gpu.text.atlas_bind_group(),
            color_atlas: gpu.text.color_bind_group(),
            placed: &buf.placed,
        };
        gpu.renderer
            .draw(gpu.ctx.device(), gpu.ctx.queue(), target, &frame)
    }
}

fn rgba(color: gpui::Hsla) -> [f32; 4] {
    let c = gpui::hsla_to_rgba(color);
    [c.red, c.green, c.blue, c.alpha]
}

/// The bounds of `area` under `map`.
fn mapped(map: Affine, [min, max]: Area) -> Area {
    let [x, y, w, h] = map.bounds([min[0], min[1], max[0] - min[0], max[1] - min[1]]);
    [[x, y], [x + w, y + h]]
}

/// How a frame's ink shows now, against where it was uploaded.
#[derive(Clone, Copy)]
struct Shown {
    transform: Option<usize>,
    lod: usize,
    area: Area,
}

/// Puts everything prepared in paint order, joining what one submission can draw.
struct Grouping<'a, 'b> {
    p: &'b Painter<'a>,
    gpu: &'b Gpu,
    buf: &'b mut Buffers,
    blocks: Blocks,
    out: Vec<Group>,
    layer: usize,
    /// The group that more of the layer's uploaded ink can join: nothing has been painted over it.
    open: Option<usize>,
    shown: HashMap<BlockId, Option<Shown>>,
    dragged: HashMap<BlockId, HashMap<Id, hung::Source<'a>>>,
}

impl<'a, 'b> Grouping<'a, 'b> {
    fn new(p: &'b Painter<'a>, gpu: &'b Gpu, buf: &'b mut Buffers, blocks: Blocks) -> Self {
        Self {
            p,
            gpu,
            buf,
            blocks,
            out: Vec::new(),
            layer: 0,
            open: None,
            shown: HashMap::new(),
            dragged: HashMap::new(),
        }
    }

    fn run(
        mut self,
        mut loose: HashMap<LayerId, Vec<Group>>,
        live: Option<Range<u32>>,
    ) -> Vec<Group> {
        let p = self.p;
        let active = p.session.active_layer(p.doc);
        for (index, l) in p.layers.iter().enumerate() {
            let ink = &self.gpu.layers[&l.id].ink;
            (self.layer, self.open) = (index, None);
            let first = self.out.len();
            self.buf.drag.layer(
                p.doc,
                l.id,
                ink,
                &p.scene.drags,
                &mut Vec::new(),
                &mut self.buf.moved[index],
            );
            for run in &p.orders[index] {
                match run {
                    PaintRun::Block(id) => self.block(l.id, *id),
                    PaintRun::Ink(id, ids) => self.attached(*id, ids),
                    PaintRun::Strokes(slots) => self.strokes(l, ink, slots.clone()),
                }
            }
            for group in loose.remove(&l.id).into_iter().flatten() {
                self.push(group);
            }
            if active == Some(l.id)
                && let Some(range) = &live
            {
                self.push(Group {
                    full: vec![range.clone()],
                    ..Default::default()
                });
            }
            for (i, group) in self.out.iter().enumerate().skip(first) {
                if group.stored && group.hung.is_none() {
                    self.buf.drag.exclude_dragged(&mut self.buf.ranges[i]);
                }
            }
            // Live and dragged ink draw with the last group, which must be untransformed and the layer's own.
            if self.out[first..]
                .last()
                .is_none_or(|g| g.transform.is_some() || g.hung.is_some())
            {
                self.push(Group::default());
            }
            self.out.last_mut().unwrap().last = true;
        }
        self.buf.drag.finish();
        self.out
    }

    fn push(&mut self, group: Group) {
        self.open = None;
        self.out.push(Group {
            layer: self.layer,
            ..group
        });
    }

    /// The emptied ranges of the next group.
    fn next_ranges(&mut self) -> &mut Vec<Range<u32>> {
        let i = self.out.len();
        if self.buf.ranges.len() <= i {
            self.buf.ranges.resize_with(i + 1, Vec::new);
        }
        self.buf.ranges[i].clear();
        &mut self.buf.ranges[i]
    }

    fn block(&mut self, layer: LayerId, id: BlockId) {
        let Some(mut block) = self.blocks.groups.remove(&(layer, id)) else {
            return;
        };
        block.transform = self.blocks.transformed.get(&id).map(|t| t.0);
        // Keep adjacent quads in one texture/pipeline batch.
        if let Some(prev) = self.out.last_mut()
            && prev.layer == self.layer
            && !prev.stored
            && prev.transform == block.transform
            && prev.anchored.is_empty()
            && prev.fills.is_empty()
            && prev.full.is_empty()
            && !prev.quads.is_empty()
            && !block.quads.is_empty()
            && prev.quads.end == block.quads.start
        {
            prev.quads.end = block.quads.end;
            prev.anchored = block.anchored;
            prev.fills = block.fills;
            self.open = None;
        } else {
            self.push(block);
        }
    }

    fn strokes(&mut self, l: &Layer, ink: &Ink, slots: Range<u32>) {
        let mut start = slots.start;
        for (&index, samples) in ink.wide.range(slots.clone()) {
            let drags = &self.p.scene.drags;
            let drag = drags.iter().find(|d| d.layer == l.id && d.index == index);
            let bounds = match drag.map(|d| d.rect) {
                Some([x, y, w, h]) => [x, y, x + w, y + h],
                None => l.stroke_bounds()[index as usize],
            };
            if !overlaps(self.p.area, bounds) {
                continue;
            }
            self.packed(ink, start..index);
            let map = drag.map(|d| stroke::remap(d.base, d.rect));
            let samples = samples.iter().copied().map(|sample| stroke::Sample {
                point: map.as_ref().map_or(sample.point, |f| f(sample.point)),
                ..sample
            });
            let range = append_full(&mut self.buf.full, samples);
            self.push(Group {
                full: vec![range],
                ..Default::default()
            });
            start = index + 1;
        }
        self.packed(ink, start..slots.end);
    }

    fn packed(&mut self, ink: &Ink, slots: Range<u32>) {
        if slots.is_empty() {
            return;
        }
        let i = self.open.unwrap_or_else(|| {
            self.next_ranges();
            self.push(Group {
                stored: true,
                ..Default::default()
            });
            self.out.len() - 1
        });
        self.open = Some(i);
        let [min, max] = self.p.area;
        ink.visible_run(slots, self.p.lod, min, max, &mut self.buf.ranges[i]);
    }

    fn attached(&mut self, id: BlockId, ids: &Arc<[Id]>) {
        let Some((hung, frame)) = self.gpu.hung.get(&id).zip(hung::frame_of(self.p.doc, id))
        else {
            return;
        };
        let shown = match self.shown.get(&id) {
            Some(shown) => *shown,
            None => {
                let shown = self.show(frame);
                self.shown.insert(id, shown);
                shown
            }
        };
        let Some(shown) = shown else { return };
        let slots = hung.slots(ids);
        // What the frame's buffers can't draw: full precision ink and ink on the move.
        let mut loose: Vec<_> = hung
            .ink
            .wide
            .range(slots.clone())
            .map(|(&i, samples)| {
                let geometry = stroke::Geometry::Wide(samples.clone());
                (i, shown.transform, Some(geometry))
            })
            .collect();
        if self.p.session.moves_ink() {
            for (i, geometry) in self.moving(frame, slots.clone(), ids) {
                loose.retain(|l| l.0 != i);
                let slot = self.blocks.transformed.get(&id).map(|t| t.0);
                loose.push((i, slot, geometry));
            }
            loose.sort_unstable_by_key(|l| l.0);
        }
        let mut start = slots.start;
        for (i, transform, geometry) in loose {
            self.hung(id, &hung.ink, shown, start..i);
            start = i + 1;
            let mut runs = Vec::new();
            if let Some(geometry) = geometry {
                push_ink(&mut runs, geometry, self.buf);
            }
            for run in runs {
                self.push(Group { transform, ..run });
            }
        }
        self.hung(id, &hung.ink, shown, start..slots.end);
    }

    fn hung(&mut self, frame: BlockId, ink: &Ink, shown: Shown, slots: Range<u32>) {
        let [min, max] = shown.area;
        let ranges = self.next_ranges();
        ink.visible_run(slots, shown.lod, min, max, ranges);
        if !ranges.is_empty() {
            self.push(Group {
                transform: shown.transform,
                stored: true,
                hung: Some((frame, shown.lod)),
                ..Default::default()
            });
        }
    }

    /// `None` if the frame's transform draws nothing.
    fn show(&mut self, frame: &Block) -> Option<Shown> {
        let p = self.p;
        let (from, to) = (frame.rect, p.session.block_rect(frame));
        let drag = (from != to).then(|| match frame.kind {
            BlockKind::Page(_) => {
                Affine::between([from[0], from[1], 1., 1.], [to[0], to[1], 1., 1.])
            }
            _ => Affine::between(from, to),
        });
        let map = match (drag, p.session.block_affine(frame)) {
            (None, None) => {
                return Some(Shown {
                    transform: None,
                    lod: p.lod,
                    area: p.area,
                });
            }
            (Some(drag), Some(affine)) => drag.then(affine),
            (drag, affine) => drag.or(affine)?,
        };
        let placed = Placed::new(map, [from[0], from[1]])?;
        let area = mapped(map.inverse()?, p.area);
        let lod = ink::lod_level(p.scene.camera.zoom * placed.stretch);
        let slot = self.blocks.transformed.get(&frame.id).map(|t| t.0);
        let slot = slot.filter(|_| drag.is_none()).unwrap_or_else(|| {
            self.buf.placed.push(placed);
            self.buf.placed.len() - 1
        });
        Some(Shown {
            transform: Some(slot),
            lod,
            area,
        })
    }

    /// The frame's strokes that a drag is moving, where it has them.
    fn moving(
        &mut self,
        frame: &'a Block,
        slots: Range<u32>,
        ids: &[Id],
    ) -> Vec<(u32, Option<stroke::Geometry>)> {
        let Painter { doc, session, .. } = *self.p;
        // A page's ink is mapped from where the page shows; a PDF's from where it was.
        let [dx, dy] = match frame.kind {
            BlockKind::Page(_) => {
                let to = session.block_rect(frame);
                [to[0] - frame.rect[0], to[1] - frame.rect[1]]
            }
            _ => [0.; 2],
        };
        let mut out = Vec::new();
        for (i, ink) in slots.zip(ids) {
            let Some(map) = session.ink_preview(doc, frame.id, *ink) else {
                continue;
            };
            let sources = self
                .dragged
                .entry(frame.id)
                .or_insert_with(|| hung::sources(doc, frame, &session.flow));
            let geometry = sources.get(ink).and_then(hung::Source::geometry);
            let moved =
                geometry.and_then(|ink| ink.mapped(|[x, y, r]| map([x + dx, y + dy, r]), None));
            out.push((i, moved));
        }
        out
    }
}
