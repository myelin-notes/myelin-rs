use std::{
    borrow::Cow,
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

use gpui::{
    AnyElement, ColorExt, Entity, FontId, GlyphId, GlyphRenderMode, Hsla, IntoElement,
    ParentElement, PreparedRasterStyle, RasterizedGlyphFormat, RenderGlyphParams, Rgba,
    SharedString, Styled, WindowTextSystem, div, px, relative, rgb_to_hsla,
};
use gpui_elements::editable_text::{EditableTextState, text_area};
use gpui_wgpu::wgpu;
use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Document, TextFace},
    node::Marks,
};

use super::{
    PrepareCtx, RendererInit,
    page::{
        LINK,
        layout::{Deco, ShapedLine, text_decos},
        para::{Style, face_id, mark_style},
        shape_lines,
    },
};
use crate::{
    palette::Palette,
    render::{Quad, QuadSrc},
    session::Session,
    textures,
};

pub mod atlas;
pub mod cache;
pub mod controls;
mod editing;

use atlas::{Atlas, COLOR, COLOR_MAX_K, GlyphKey, Slot, bucket, bucket_px, nearest};
use cache::Cache;

const ATLAS_SIZE: u32 = 2048;
/// The pin's `line-height` of a text box.
pub(crate) const LINE_HEIGHT: f32 = 1.3;
const LABEL_LINE_HEIGHT: f32 = 1.25;
const RASTER_BUDGET: u32 = 256;
/// A colour bitmap takes a millisecond or more to rasterize, many times a mask's cost.
const COLOR_COST: u32 = 16;
const MAX_LAYOUTS: usize = 8192;
pub(crate) const DEFAULT_FAMILY: &str = "sans-serif";

struct Glyph {
    font: usize,
    id: u32,
    size: f32,
    /// As `Style::color`; 0 is the box's.
    color: u16,
    link: bool,
    /// Baseline origin relative to the block's top-left, world units.
    pos: [f32; 2],
}

struct Layout {
    glyphs: Vec<Glyph>,
    decos: Vec<Deco>,
    height: f32,
}

struct Built {
    sig: u64,
    incomplete: bool,
    used: bool,
    quads: Vec<Quad>,
}

struct Sheet {
    atlas: Atlas,
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

impl Sheet {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
    ) -> Self {
        let size = ATLAS_SIZE.min(device.limits().max_texture_dimension_2d);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph-atlas"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let view = texture.create_view(&Default::default());
        Self {
            atlas: Atlas::new(size),
            bind_group: textures::texture_bind_group(device, layout, &view, &sampler),
            texture,
        }
    }
}

/// The glyph atlases and their rasterizer, shared with the page module.
pub struct Glyphs {
    mask: Sheet,
    /// RGBA, made when the first colour glyph is drawn.
    color: Option<Sheet>,
    device: wgpu::Device,
    layout: wgpu::BindGroupLayout,
    color_format: wgpu::TextureFormat,
    system: Arc<WindowTextSystem>,
    budget: u32,
}

pub(crate) struct Aside {
    built: HashMap<BlockId, Built>,
    heights: Vec<(BlockId, f32)>,
    pending: bool,
}

pub struct TextRenderer {
    pub glyphs: Glyphs,
    layouts: Cache<Layout>,
    built: HashMap<BlockId, Built>,
    heights: Vec<(BlockId, f32)>,
    pending: bool,
}

/// The runs a box draws: each run's own marks over the box's face.
pub(crate) fn box_runs(face: &TextFace, runs: &[(String, Marks)]) -> Vec<(usize, Style)> {
    let family = face_id(face.family.as_deref().unwrap_or(DEFAULT_FAMILY));
    runs.iter()
        .filter(|(text, _)| !text.is_empty())
        .map(|(text, m)| {
            let s = mark_style(m, 1.0);
            let style = Style {
                bold: s.bold || (face.bold && !m.unbold),
                italic: s.italic || (face.italic && !m.unitalic),
                face: if s.face == 0 { family } else { s.face },
                ..s
            };
            (text.len(), style)
        })
        .collect()
}

/// A box's wrapped lines; `line_height` is a factor of each run's size.
pub(crate) fn box_lines(
    system: &WindowTextSystem,
    text: &str,
    runs: &[(usize, Style)],
    size: f32,
    w: f32,
    line_height: f32,
) -> (Vec<ShapedLine>, f32) {
    let line_h = size * line_height;
    if text.is_empty() {
        return (Vec::new(), line_h);
    }
    let lines = shape_lines(system, text, runs, size, line_h, w.max(1.0));
    let height = lines.iter().map(|l| l.h).sum::<f32>().max(line_h);
    (lines, height)
}

