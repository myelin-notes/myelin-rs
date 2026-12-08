use std::{borrow::Cow, ops::Range};

use gpui_wgpu::wgpu::{self, util::DeviceExt as _};

use crate::{
    gpu,
    palette::Palette,
    textures::{self, TextureKey, TextureCache},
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
    _pad: [f32; 3],
    grid_color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct QuadInst {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub tint: [f32; 4],
}

pub(crate) fn quad_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4];
    wgpu::VertexBufferLayout { array_stride: size_of::<QuadInst>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &ATTRS }
}

/// A world-space triangle-list vertex; `color` is premultiplied, target-space.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct FillVertex {
    pub pos: [f32; 2],
    pub color: [f32; 4],
}

fn fill_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4];
    wgpu::VertexBufferLayout { array_stride: size_of::<FillVertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &ATTRS }
}

#[derive(Clone, Copy, PartialEq)]
pub enum QuadSrc {
    Solid,
    Texture(TextureKey),
    /// Alpha mask in `Frame::glyph_atlas`, coloured by the tint.
    Glyph,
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
        Self { rect, uv: [0.0, 0.0, 1.0, 1.0], tint: color, src: QuadSrc::Solid }
    }

    pub fn textured(rect: [f32; 4], tex: TextureKey, alpha: f32) -> Self {
        Self { rect, uv: [0.0, 0.0, 1.0, 1.0], tint: [alpha; 4], src: QuadSrc::Texture(tex) }
    }

    pub fn rounded(rect: [f32; 4], radius: f32, color: [f32; 4]) -> Self {
        let r = radius.min(rect[2] / 2.0).min(rect[3] / 2.0);
        Self { rect, uv: [rect[2] / 2.0, rect[3] / 2.0, r, 0.0], tint: color, src: QuadSrc::Round }
    }

    /// A CSS box shadow of `rect`: `blur` is the CSS blur radius, `spread` may be negative.
    pub fn shadow(rect: [f32; 4], radius: f32, offset: [f32; 2], blur: f32, spread: f32, color: [f32; 4]) -> Self {
        let (hw, hh) = ((rect[2] / 2.0 + spread).max(0.0), (rect[3] / 2.0 + spread).max(0.0));
        let sigma = blur / 2.0;
        let pad = 3.0 * sigma;
        let (cx, cy) = (rect[0] + rect[2] / 2.0 + offset[0], rect[1] + rect[3] / 2.0 + offset[1]);
        let r = (radius + spread).clamp(0.0, hw.min(hh));
        Self { rect: [cx - hw - pad, cy - hh - pad, 2.0 * (hw + pad), 2.0 * (hh + pad)], uv: [hw, hh, r, sigma], tint: color, src: QuadSrc::Round }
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
    pub layers: &'a [LayerDraw<'a>],
    pub live: &'a [[u32; 2]],
    /// A remapped copy of the stroke being resized, drawn at the layer flagged `preview`.
    pub preview: &'a [[u32; 2]],
    /// World offset that each layer's `moved` ranges are drawn at.
    pub moved_by: [f32; 2],
    /// Anchored strokes of every layer, drawn above that layer's blocks; each `LayerDraw::anchored` is a range of it.
    pub anchored: &'a [[u32; 2]],
    pub quads: &'a [Quad],
    /// Shape fills of every layer, drawn above that layer's quads and below its ink; each `LayerDraw::fills` is a range of it.
    pub fills: &'a [FillVertex],
    pub textures: &'a TextureCache,
    pub glyph_atlas: &'a wgpu::BindGroup,
}

pub struct LayerDraw<'a> {
    /// Indices into `Frame::quads`.
    pub quads: Range<usize>,
    pub bind_group: &'a wgpu::BindGroup,
    pub ranges: &'a [Range<u32>],
    /// Strokes being moved, drawn from this layer's own buffer at `Frame::moved_by`.
    pub moved: &'a [Range<u32>],
    pub anchored: Range<u32>,
    pub fills: Range<u32>,
    pub live: bool,
    pub preview: bool,
}

struct LiveStrokeBuffer {
    buf: gpu::GrowBuffer,
    bind_group: wgpu::BindGroup,
}

pub struct Renderer {
    ink_pipeline: wgpu::RenderPipeline,
    grid_pipeline: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    palette: wgpu::Buffer,
    globals: wgpu::BindGroup,
    moved_uniforms: wgpu::Buffer,
    moved_globals: wgpu::BindGroup,
    points_layout: wgpu::BindGroupLayout,
    quad_layout: wgpu::BindGroupLayout,
    quad_pipeline: wgpu::RenderPipeline,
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
    uploaded: Option<(Palette, [u8; 3])>,
    colors: [[f32; 4]; 9],
}

pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

pub fn target_color(rgba: [f32; 4], srgb: bool) -> [f32; 4] {
    let f = |c: f32| if srgb { srgb_to_linear(c) } else { c } * rgba[3];
    [f(rgba[0]), f(rgba[1]), f(rgba[2]), rgba[3]]
}

fn live_buffer(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, cap: u64) -> LiveStrokeBuffer {
    let buf = gpu::points_buffer(device, cap, wgpu::BufferUsages::COPY_DST);
    let bind_group = gpu::points_bind_group(device, layout, &buf.buf);
    LiveStrokeBuffer { buf, bind_group }
}

/// Uploads `records` and returns how many instances to draw (the two trailing zero records are not).
fn fill(slot: &mut LiveStrokeBuffer, device: &wgpu::Device, queue: &wgpu::Queue, layout: &wgpu::BindGroupLayout, records: &[[u32; 2]]) -> u32 {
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

impl Renderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ink"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(concat!(include_str!("globals.wgsl"), include_str!("ink.wgsl")))),
        });
        let uniform_buf = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size_of::<Uniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let (uniforms, moved_uniforms) = (uniform_buf("ink-uniforms"), uniform_buf("ink-moved-uniforms"));
        let palette = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ink-palette"),
            size: 256 * 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None };
        let buffer = |ty| wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None };
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ink-globals-layout"),
            entries: &[
                entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, buffer(wgpu::BufferBindingType::Uniform)),
                entry(1, wgpu::ShaderStages::VERTEX, buffer(wgpu::BufferBindingType::Storage { read_only: true })),
            ],
        });
        let globals_for = |u: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ink-globals"),
                layout: &globals_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: u.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: palette.as_entire_binding() }],
            })
        };
        let (globals, moved_globals) = (globals_for(&uniforms), globals_for(&moved_uniforms));
        let points_layout = gpu::points_layout(device);
        let ink_pipeline = gpu::pipeline(
            device,
            format,
            "ink",
            &shader,
            &[Some(&globals_layout), Some(&points_layout)],
            &[],
            "ink_vs",
            "ink_fs",
            wgpu::PrimitiveTopology::TriangleStrip,
        );
        let grid_pipeline =
            gpu::pipeline(device, format, "grid", &shader, &[Some(&globals_layout)], &[], "grid_vs", "grid_fs", wgpu::PrimitiveTopology::TriangleList);
        let quad_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("quad"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(concat!(include_str!("globals.wgsl"), include_str!("quad.wgsl")))),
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
        let fill_buf = gpu::GrowBuffer::new(device, "fills", wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, 1024 * size_of::<FillVertex>() as u64);
        let white_tex = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("white"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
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
        let white = textures::texture_bind_group(device, &quad_layout, &white_tex.create_view(&Default::default()), &sampler);
        let quad_buf = gpu::GrowBuffer::new(device, "quads", wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, 256 * size_of::<QuadInst>() as u64);
        let live = live_buffer(device, &points_layout, 1024);
        let preview = live_buffer(device, &points_layout, 1024);
        let anchored = live_buffer(device, &points_layout, 1024);
        Self {
            ink_pipeline,
            grid_pipeline,
            uniforms,
            palette,
            globals,
            moved_uniforms,
            moved_globals,
            points_layout,
            quad_layout,
            quad_pipeline,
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
            uploaded: None,
            colors: [[0.0; 4]; 9],
        }
    }

    pub fn quad_layout(&self) -> &wgpu::BindGroupLayout {
        &self.quad_layout
    }

    /// Target-space premultiplied colours: 0 is the theme ink, 1..=8 the stroke palette.
    pub fn colors(&self) -> &[[f32; 4]; 9] {
        &self.colors
    }

    pub fn points_layout(&self) -> &wgpu::BindGroupLayout {
        &self.points_layout
    }

    pub fn set_palette(&mut self, queue: &wgpu::Queue, palette: &Palette, ink: [u8; 3], srgb: bool) {
        if self.uploaded.as_ref().is_some_and(|(p, i)| p == palette && *i == ink) {
            return;
        }
        self.uploaded = Some((palette.clone(), ink));
        let table = palette.table(ink).map(|[r, g, b]| target_color([f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0, 1.0], srgb));
        self.colors.copy_from_slice(&table[..9]);
        queue.write_buffer(&self.palette, 0, bytemuck::cast_slice(&table));
    }

    pub fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, view: &wgpu::TextureView, f: &Frame) -> u32 {
        let px_per_unit = f.zoom * f.scale;
        let n_max = ((4.0 * px_per_unit.sqrt()).ceil() as u32).clamp(2, 16);
        let (grid_step, grid_minor_alpha) = grid_level(f.zoom);
        let mut u = Uniforms {
            offset: f.offset,
            px_per_unit,
            n_max,
            viewport: f.viewport_px,
            grid_step,
            grid_minor_alpha,
            grid_line_px: 0.5 * f.zoom.max(1.0) * f.scale,
            _pad: [0.0; 3],
            grid_color: f.grid_color,
        };
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&u));
        if f.layers.iter().any(|l| !l.moved.is_empty()) {
            u.offset = [f.offset[0] + f.moved_by[0], f.offset[1] + f.moved_by[1]];
            queue.write_buffer(&self.moved_uniforms, 0, bytemuck::bytes_of(&u));
        }
        let live_points = fill(&mut self.live, device, queue, &self.points_layout, f.live);
        let preview_points = fill(&mut self.preview, device, queue, &self.points_layout, f.preview);
        let anchored_points = fill(&mut self.anchored, device, queue, &self.points_layout, f.anchored);

        self.quad_scratch.clear();
        self.quad_scratch.extend(f.quads.iter().map(|q| QuadInst { rect: q.rect, uv: q.uv, tint: q.tint }));
        let bytes = bytemuck::cast_slice(&self.quad_scratch);
        self.quad_buf.reserve(device, queue, bytes.len() as u64, 0);
        queue.write_buffer(&self.quad_buf.buf, 0, bytes);

        if !f.fills.is_empty() {
            let bytes = bytemuck::cast_slice(f.fills);
            self.fill_buf.reserve(device, queue, bytes.len() as u64, 0);
            queue.write_buffer(&self.fill_buf.buf, 0, bytes);
        }

        let verts = 2 * (n_max + 3);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("background") });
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
            pass.set_bind_group(0, &self.globals, &[]);
            pass.set_pipeline(&self.grid_pipeline);
            pass.draw(0..3, 0..1);
            pass.set_pipeline(&self.ink_pipeline);
            let mut live_drawn = live_points == 0;
            for layer in f.layers {
                if !layer.quads.is_empty() {
                    pass.set_vertex_buffer(0, self.quad_buf.buf.slice(..));
                    let mut bound = None;
                    let mut i = layer.quads.start;
                    while i < layer.quads.end {
                        let src = f.quads[i].src;
                        let n = f.quads[i..layer.quads.end].iter().take_while(|q| q.src == src).count();
                        let bg = match src {
                            QuadSrc::Solid | QuadSrc::Round => Some(&self.white),
                            QuadSrc::Texture(k) => f.textures.bind_group(k),
                            QuadSrc::Glyph => Some(f.glyph_atlas),
                        };
                        if let Some(bg) = bg {
                            let pipeline = match src {
                                QuadSrc::Glyph => 1,
                                QuadSrc::Round => 2,
                                _ => 0,
                            };
                            if bound != Some(pipeline) {
                                bound = Some(pipeline);
                                pass.set_pipeline([&self.quad_pipeline, &self.glyph_pipeline, &self.round_pipeline][pipeline]);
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
                pass.set_pipeline(&self.ink_pipeline);
                pass.set_bind_group(0, &self.globals, &[]);
                if !layer.ranges.is_empty() {
                    pass.set_bind_group(1, layer.bind_group, &[]);
                }
                for range in layer.ranges {
                    instances += range.len() as u32;
                    pass.draw(0..verts, range.clone());
                }
                if !layer.moved.is_empty() {
                    pass.set_bind_group(0, &self.moved_globals, &[]);
                    pass.set_bind_group(1, layer.bind_group, &[]);
                    for range in layer.moved {
                        instances += range.len() as u32;
                        pass.draw(0..verts, range.clone());
                    }
                    pass.set_bind_group(0, &self.globals, &[]);
                }
                if !layer.anchored.is_empty() {
                    pass.set_bind_group(1, &self.anchored.bind_group, &[]);
                    pass.draw(0..verts, layer.anchored.clone());
                }
                if layer.preview && preview_points > 0 {
                    pass.set_bind_group(1, &self.preview.bind_group, &[]);
                    pass.draw(0..verts, 0..preview_points);
                }
                if layer.live && !live_drawn {
                    live_drawn = true;
                    pass.set_bind_group(1, &self.live.bind_group, &[]);
                    pass.draw(0..verts, 0..live_points);
                }
            }
            if !live_drawn {
                pass.set_bind_group(1, &self.live.bind_group, &[]);
                pass.draw(0..verts, 0..live_points);
            }
        }
        queue.submit([enc.finish()]);
        instances
    }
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