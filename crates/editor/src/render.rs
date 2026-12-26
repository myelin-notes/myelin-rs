use std::{borrow::Cow, ops::Range};

use gpui_wgpu::wgpu::{self, util::DeviceExt as _};

use crate::{
    gpu,
    ink::Highlights,
    palette::Palette,
    textures::{self, TextureCache, TextureKey},
};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    offset: [f32; 2],
    px_per_unit: f32,
    n_max: u32,
    viewport: [f32; 2],
    grid_step: f32,
    grid_minor_alpha: f32,
    grid_line_px: f32,
    pattern: u32,
    _pad: [f32; 2],
    grid_color: [f32; 4],
    linear: [f32; 4],
    shift: [f32; 2],
    _pad2: [f32; 2],
}

/// A block drawn through its transform: its records stay in layout coordinates.
#[derive(Clone, Copy)]
pub(crate) struct Placed {
    /// A layout point and where it shows, so far-off blocks keep their precision.
    pub pivot: [f32; 2],
    pub at: [f32; 2],
    /// The transform's linear part over `stretch`.
    pub linear: [f32; 4],
    /// Pixels per layout unit relative to the camera's, which sizes tessellation and edges.
    pub stretch: f32,
}

impl Placed {
    /// `None` when nothing of the block can show.
    pub fn new(affine: myelin_core::transform::Affine, pivot: [f32; 2]) -> Option<Self> {
        let [sx, sy] = affine.stretch();
        let stretch = sx.max(sy);
        let at = affine.apply(pivot);
        let linear = affine.linear().map(|v| v / stretch);
        // Past this a block is nothing but one colour, and pixel maths overflows.
        (stretch > 0.0 && stretch <= 1e6 && at.iter().chain(&linear).all(|v| v.is_finite()))
            .then_some(Self {
                pivot,
                at,
                linear,
                stretch,
            })
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct QuadInst {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub tint: [f32; 4],
}

pub(crate) fn quad_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4];
    wgpu::VertexBufferLayout {
        array_stride: size_of::<QuadInst>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &ATTRS,
    }
}

/// A world-space triangle-list vertex; `color` is premultiplied, target-space.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct FillVertex {
    pub pos: [f32; 2],
    pub color: [f32; 4],
}

fn fill_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4];
    wgpu::VertexBufferLayout {
        array_stride: size_of::<FillVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum QuadSrc {
    Solid,
    Texture(TextureKey),
    /// Alpha mask in `Frame::glyph_atlas`, coloured by the tint.
    Glyph,
    /// Premultiplied colour in `Frame::color_atlas`.
    ColorGlyph,
    /// Rounded rect, ring or Gaussian shadow; `Quad::uv` carries its shape.
    Round,
}

/// A world-space rect: flat-coloured, a cached texture, or a glyph.
#[derive(Clone, Copy)]
pub struct Quad {
    /// x, y, w, h in world units.
    pub rect: [f32; 4],
    /// u0, v0, u1, v1.
    pub uv: [f32; 4],
    /// Premultiplied, target-space; multiplies the texel.
    pub tint: [f32; 4],
    pub src: QuadSrc,
}

impl Quad {
    pub fn solid(rect: [f32; 4], color: [f32; 4]) -> Self {
        Self {
            rect,
            uv: [0.0, 0.0, 1.0, 1.0],
            tint: color,
            src: QuadSrc::Solid,
        }
    }

    pub fn textured(rect: [f32; 4], tex: TextureKey, alpha: f32) -> Self {
        Self {
            rect,
            uv: [0.0, 0.0, 1.0, 1.0],
            tint: [alpha; 4],
            src: QuadSrc::Texture(tex),
        }
    }

    pub fn rounded(rect: [f32; 4], radius: f32, color: [f32; 4]) -> Self {
        let r = radius.min(rect[2] / 2.0).min(rect[3] / 2.0);
        Self {
            rect,
            uv: [rect[2] / 2.0, rect[3] / 2.0, r, 0.0],
            tint: color,
            src: QuadSrc::Round,
        }
    }

    /// A CSS box shadow of `rect`: `blur` is the CSS blur radius, `spread` may be negative.
    pub fn shadow(
        rect: [f32; 4],
        radius: f32,
        offset: [f32; 2],
        blur: f32,
        spread: f32,
        color: [f32; 4],
    ) -> Self {
        let (hw, hh) = (
            (rect[2] / 2.0 + spread).max(0.0),
            (rect[3] / 2.0 + spread).max(0.0),
        );
        let sigma = blur / 2.0;
        let pad = 3.0 * sigma;
        let (cx, cy) = (
            rect[0] + rect[2] / 2.0 + offset[0],
            rect[1] + rect[3] / 2.0 + offset[1],
        );
        let r = (radius + spread).clamp(0.0, hw.min(hh));
        Self {
            rect: [
                cx - hw - pad,
                cy - hh - pad,
                2.0 * (hw + pad),
                2.0 * (hh + pad),
            ],
            uv: [hw, hh, r, sigma],
            tint: color,
            src: QuadSrc::Round,
        }
    }
}

pub struct Frame<'a> {
    pub offset: [f32; 2],
    pub zoom: f32,
    pub scale: f32,
    pub viewport_px: [f32; 2],
    /// Target-space (linear on sRGB targets) clear colour.
    pub background: [f32; 4],
    /// Premultiplied, target-space.
    pub grid_color: [f32; 4],
    pub pattern: myelin_core::doc::CanvasPattern,
    /// The first quad is a viewport-sized repeating tile when a tile texture is ready.
    pub tile: Option<TextureKey>,
    /// Ordered submission groups. A logical layer can have multiple groups.
    pub layers: &'a [LayerDraw<'a>],
    pub live: &'a [[u32; 2]],
    /// A remapped copy of the stroke being resized, drawn at the layer flagged `preview`.
    pub preview: &'a [[u32; 2]],
    /// World offset that each layer's `moved` ranges are drawn at.
    pub moved_by: [f32; 2],
    /// Shape outlines and ink no store holds, partitioned by drawing group.
    pub anchored: &'a [[u32; 2]],
    /// Full-precision world ink and two trailing zero records.
    pub full: &'a [[u32; 4]],
    pub quads: &'a [Quad],
    /// Shape fills, drawn immediately before the corresponding outlines.
    pub fills: &'a [FillVertex],
    pub textures: &'a TextureCache,
    pub glyph_atlas: &'a wgpu::BindGroup,
    pub color_atlas: Option<&'a wgpu::BindGroup>,
    pub(crate) placed: &'a [Placed],
}