fn shape(
    system: &WindowTextSystem,
    text: &str,
    size: f32,
    w: f32,
    line_height: f32,
    face: &TextFace,
    marks: &[(String, Marks)],
) -> Layout {
    let runs = if marks.iter().map(|(s, _)| s.len()).sum::<usize>() == text.len() {
        box_runs(face, marks)
    } else {
        box_runs(face, &[(text.to_owned(), Marks::default())])
    };
    let (lines, height) = box_lines(system, text, &runs, size, w, line_height);
    let (mut glyphs, mut decos, mut y) = (Vec::new(), Vec::new(), 0.0);
    for line in &lines {
        for run in &line.runs {
            let size = run.style.px().unwrap_or(size);
            glyphs.extend(run.glyphs.iter().map(|g| Glyph {
                font: run.font,
                id: g.id,
                size,
                color: run.style.color,
                link: run.style.link,
                pos: [g.pos[0], y + g.pos[1]],
            }));
        }
        text_decos(&mut decos, line, 0, [0.0, y], size, line.h);
        y += line.h;
    }
    Layout {
        glyphs,
        decos,
        height,
    }
}

fn rasterize(
    system: &WindowTextSystem,
    sheet: &mut Sheet,
    queue: &wgpu::Queue,
    key: GlyphKey,
) -> (Slot, bool) {
    let mode = if key.glyph & COLOR == 0 {
        GlyphRenderMode::Grayscale
    } else {
        GlyphRenderMode::Color
    };
    let params = RenderGlyphParams {
        font_id: FontId(key.font),
        glyph_id: GlyphId(key.glyph & !COLOR),
        font_size: px(bucket_px(key.bucket)),
        subpixel_variant: Default::default(),
        scale_factor: 1.0,
        raster_style: PreparedRasterStyle::independent(mode),
    };
    let g = match system.rasterize_glyph(&params) {
        Ok(g) if g.format == mode.rasterized_format() => g,
        _ => return sheet.atlas.insert(key, [0, 0], [0, 0]),
    };
    let (slot, reset) = sheet.atlas.insert(
        key,
        [g.bounds.origin.x.0, g.bounds.origin.y.0],
        [g.size.width.0 as u32, g.size.height.0 as u32],
    );
    if let Some([x, y, w, h]) = slot.rect {
        let (pixels, bpp) = match g.format {
            RasterizedGlyphFormat::BgraColor => (Cow::Owned(premultiplied_rgba(&g.pixels)), 4),
            _ => (Cow::Borrowed(&g.pixels[..]), 1),
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &sheet.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * bpp),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
    (slot, reset)
}

/// Straight-alpha BGRA, as colour glyphs are rasterized, to the premultiplied RGBA textures hold.
fn premultiplied_rgba(bgra: &[u8]) -> Vec<u8> {
    bgra.chunks_exact(4)
        .flat_map(|p| {
            let mul = |c: u8| ((u16::from(c) * u16::from(p[3]) + 127) / 255) as u8;
            [mul(p[2]), mul(p[1]), mul(p[0]), p[3]]
        })
        .collect()
}

/// Target-space premultiplied colour to a gpui colour.
pub fn to_hsla([r, g, b, a]: [f32; 4], srgb: bool) -> Hsla {
    let un = |c: f32| {
        let c = if a > 0.0 { c / a } else { 0.0 };
        if srgb {
            if c <= 0.003_130_8 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            }
        } else {
            c
        }
    };
    rgb_to_hsla(Rgba::new(un(r), un(g), un(b), a))
}

impl Glyphs {
    /// Bumps when an atlas is cleared; quads built earlier point at stale texels.
    pub fn generation(&self) -> u64 {
        self.mask.atlas.generation + self.color.as_ref().map_or(0, |s| s.atlas.generation)
    }

    /// A quad for glyph `id` at baseline origin `pos` (world units), rasterizing it within the frame budget. The flag says it is missing or a stand-in from another bucket `k`, so the caller should build again next frame.
    #[allow(clippy::too_many_arguments)]
    pub fn quad(
        &mut self,
        queue: &wgpu::Queue,
        font: usize,
        id: u32,
        size: f32,
        k: i32,
        pos: [f32; 2],
        tint: [f32; 4],
    ) -> (Option<Quad>, bool) {
        let colored = id & COLOR != 0;
        let (k, sheet) = if colored {
            let color = self.color.get_or_insert_with(|| {
                Sheet::new(&self.device, &self.layout, self.color_format)
            });
            (k.min(COLOR_MAX_K), color)
        } else {
            (k, &mut self.mask)
        };
        let key = GlyphKey {
            font,
            glyph: id,
            bucket: k,
        };
        let mut incomplete = false;
        let found = match sheet.atlas.get(&key) {
            Some(slot) => Some((slot, k)),
            None if self.budget > 0 => {
                self.budget = self
                    .budget
                    .saturating_sub(if colored { COLOR_COST } else { 1 });
                let (slot, reset) = rasterize(&self.system, sheet, queue, key);
                incomplete |= reset;
                Some((slot, k))
            }
            None => {
                incomplete = true;
                nearest(k, |j| sheet.atlas.contains(&GlyphKey { bucket: j, ..key })).and_then(
                    |j| {
                        sheet
                            .atlas
                            .get(&GlyphKey { bucket: j, ..key })
                            .map(|s| (s, j))
                    },
                )
            }
        };
        let atlas_px = sheet.atlas.size() as f32;
        let quad = found.and_then(|(slot, used)| {
            let r = slot.rect?;
            let s = bucket_px(used) / size;
            Some(Quad {
                rect: [
                    pos[0] + slot.origin[0] as f32 / s,
                    pos[1] + slot.origin[1] as f32 / s,
                    r[2] as f32 / s,
                    r[3] as f32 / s,
                ],
                uv: [
                    r[0] as f32 / atlas_px,
                    r[1] as f32 / atlas_px,
                    (r[0] + r[2]) as f32 / atlas_px,
                    (r[1] + r[3]) as f32 / atlas_px,
                ],
                // A colour glyph keeps its own colours and takes only the text's opacity.
                tint: if colored { [tint[3]; 4] } else { tint },
                src: if colored {
                    QuadSrc::ColorGlyph
                } else {
                    QuadSrc::Glyph
                },
            })
        });
        (quad, incomplete)
    }
}

impl TextRenderer {
    pub fn new(init: &RendererInit) -> Self {
        let mask = Sheet::new(init.device, init.quad_layout, wgpu::TextureFormat::R8Unorm);
        Self {
            glyphs: Glyphs {
                mask,
                color: None,
                device: init.device.clone(),
                layout: init.quad_layout.clone(),
                color_format: if init.format.is_srgb() {
                    wgpu::TextureFormat::Rgba8UnormSrgb
                } else {
                    wgpu::TextureFormat::Rgba8Unorm
                },
                system: init.text_system.clone(),
                budget: RASTER_BUDGET,
            },
            layouts: Cache::default(),
            built: HashMap::new(),
            heights: Vec::new(),
            pending: false,
        }
    }

    pub fn atlas_bind_group(&self) -> &wgpu::BindGroup {
        &self.glyphs.mask.bind_group
    }

    pub fn color_bind_group(&self) -> Option<&wgpu::BindGroup> {
        self.glyphs.color.as_ref().map(|s| &s.bind_group)
    }

    pub fn prepare(&mut self, ctx: &mut PrepareCtx, doc: &Document) {
        let ppu = ctx.px_per_unit();
        for it in ctx.blocks {
            let BlockKind::Text { text, size, color } = &it.el.kind else {
                continue;
            };
            let runs = doc.text_block_runs(it.el.id).unwrap_or_default();
            let face = doc.text_face(it.el.id);
            let mut hasher = DefaultHasher::new();
            runs.hash(&mut hasher);
            face.hash(&mut hasher);
            for (_, m) in &runs {
                let color = m.extra().color.map(|c| ctx.color(c.into()));
                color.map(|c| c.map(f32::to_bits)).hash(&mut hasher);
            }
            let style = hasher.finish();
            let k = bucket(size * ppu);
            let tint = ctx.color(*color);
            let mut hasher = DefaultHasher::new();
            (
                &it.el.id,
                text,
                size.to_bits(),
                it.rect.map(f32::to_bits),
                k,
                tint.map(f32::to_bits),
                self.glyphs.generation(),
                style,
            )
                .hash(&mut hasher);
            let sig = hasher.finish();
            if let Some(b) = self
                .built
                .get_mut(&it.el.id)
                .filter(|b| b.sig == sig && !b.incomplete)
            {
                b.used = true;
                ctx.quads.extend_from_slice(&b.quads);
                continue;
            }

            let [x, y, w, _] = it.rect;
            let system = &self.glyphs.system;
            let (layout, _) = self
                .layouts
                .get_styled(it.el.id, text, *size, w, style, || {
                    shape(system, text, *size, w, LINE_HEIGHT, &face, &runs)
                });
            if (layout.height - it.rect[3]).abs() > 0.01 {
                self.heights.push((it.el.id, layout.height));
            }
            let mut quads = Vec::new();
            let mut incomplete = false;
            let own = |color: u16| color.checked_sub(1).map_or(tint, |c| ctx.color(c.into()));
            for d in &layout.decos {
                let c = if d.link { LINK } else { own(d.color) };
                let [dx, dy, dw, dh] = d.rect;
                quads.push(Quad::solid(
                    [x + dx, y + dy, dw, dh],
                    c.map(|v| v * d.alpha),
                ));
            }
            for g in &layout.glyphs {
                let link = g.color == 0 && g.link;
                let color = if link { LINK } else { own(g.color) };
                let (quad, partial) = self.glyphs.quad(
                    ctx.queue,
                    g.font,
                    g.id,
                    g.size,
                    bucket(g.size * ppu),
                    [x + g.pos[0], y + g.pos[1]],
                    color,
                );
                incomplete |= partial;
                quads.extend(quad);
            }
            ctx.quads.extend_from_slice(&quads);
            self.pending |= incomplete;
            self.built.insert(
                it.el.id,
                Built {
                    sig,
                    incomplete,
                    used: true,
                    quads,
                },
            );
        }
    }