pub struct LayerDraw<'a> {
    /// Indices into `Frame::quads`.
    pub quads: Range<usize>,
    pub bind_group: &'a wgpu::BindGroup,
    pub ranges: &'a [Range<u32>],
    /// Sample ranges into `Frame::full`.
    pub full_ranges: &'a [Range<u32>],
    pub highlights: &'a Highlights,
    /// Strokes being moved, drawn from this layer's own buffer at `Frame::moved_by`.
    pub moved: &'a [Range<u32>],
    pub anchored: Range<u32>,
    pub fills: Range<u32>,
    pub live: bool,
    pub preview: bool,
    /// Index into `Frame::placed`.
    pub transform: Option<usize>,
}

struct LiveStrokeBuffer {
    buf: gpu::GrowBuffer,
    bind_group: wgpu::BindGroup,
}

struct InkPipelines {
    ink: wgpu::RenderPipeline,
    // The cover and box passes of a highlighter batch; see `hl_cover_fs` in ink.wgsl.
    highlight: [wgpu::RenderPipeline; 2],
}

pub struct Renderer {
    packed_ink: InkPipelines,
    full_ink: InkPipelines,
    // Highlighter strokes in the per-frame live, preview and anchored records.
    highlight_runs: [Highlights; 3],
    full_highlights: Highlights,
    grid_pipeline: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    palette: wgpu::Buffer,
    globals: wgpu::BindGroup,
    moved_uniforms: wgpu::Buffer,
    moved_globals: wgpu::BindGroup,
    globals_layout: wgpu::BindGroupLayout,
    // One uniform buffer per transformed block on screen, kept for reuse.
    placed: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    points_layout: wgpu::BindGroupLayout,
    quad_layout: wgpu::BindGroupLayout,
    quad_pipeline: wgpu::RenderPipeline,
    tile_sampler: wgpu::Sampler,
    tile_binding: Option<(TextureKey, wgpu::BindGroup)>,
    glyph_pipeline: wgpu::RenderPipeline,
    round_pipeline: wgpu::RenderPipeline,
    fill_pipeline: wgpu::RenderPipeline,
    fill_buf: gpu::GrowBuffer,
    white: wgpu::BindGroup,
    quad_buf: gpu::GrowBuffer,
    quad_scratch: Vec<QuadInst>,
    live: LiveStrokeBuffer,
    preview: LiveStrokeBuffer,
    anchored: LiveStrokeBuffer,
    full: LiveStrokeBuffer,
    uploaded: Option<(Palette, [u8; 3])>,
    colors: [[f32; 4]; 256],
}

fn globals_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniforms: &wgpu::Buffer,
    palette: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ink-globals"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: palette.as_entire_binding(),
            },
        ],
    })
}

pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn target_color(rgba: [f32; 4], srgb: bool) -> [f32; 4] {
    let f = |c: f32| if srgb { srgb_to_linear(c) } else { c } * rgba[3];
    [f(rgba[0]), f(rgba[1]), f(rgba[2]), rgba[3]]
}

fn live_buffer(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    cap: u64,
) -> LiveStrokeBuffer {
    let buf = gpu::points_buffer(device, cap, wgpu::BufferUsages::COPY_DST);
    let bind_group = gpu::points_bind_group(device, layout, &buf.buf);
    LiveStrokeBuffer { buf, bind_group }
}

/// Uploads `records` and returns how many instances to draw (the two trailing zero records are not).
fn fill<T: bytemuck::Pod>(
    slot: &mut LiveStrokeBuffer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    records: &[T],
) -> u32 {
    let n = records.len().saturating_sub(2) as u32;
    if n > 0 {
        let bytes = bytemuck::cast_slice(records);
        if slot.buf.reserve(device, queue, bytes.len() as u64, 0) {
            slot.bind_group = gpu::points_bind_group(device, layout, &slot.buf.buf);
        }
        queue.write_buffer(&slot.buf.buf, 0, bytes);
    }
    n
}

fn full_highlights(highlights: &mut Highlights, records: &[[u32; 4]]) {
    highlights.rebuild(&[]);
    let mut i = 0;
    while i < records.len() {
        let n = 1 + records[i + 1..]
            .iter()
            .take_while(|w| w[3] & 0x100 != 0)
            .count();
        if records[i][3] & u32::from(myelin_core::stroke::HIGHLIGHT) != 0 {
            let mut bounds = [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ];
            for &[x, y, r, _] in &records[i..i + n] {
                let [x, y, r] = [x, y, r].map(f32::from_bits);
                bounds[0] = bounds[0].min(x - r);
                bounds[1] = bounds[1].min(y - r);
                bounds[2] = bounds[2].max(x + r);
                bounds[3] = bounds[3].max(y + r);
            }
            highlights.push(i as u32..(i + n) as u32, bounds);
        }
        i += n;
    }
}

impl Renderer {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ink"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(concat!(
                include_str!("globals.wgsl"),
                include_str!("ink.wgsl")
            ))),
        });
        let uniform_buf = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size_of::<Uniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let (uniforms, moved_uniforms) = (
            uniform_buf("ink-uniforms"),
            uniform_buf("ink-moved-uniforms"),
        );
        let palette = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ink-palette"),
            size: 256 * 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        };
        let buffer = |ty| wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let globals_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ink-globals-layout"),
                entries: &[
                    entry(
                        0,
                        wgpu::ShaderStages::VERTEX_FRAGMENT,
                        buffer(wgpu::BufferBindingType::Uniform),
                    ),
                    entry(
                        1,
                        wgpu::ShaderStages::VERTEX,
                        buffer(wgpu::BufferBindingType::Storage { read_only: true }),
                    ),
                ],
            });
        let globals_for = |u| globals_group(device, &globals_layout, u, &palette);
        let (globals, moved_globals) = (globals_for(&uniforms), globals_for(&moved_uniforms));
        let points_layout = gpu::points_layout(device);
        let blend = |(src_factor, dst_factor, operation)| wgpu::BlendComponent {
            src_factor,
            dst_factor,
            operation,
        };
        let (cover, paint) = {
            use wgpu::{BlendFactor as F, BlendOperation as O};
            (
                wgpu::BlendState {
                    color: blend((F::Zero, F::One, O::Add)),
                    alpha: blend((F::One, F::One, O::Min)),
                },
                wgpu::BlendState {
                    color: blend((F::OneMinusDstAlpha, F::DstAlpha, O::Add)),
                    alpha: blend((F::One, F::Zero, O::Add)),
                },
            )
        };
        let ink_pipelines = |constants: &[(&str, f64)]| {
            let triangle_strip = |label, vs, fs, blend, mask| {
                gpu::blend_pipeline(
                    device,
                    format,
                    label,
                    &shader,
                    &[Some(&globals_layout), Some(&points_layout)],
                    &[],
                    vs,
                    fs,
                    wgpu::PrimitiveTopology::TriangleStrip,
                    blend,
                    mask,
                    constants,
                )
            };
            InkPipelines {
                ink: triangle_strip(
                    "ink",
                    "ink_vs",
                    "ink_fs",
                    wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                    wgpu::ColorWrites::ALL,
                ),
                highlight: [
                    triangle_strip(
                        "hl_cover",
                        "ink_vs",
                        "hl_cover_fs",
                        cover,
                        wgpu::ColorWrites::ALPHA,
                    ),
                    triangle_strip(
                        "hl_box",
                        "hl_box_vs",
                        "hl_box_fs",
                        paint,
                        wgpu::ColorWrites::ALL,
                    ),
                ],
            }
        };
        let packed_ink = ink_pipelines(&[]);
        let full_ink = ink_pipelines(&[("full_precision", 1.0)]);
        let grid_pipeline = gpu::pipeline(
            device,
            format,
            "grid",
            &shader,
            &[Some(&globals_layout)],
            &[],
            "grid_vs",
            "grid_fs",
            wgpu::PrimitiveTopology::TriangleList,
        );
        let quad_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("quad"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(concat!(
                include_str!("globals.wgsl"),
                include_str!("quad.wgsl")
            ))),
        });
        let quad_layout = textures::quad_layout(device);
        let quad_pipeline = gpu::pipeline(
            device,
            format,
            "quad",
            &quad_shader,
            &[Some(&globals_layout), Some(&quad_layout)],
            &[quad_vertex_layout()],
            "quad_vs",
            "quad_fs",
            wgpu::PrimitiveTopology::TriangleStrip,
        );
        let tile_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let glyph_pipeline = gpu::pipeline(
            device,
            format,
            "glyph",
            &quad_shader,
            &[Some(&globals_layout), Some(&quad_layout)],
            &[quad_vertex_layout()],
            "quad_vs",
            "glyph_fs",
            wgpu::PrimitiveTopology::TriangleStrip,
        );
        let round_pipeline = gpu::pipeline(
            device,
            format,
            "round",
            &quad_shader,
            &[Some(&globals_layout), Some(&quad_layout)],
            &[quad_vertex_layout()],
            "round_vs",
            "round_fs",
            wgpu::PrimitiveTopology::TriangleStrip,
        );
        let fill_pipeline = gpu::pipeline(
            device,
            format,
            "fill",
            &quad_shader,
            &[Some(&globals_layout)],
            &[fill_vertex_layout()],
            "fill_vs",
            "fill_fs",
            wgpu::PrimitiveTopology::TriangleList,
        );
        let fill_buf = gpu::GrowBuffer::new(
            device,
            "fills",
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            1024 * size_of::<FillVertex>() as u64,
        );
        let white_tex = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("white"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &[255; 4],
        );
        let sampler = device.create_sampler(&Default::default());
        let white = textures::texture_bind_group(
            device,
            &quad_layout,
            &white_tex.create_view(&Default::default()),
            &sampler,
        );
        let quad_buf = gpu::GrowBuffer::new(
            device,
            "quads",
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            256 * size_of::<QuadInst>() as u64,
        );
        let live = live_buffer(device, &points_layout, 1024);
        let preview = live_buffer(device, &points_layout, 1024);
        let anchored = live_buffer(device, &points_layout, 1024);
        let full = live_buffer(device, &points_layout, 128);
        Self {
            packed_ink,
            full_ink,
            highlight_runs: Default::default(),
            full_highlights: Default::default(),
            grid_pipeline,
            uniforms,
            palette,
            globals,
            moved_uniforms,
            moved_globals,
            globals_layout,
            placed: Vec::new(),
            points_layout,
            quad_layout,
            quad_pipeline,
            tile_sampler,
            tile_binding: None,
            glyph_pipeline,
            round_pipeline,
            fill_pipeline,
            fill_buf,
            white,
            quad_buf,
            quad_scratch: Vec::new(),
            live,
            preview,
            anchored,
            full,
            uploaded: None,
            colors: [[0.0; 4]; 256],
        }
    }

    pub fn quad_layout(&self) -> &wgpu::BindGroupLayout {
        &self.quad_layout
    }

    /// Target-space premultiplied colours, one per palette index: 0 is the theme ink.
    pub fn colors(&self) -> &[[f32; 4]; 256] {
        &self.colors
    }

    pub fn points_layout(&self) -> &wgpu::BindGroupLayout {
        &self.points_layout
    }

    pub fn set_palette(
        &mut self,
        queue: &wgpu::Queue,
        palette: &Palette,
        ink: [u8; 3],
        srgb: bool,
    ) {
        if self
            .uploaded
            .as_ref()
            .is_some_and(|(p, i)| p == palette && *i == ink)
        {
            return;
        }
        self.uploaded = Some((palette.clone(), ink));
        let resolved = palette.table(ink);
        let table: [[f32; 4]; 256] = std::array::from_fn(|i| {
            let ([r, g, b], a) = resolved[i];
            target_color(
                [
                    f32::from(r) / 255.0,
                    f32::from(g) / 255.0,
                    f32::from(b) / 255.0,
                    a,
                ],
                srgb,
            )
        });
        self.colors = table;
        queue.write_buffer(&self.palette, 0, bytemuck::cast_slice(&table));
    }

    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
        f: &Frame,
    ) -> u32 {
        let px_per_unit = f.zoom * f.scale;
        let n_max = subdivisions(px_per_unit);
        let (grid_step, grid_minor_alpha) = grid_level(f.zoom);
        let tile = f
            .tile
            .and_then(|(key, bucket)| f.textures.best(key, bucket));
        if tile.map(|entry| entry.key) != self.tile_binding.as_ref().map(|(key, _)| *key) {
            self.tile_binding = tile.map(|entry| {
                (
                    entry.key,
                    textures::texture_bind_group(
                        device,
                        &self.quad_layout,
                        &entry.view,
                        &self.tile_sampler,
                    ),
                )
            });
        }
        let mut u = Uniforms {
            offset: f.offset,
            px_per_unit,
            n_max,
            viewport: f.viewport_px,
            grid_step,
            grid_minor_alpha,
            grid_line_px: 0.5 * f.zoom.max(1.0) * f.scale,
            pattern: match f.pattern {
                myelin_core::doc::CanvasPattern::Dots => 1,
                myelin_core::doc::CanvasPattern::Lines => 2,
                _ => 0,
            },
            _pad: [0.0; 2],
            grid_color: f.grid_color,
            linear: [1.0, 0.0, 0.0, 1.0],
            shift: [0.0; 2],
            _pad2: [0.0; 2],
        };
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&u));
        while self.placed.len() < f.placed.len() {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ink-placed-uniforms"),
                size: size_of::<Uniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = globals_group(device, &self.globals_layout, &buffer, &self.palette);
            self.placed.push((buffer, group));
        }
        for (p, (buffer, _)) in f.placed.iter().zip(&self.placed) {
            let px = px_per_unit * p.stretch;
            let placed = Uniforms {
                offset: p.pivot.map(|v| -v),
                px_per_unit: px,
                n_max: subdivisions(px),
                linear: p.linear,
                shift: [0, 1].map(|i| (p.at[i] + f.offset[i]) * px_per_unit),
                ..u
            };
            queue.write_buffer(buffer, 0, bytemuck::bytes_of(&placed));
        }
        if f.layers.iter().any(|l| !l.moved.is_empty()) {
            u.offset = [f.offset[0] + f.moved_by[0], f.offset[1] + f.moved_by[1]];
            queue.write_buffer(&self.moved_uniforms, 0, bytemuck::bytes_of(&u));
        }
        let live_points = fill(&mut self.live, device, queue, &self.points_layout, f.live);
        let preview_points = fill(
            &mut self.preview,
            device,
            queue,
            &self.points_layout,
            f.preview,
        );
        let anchored_points = fill(
            &mut self.anchored,
            device,
            queue,
            &self.points_layout,
            f.anchored,
        );
        for (records, out) in [f.live, f.preview, f.anchored]
            .into_iter()
            .zip(&mut self.highlight_runs)
        {
            out.rebuild(records);
        }

        fill(&mut self.full, device, queue, &self.points_layout, f.full);
        full_highlights(&mut self.full_highlights, f.full);

        self.quad_scratch.clear();
        self.quad_scratch.extend(f.quads.iter().map(|q| QuadInst {
            rect: q.rect,
            uv: q.uv,
            tint: q.tint,
        }));
        let bytes = bytemuck::cast_slice(&self.quad_scratch);
        self.quad_buf.reserve(device, queue, bytes.len() as u64, 0);
        queue.write_buffer(&self.quad_buf.buf, 0, bytes);

        if !f.fills.is_empty() {
            let bytes = bytemuck::cast_slice(f.fills);
            self.fill_buf.reserve(device, queue, bytes.len() as u64, 0);
            queue.write_buffer(&self.fill_buf.buf, 0, bytes);
        }

        let verts = 2 * (n_max + 3);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("background"),
        });
        let mut instances = live_points + preview_points + anchored_points;
        {
            let [r, g, b, a] = f.background.map(f64::from);
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("background"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            let [live_hl, preview_hl, anchored_hl] = &self.highlight_runs;
            pass.set_bind_group(0, &self.globals, &[]);
            match f.pattern {
                myelin_core::doc::CanvasPattern::Image => {
                    if let Some((_, tile)) = &self.tile_binding {
                        pass.set_pipeline(&self.quad_pipeline);
                        pass.set_bind_group(1, tile, &[]);
                        pass.set_vertex_buffer(0, self.quad_buf.buf.slice(..));
                        pass.draw(0..4, 0..1);
                    }
                }
                myelin_core::doc::CanvasPattern::Blank => {}
                _ => {
                    pass.set_pipeline(&self.grid_pipeline);
                    pass.draw(0..3, 0..1);
                }
            }
            pass.set_pipeline(&self.packed_ink.ink);
            let mut live_drawn = live_points == 0;
            for layer in f.layers {
                let (globals, verts) = match layer.transform {
                    Some(i) => (
                        &self.placed[i].1,
                        2 * (subdivisions(px_per_unit * f.placed[i].stretch) + 3),
                    ),
                    None => (&self.globals, verts),
                };
                pass.set_bind_group(0, globals, &[]);
                if !layer.quads.is_empty() {
                    pass.set_vertex_buffer(0, self.quad_buf.buf.slice(..));
                    let mut bound = None;
                    let mut i = layer.quads.start;
                    while i < layer.quads.end {
                        let src = f.quads[i].src;
                        let n = f.quads[i..layer.quads.end]
                            .iter()
                            .take_while(|q| q.src == src)
                            .count();
                        let bg = match src {
                            QuadSrc::Solid | QuadSrc::Round => Some(&self.white),
                            QuadSrc::Texture(k) => f.textures.bind_group(k),
                            QuadSrc::Glyph => Some(f.glyph_atlas),
                            QuadSrc::ColorGlyph => f.color_atlas,
                        };
                        if let Some(bg) = bg {
                            let pipeline = match src {
                                QuadSrc::Glyph => 1,
                                QuadSrc::Round => 2,
                                _ => 0,
                            };
                            if bound != Some(pipeline) {
                                bound = Some(pipeline);
                                pass.set_pipeline(
                                    [
                                        &self.quad_pipeline,
                                        &self.glyph_pipeline,
                                        &self.round_pipeline,
                                    ][pipeline],
                                );
                            }
                            pass.set_bind_group(1, bg, &[]);
                            pass.draw(0..4, i as u32..(i + n) as u32);
                        }
                        i += n;
                    }
                }
                if !layer.fills.is_empty() {
                    pass.set_pipeline(&self.fill_pipeline);
                    pass.set_vertex_buffer(0, self.fill_buf.buf.slice(..));
                    pass.draw(layer.fills.clone(), 0..1);
                }
                pass.set_pipeline(&self.packed_ink.ink);
                if !layer.ranges.is_empty() {
                    pass.set_bind_group(1, layer.bind_group, &[]);
                }
                for range in layer.ranges {
                    instances += range.len() as u32;
                    self.packed_ink.draw_strokes(
                        &mut pass,
                        verts,
                        range.clone(),
                        layer.highlights,
                    );
                }
                if !layer.moved.is_empty() {
                    pass.set_bind_group(0, &self.moved_globals, &[]);
                    pass.set_bind_group(1, layer.bind_group, &[]);
                    for range in layer.moved {
                        instances += range.len() as u32;
                        self.packed_ink.draw_strokes(
                            &mut pass,
                            verts,
                            range.clone(),
                            layer.highlights,
                        );
                    }
                    pass.set_bind_group(0, globals, &[]);
                }
                if !layer.anchored.is_empty() {
                    pass.set_bind_group(1, &self.anchored.bind_group, &[]);
                    self.packed_ink.draw_strokes(
                        &mut pass,
                        verts,
                        layer.anchored.clone(),
                        anchored_hl,
                    );
                }
                if !layer.full_ranges.is_empty() {
                    pass.set_pipeline(&self.full_ink.ink);
                    pass.set_bind_group(1, &self.full.bind_group, &[]);
                    for range in layer.full_ranges {
                        instances += range.len() as u32;
                        self.full_ink.draw_strokes(
                            &mut pass,
                            verts,
                            range.clone(),
                            &self.full_highlights,
                        );
                    }
                    pass.set_pipeline(&self.packed_ink.ink);
                }
                if layer.preview && preview_points > 0 {
                    pass.set_bind_group(1, &self.preview.bind_group, &[]);
                    self.packed_ink.draw_strokes(
                        &mut pass,
                        verts,
                        0..preview_points,
                        preview_hl,
                    );
                }
                if layer.live && !live_drawn {
                    live_drawn = true;
                    pass.set_bind_group(1, &self.live.bind_group, &[]);
                    self.packed_ink
                        .draw_strokes(&mut pass, verts, 0..live_points, live_hl);
                }
            }
            if !live_drawn {
                pass.set_bind_group(0, &self.globals, &[]);
                pass.set_bind_group(1, &self.live.bind_group, &[]);
                self.packed_ink
                    .draw_strokes(&mut pass, verts, 0..live_points, live_hl);
            }
        }
        queue.submit([enc.finish()]);
        instances
    }
}