    /// Glyph quads for a single-line label in another block, in a `size`-tall line at `at`; glyphs past `w` are dropped.
    #[allow(clippy::too_many_arguments)]
    pub fn label(
        &mut self,
        ctx: &mut PrepareCtx,
        id: BlockId,
        text: &str,
        size: f32,
        w: f32,
        at: [f32; 2],
        tint: [f32; 4],
    ) {
        let k = bucket(size * ctx.px_per_unit());
        let top = at[1] - (LABEL_LINE_HEIGHT - 1.0) / 2.0 * size;
        let system = &self.glyphs.system;
        let (layout, _) = self.layouts.get(id, text, size, f32::MAX, || {
            let face = TextFace::default();
            shape(system, text, size, f32::MAX, LABEL_LINE_HEIGHT, &face, &[])
        });
        for g in layout.glyphs.iter().filter(|g| g.pos[0] < w) {
            let (quad, partial) = self.glyphs.quad(
                ctx.queue,
                g.font,
                g.id,
                size,
                k,
                [at[0] + g.pos[0], top + g.pos[1]],
                tint,
            );
            self.pending |= partial;
            ctx.quads.extend(quad);
        }
    }

    /// Lifts the on-screen quad caches out while a thumbnail is prepared.
    pub(crate) fn set_aside(&mut self) -> Aside {
        Aside {
            built: std::mem::take(&mut self.built),
            heights: std::mem::take(&mut self.heights),
            pending: std::mem::take(&mut self.pending),
        }
    }

    /// Puts them back with a full glyph budget; whether the thumbnail was short of glyphs.
    pub(crate) fn restore(&mut self, aside: Aside) -> bool {
        self.glyphs.budget = RASTER_BUDGET;
        self.built = aside.built;
        self.heights = aside.heights;
        std::mem::replace(&mut self.pending, aside.pending)
    }

    pub fn end_frame(&mut self) {
        self.glyphs.budget = RASTER_BUDGET;
        self.built.retain(|_, b| std::mem::take(&mut b.used));
        self.layouts.evict(MAX_LAYOUTS);
    }

    pub fn take_heights(&mut self) -> std::vec::Drain<'_, (BlockId, f32)> {
        self.heights.drain(..)
    }

    pub fn take_pending(&mut self) -> bool {
        std::mem::take(&mut self.pending)
    }
}

/// The input over the box being edited; `ink` is the theme's.
pub(crate) fn editor(
    id: BlockId,
    state: &Entity<EditableTextState>,
    doc: &Document,
    session: &Session,
    ink: [u8; 3],
) -> Option<AnyElement> {
    let (_, el) = doc.find_block(id)?;
    let BlockKind::Text { size, color, .. } = el.kind else {
        return None;
    };
    let rect = session.block_rect(el);
    let key = SharedString::from(format!("text-edit-{id}"));

    let ink = ui::color_picker::srgb(Palette::of(doc).rgb(color as u8, ink));
    let face = doc.text_face(id);
    let runs = doc.text_block_runs(id).unwrap_or_default();
    let (o, z) = session.block_view(el);
    Some(
        div()
            .absolute()
            .left(px((rect[0] + o[0]) * z))
            .top(px((rect[1] + o[1]) * z))
            .w(px(rect[2] * z))
            .child(
                // The glyphs are the canvas's own; the input only places the caret, selection and composition over them.
                text_area(key)
                    .state(state.downgrade())
                    .document(editing::document(face, runs, size, rect[2], z))
                    .w_full()
                    .text_size(px(size * z))
                    .line_height(relative(LINE_HEIGHT))
                    .whitespace_normal()
                    .caret_color(ink)
                    .marked_color(ink)
                    .selection_color(ink.opacity(0.3)),
            )
            .into_any_element(),
    )
}