impl InkPipelines {
    /// Draws `range` with the ink pipeline bound, giving each highlighter batch in it the cover and box passes so it never blends over itself.
    fn draw_strokes(
        &self,
        pass: &mut wgpu::RenderPass,
        verts: u32,
        range: Range<u32>,
        highlights: &Highlights,
    ) {
        let [cover, paint] = &self.highlight;
        for (r, batch) in highlights.split(range) {
            if !batch {
                pass.draw(0..verts, r);
                continue;
            }
            pass.set_pipeline(cover);
            pass.draw(0..verts, r.clone());
            pass.set_pipeline(paint);
            pass.draw(0..4, r);
            pass.set_pipeline(&self.ink);
        }
    }
}

/// Most subdivisions per ink segment at `px_per_unit`.
fn subdivisions(px_per_unit: f32) -> u32 {
    ((4.0 * px_per_unit.sqrt()).ceil() as u32).clamp(2, 16)
}

/// Port of myelin's `backgroundGridLevel`.
pub fn grid_level(zoom: f32) -> (f32, f32) {
    const SPACING: f32 = 24.0;
    const MIN_PX: f32 = 12.0;
    if zoom <= 0.0 {
        return (SPACING, 1.0);
    }
    let mut step = SPACING;
    while step * zoom < MIN_PX {
        step *= 2.0;
    }
    (step, ((step * zoom - MIN_PX) / MIN_PX).min(1.0))
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use myelin_core::stroke::{HIGHLIGHT, P3, pack_stroke};

    fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
        gpui::block_on(async {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::all(),
                flags: wgpu::InstanceFlags::default(),
                backend_options: wgpu::BackendOptions::default(),
                memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
                display: None,
            });
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions::default())
                .await
                .inspect_err(|e| eprintln!("GPU test skipped: {e}"))
                .ok()?;
            adapter
                .request_device(&wgpu::DeviceDescriptor::default())
                .await
                .inspect_err(|e| eprintln!("GPU test skipped: {e}"))
                .ok()
        })
    }

    /// Green channel of `strokes` drawn as highlights on white: as live ink, which always takes the highlight passes, or as
    /// a layer with no highlight batches, which draws them like pen ink. Asserts the target is left opaque, as the passes must leave it.
    fn render(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        [w, h]: [u32; 2],
        strokes: &[Vec<P3>],
        passes: bool,
        zoom: f32,
        placed: &[Placed],
    ) -> Vec<u8> {
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut r = Renderer::new(device, queue, format);
        r.set_palette(queue, &Palette::default(), [0; 3], false);
        let mut records: Vec<[u32; 2]> = strokes
            .iter()
            .flat_map(|s| pack_stroke(s, 1 | HIGHLIGHT))
            .collect();
        let n = records.len() as u32;
        records.extend([[0; 2]; 2]);
        let points =
            gpu::points_buffer(device, records.len() as u64, wgpu::BufferUsages::COPY_DST);
        queue.write_buffer(&points.buf, 0, bytemuck::cast_slice(&records));
        let bind_group = gpu::points_bind_group(device, r.points_layout(), &points.buf);
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let (wake, _rx) = futures::channel::mpsc::unbounded();
        let executor =
            gpui::BackgroundExecutor::new(std::sync::Arc::new(gpui::TestDispatcher::new(0)));
        let cache =
            TextureCache::new(device, textures::quad_layout(device), false, executor, wake);
        let atlas = textures::texture_bind_group(
            device,
            r.quad_layout(),
            &view,
            &device.create_sampler(&Default::default()),
        );
        let range = 0..n;
        let layer = LayerDraw {
            quads: 0..0,
            bind_group: &bind_group,
            ranges: std::slice::from_ref(&range),
            full_ranges: &[],
            highlights: &Highlights::default(),
            moved: &[],
            anchored: 0..0,
            fills: 0..0,
            live: false,
            preview: false,
            transform: (!placed.is_empty()).then_some(0),
        };
        let frame = Frame {
            offset: [0.0; 2],
            zoom,
            scale: 1.0,
            viewport_px: [w as f32, h as f32],
            background: [1.0; 4],
            grid_color: [0.0; 4],
            pattern: myelin_core::doc::CanvasPattern::Grid,
            tile: None,
            layers: if passes {
                &[]
            } else {
                std::slice::from_ref(&layer)
            },
            live: if passes { &records } else { &[] },
            preview: &[],
            moved_by: [0.0; 2],
            anchored: &[],
            full: &[],
            quads: &[],
            fills: &[],
            textures: &cache,
            glyph_atlas: &atlas,
            color_atlas: None,
            placed,
        };
        r.draw(device, queue, &view, &frame);
        let px = read(device, queue, &target, [w, h]);
        let at = |y: u32, x: u32, c: u32| px[((y * w + x) * 4 + c) as usize];
        let clear = (0..h)
            .flat_map(|y| (0..w).map(move |x| (y, x)))
            .find(|&(y, x)| at(y, x, 3) != 255);
        assert_eq!(clear, None, "pixel left translucent");
        (0..h)
            .flat_map(|y| (0..w).map(move |x| (y, x)))
            .map(|(y, x)| at(y, x, 1))
            .collect()
    }

    /// The target's RGBA8 rows, unpadded.
    fn read(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::Texture,
        [w, h]: [u32; 2],
    ) -> Vec<u8> {
        let row = (w * 4).next_multiple_of(256);
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([enc.finish()]);
        buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = buf.slice(..).get_mapped_range();
        data.chunks(row as usize)
            .flat_map(|r| &r[..(w * 4) as usize])
            .copied()
            .collect()
    }

    #[test]
    fn emoji_draw_their_own_colours_from_an_atlas_made_only_for_them() {
        use crate::blocks::{
            RendererInit,
            text::{TextRenderer, atlas::bucket, box_lines, box_runs},
        };
        let system =
            gpui_parley::ParleyTextSystem::new(gpui_render::SwashGlyphRasterizer::default())
                .with_system_fallback_family(gpui_fonts::IBM_PLEX.family)
                .with_fallback_families([gpui_fonts::NOTO_COLOR_EMOJI.family]);
        let system = std::sync::Arc::new(system);
        gpui::PlatformTextSystem::add_fonts(
            &*system,
            [gpui_fonts::IBM_PLEX, gpui_fonts::NOTO_COLOR_EMOJI]
                .map(|f| Cow::Borrowed(f.data))
                .into(),
        )
        .unwrap();
        let system = std::sync::Arc::new(gpui::WindowTextSystem::new(std::sync::Arc::new(
            gpui::TextSystem::new(system),
        )));

        // A ZWJ family, a skin tone in a ZWJ sequence, a flag and a keycap.
        let parts = [
            "a",
            "👨\u{200d}👩\u{200d}👧",
            "👩🏽\u{200d}💻",
            "🇬🇧",
            "1\u{fe0f}\u{20e3}",
        ];
        let text = parts.concat();
        let runs = box_runs(&Default::default(), &[(text.clone(), Default::default())]);
        let (lines, _) = box_lines(&system, &text, &runs, 32.0, 1000.0, 1.3);
        let ends: Vec<usize> = parts
            .iter()
            .scan(0, |at, p| {
                *at += p.len();
                Some(*at)
            })
            .collect();
        let stops = &lines[0].stops;
        assert_eq!(stops.iter().map(|s| s.0).skip(1).collect::<Vec<_>>(), ends);
        assert!(stops.windows(2).all(|s| s[1].1 > s[0].1), "{stops:?}");
        // One style run in two fonts: each fragment has its own text, which export draws.
        let texts: Vec<_> = lines[0]
            .runs
            .iter()
            .map(|r| &text[r.text.clone()])
            .collect();
        assert_eq!(texts, [parts[0].to_owned(), parts[1..].concat()]);

        let Some((device, queue)) = device() else {
            return;
        };
        let [w, h] = [256u32, 64];
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut r = Renderer::new(&device, &queue, format);
        r.set_palette(&queue, &Palette::default(), [0; 3], false);
        let mut text = TextRenderer::new(&RendererInit {
            device: &device,
            queue: &queue,
            format,
            quad_layout: r.quad_layout(),
            text_system: system.clone(),
        });
        let mut quads = Vec::new();
        for run in &lines[0].runs {
            for g in &run.glyphs {
                let pos = [g.pos[0], g.pos[1] + 8.0];
                let black = [0.0, 0.0, 0.0, 1.0];
                let (quad, partial) =
                    text.glyphs
                        .quad(&queue, run.font, g.id, 32.0, bucket(32.0), pos, black);
                assert!(!partial);
                quads.extend(quad);
                // Text alone makes no colour atlas.
                if quads.len() == 1 {
                    assert!(text.color_bind_group().is_none());
                }
            }
        }
        let kinds: Vec<_> = quads.iter().map(|q| q.src == QuadSrc::ColorGlyph).collect();
        assert_eq!(
            kinds,
            [false, true, true, true, true],
            "one glyph a cluster"
        );

        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let points = gpu::points_buffer(&device, 2, wgpu::BufferUsages::COPY_DST);
        let bind_group = gpu::points_bind_group(&device, r.points_layout(), &points.buf);
        let (wake, _rx) = futures::channel::mpsc::unbounded();
        let executor =
            gpui::BackgroundExecutor::new(std::sync::Arc::new(gpui::TestDispatcher::new(0)));
        let cache = TextureCache::new(
            &device,
            textures::quad_layout(&device),
            false,
            executor,
            wake,
        );
        let highlights = Highlights::default();
        let layer = LayerDraw {
            quads: 0..quads.len(),
            bind_group: &bind_group,
            ranges: &[],
            full_ranges: &[],
            highlights: &highlights,
            moved: &[],
            anchored: 0..0,
            fills: 0..0,
            live: false,
            preview: false,
            transform: None,
        };
        let frame = Frame {
            offset: [0.0; 2],
            zoom: 1.0,
            scale: 1.0,
            viewport_px: [w as f32, h as f32],
            background: [1.0; 4],
            grid_color: [0.0; 4],
            pattern: myelin_core::doc::CanvasPattern::Grid,
            tile: None,
            layers: std::slice::from_ref(&layer),
            live: &[],
            preview: &[],
            moved_by: [0.0; 2],
            anchored: &[],
            full: &[],
            quads: &quads,
            fills: &[],
            textures: &cache,
            glyph_atlas: text.atlas_bind_group(),
            color_atlas: text.color_bind_group(),
            placed: &[],
        };
        r.draw(
            &device,
            &queue,
            &target.create_view(&Default::default()),
            &frame,
        );
        let px = read(&device, &queue, &target, [w, h]);
        for (i, q) in quads.iter().enumerate() {
            let [x, y, qw, qh] = q.rect;
            let chroma = (y.max(0.0) as u32..((y + qh) as u32).min(h))
                .flat_map(|y| {
                    (x.max(0.0) as u32..((x + qw) as u32).min(w)).map(move |x| (x, y))
                })
                .map(|(x, y)| {
                    let p = &px[((y * w + x) * 4) as usize..][..3];
                    p.iter().max().unwrap() - p.iter().min().unwrap()
                })
                .max()
                .unwrap();
            // Black text stays grey, as does Noto's silhouette family; the rest show their own colours.
            assert_eq!(chroma > 60, i > 1, "glyph {i}: {chroma}");
        }

        // Past the largest bucket the bitmap is scaled, and the glyph keeps its size.
        let run = &lines[0].runs[1];
        let id = run.glyphs[0].id;
        let (big, _) = text.glyphs.quad(
            &queue,
            run.font,
            id,
            400.0,
            bucket(400.0),
            [0.0; 2],
            [1.0; 4],
        );
        let ratio = big.unwrap().rect[2] / quads[1].rect[2];
        assert!((ratio - 400.0 / 32.0).abs() < 1.0, "{ratio}");
    }

    fn pts(xy: &[[f32; 2]], r: f32) -> Vec<P3> {
        xy.iter().map(|p| [p[0], p[1], r]).collect()
    }

    #[test]
    fn a_highlight_stroke_never_darkens_where_it_overlaps_itself_but_separate_strokes_stack() {
        let Some((device, queue)) = device() else {
            return;
        };
        let size = [64, 16];
        let row = |img: Vec<u8>| img[8 * 64..9 * 64].to_vec();
        let once = row(render(
            &device,
            &queue,
            size,
            &[pts(&[[8.0, 8.0], [56.0, 8.0]], 4.0)],
            true,
            1.0,
            &[],
        ));
        let back_and_forth = row(render(
            &device,
            &queue,
            size,
            &[pts(
                &[[8.0, 8.0], [56.0, 8.0], [20.0, 8.5], [44.0, 7.5]],
                4.0,
            )],
            true,
            1.0,
            &[],
        ));
        let twice = row(render(
            &device,
            &queue,
            size,
            &[
                pts(&[[8.0, 8.0], [56.0, 8.0]], 4.0),
                pts(&[[8.0, 8.0], [56.0, 8.0]], 4.0),
            ],
            true,
            1.0,
            &[],
        ));
        assert!(once[32] < 220, "stroke drawn: {once:?}");
        assert_eq!(
            back_and_forth[8..56],
            once[8..56],
            "{back_and_forth:?} vs {once:?}"
        );
        assert!(twice[32] < once[32] - 20, "{twice:?}");
        // Loops past one box, and its radius swells past 30 between each pair of 30-wide points, one pair straddling the
        // top; `render` checks the boxes cover it all.
        let swell: Vec<P3> = (0..20)
            .map(|i| (15.0 + 30.0 * i as f32).to_radians())
            .enumerate()
            .map(|(i, a)| {
                [
                    80.0 + 20.0 * a.cos(),
                    80.0 + 20.0 * a.sin(),
                    if i % 4 < 2 { 1.0 } else { 30.0 },
                ]
            })
            .collect();
        render(&device, &queue, [160, 160], &[swell], true, 1.0, &[]);
    }

    // Guards `ink::self_overlaps` against the shader: it flags a stroke exactly when skipping the passes would show.
    #[test]
    fn strokes_skip_the_highlight_passes_exactly_when_that_draws_the_same() {
        let Some((device, queue)) = device() else {
            return;
        };
        let r = 18.0;
        let arc = |radius: f32, turn: f32, n: usize| {
            (0..=n)
                .map(|i| i as f32 / n as f32 * turn)
                .map(|a| [120.0 + radius * a.cos(), 120.0 + radius * a.sin()])
                .collect::<Vec<_>>()
        };
        let zigzag = |amp: f32, step: f32| {
            (0..60)
                .map(|i| {
                    [
                        30.0 + i as f32 * step,
                        120.0 + if i % 2 == 0 { amp } else { -amp },
                    ]
                })
                .collect::<Vec<_>>()
        };
        let pi = std::f32::consts::PI;
        let cases = [
            ("wide U-turn", arc(1.5 * r, pi, 40), false),
            ("U-turn near the limit", arc(1.3 * r, pi, 40), false),
            (
                "long-legged corner",
                vec![[40.0, 60.0], [160.0, 60.0], [160.0, 200.0]],
                false,
            ),
            ("U-turn at r", arc(r, pi, 40), true),
            ("tight U-turn", arc(0.5 * r, pi, 40), true),
            (
                "dense samples whose rounding wiggles",
                arc(1.5 * r, pi, 200),
                true,
            ),
            ("fine zigzag", zigzag(0.3, 1.5), true),
            (
                "back and forth",
                vec![[20.0, 120.0], [220.0, 120.0], [20.0, 125.0]],
                true,
            ),
            ("loop crossing itself", arc(2.5 * r, 2.2 * pi, 80), true),
            (
                "parallel legs just apart",
                vec![
                    [20.0, 60.0],
                    [200.0, 60.0],
                    [200.0, 60.0 + 2.3 * r],
                    [20.0, 60.0 + 2.3 * r],
                ],
                false,
            ),
        ];
        for (name, xy, folds) in cases {
            let s = pts(&xy, r);
            assert_eq!(
                crate::ink::self_overlaps(&pack_stroke(&s, HIGHLIGHT)),
                folds,
                "{name}"
            );
            let shows = [1.0, 4.0].into_iter().any(|zoom| {
                let size = [(240.0 * zoom) as u32; 2];
                let with = render(
                    &device,
                    &queue,
                    size,
                    std::slice::from_ref(&s),
                    true,
                    zoom,
                    &[],
                );
                let without = render(
                    &device,
                    &queue,
                    size,
                    std::slice::from_ref(&s),
                    false,
                    zoom,
                    &[],
                );
                with.iter().zip(&without).any(|(a, b)| a.abs_diff(*b) > 2)
            });
            assert_eq!(shows, folds, "{name}");
        }
    }

    #[test]
    fn a_placed_layer_is_turned_about_its_pivot_on_the_gpu() {
        let Some((device, queue)) = device() else {
            return;
        };
        let line: Vec<P3> = (0..=10).map(|i| [i as f32 * 4.0, 0.0, 3.0]).collect();
        let turn = myelin_core::transform::Transform::new([80.0, 40.0], [1.0; 2], 1.5707964);
        let placed = Placed::new(turn.unwrap().around([0.0; 2]).unwrap(), [0.0; 2]);
        let px = render(
            &device,
            &queue,
            [128, 128],
            &[line],
            false,
            1.0,
            &[placed.unwrap()],
        );
        let green = |x: usize, y: usize| px[y * 128 + x];
        assert!(
            green(80, 60) < 240,
            "ink runs downward from the moved pivot"
        );
        assert!(green(20, 1) > 250, "nothing is left where it was laid out");
    }
}
