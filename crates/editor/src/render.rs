use std::{borrow::Cow, ops::Range};

use gpui_wgpu::wgpu::{self, util::DeviceExt as _};

use myelin_core::doc::LayerId;

use crate::{
    gpu,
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
struct QuadInst {
    rect: [f32; 4],
    uv: [f32; 4],
    tint: [f32; 4],
}

/// A world-space rect drawn with a cached texture, or flat-coloured when `tex` is `None`.
#[derive(Clone, Copy)]
pub struct Quad {
    /// x, y, w, h in world units.
    pub rect: [f32; 4],
    /// u0, v0, u1, v1.
    pub uv: [f32; 4],
    /// Premultiplied, target-space; multiplies the texel.
    pub tint: [f32; 4],
    pub tex: Option<TextureKey>,
}

impl Quad {
    pub fn solid(rect: [f32; 4], color: [f32; 4]) -> Self {
        Self { rect, uv: [0.0, 0.0, 1.0, 1.0], tint: color, tex: None }
    }

    pub fn textured(rect: [f32; 4], tex: TextureKey, alpha: f32) -> Self {
        Self { rect, uv: [0.0, 0.0, 1.0, 1.0], tint: [alpha; 4], tex: Some(tex) }
    }
}

/// Draws a layer's own pipelines between its quads and its ink; the globals bind group is group 0.
pub type LayerHook<'a> = &'a dyn Fn(LayerId, &mut wgpu::RenderPass<'_>, &wgpu::BindGroup);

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
    /// A translated copy of the stroke being dragged, drawn at the layer flagged `preview`.
    pub preview: &'a [[u32; 2]],
    pub quads: &'a [Quad],
    pub textures: &'a TextureCache,
    pub hook: LayerHook<'a>,
}

pub struct LayerDraw<'a> {
    pub id: LayerId,
    /// Indices into `Frame::quads`.
    pub quads: Range<usize>,
    pub bind_group: &'a wgpu::BindGroup,
    pub ranges: &'a [Range<u32>],
    pub live: bool,
    pub preview: bool,
}

struct LiveStrokeBuffer {
    buf: wgpu::Buffer,
    cap: u64,
    bind_group: wgpu::BindGroup,
}

pub struct Renderer {
    ink_pipeline: wgpu::RenderPipeline,
    grid_pipeline: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    palette: wgpu::Buffer,
    globals: wgpu::BindGroup,
    points_layout: wgpu::BindGroupLayout,
    globals_layout: wgpu::BindGroupLayout,
    quad_layout: wgpu::BindGroupLayout,
    quad_pipeline: wgpu::RenderPipeline,
    white: wgpu::BindGroup,
    quad_buf: wgpu::Buffer,
    quad_scratch: Vec<QuadInst>,
    live: LiveStrokeBuffer,
    preview: LiveStrokeBuffer,
    ink_color: [f32; 4],
    colors: [[f32; 4]; 9],
}

/// Colours 1..=8 (sRGB); entry 0 is the theme's ink colour.
const COLORS: [[f32; 3]; 8] = [
    [0.86, 0.20, 0.18],
    [0.96, 0.55, 0.10],
    [0.90, 0.78, 0.10],
    [0.20, 0.65, 0.30],
    [0.10, 0.65, 0.75],
    [0.20, 0.40, 0.90],
    [0.55, 0.30, 0.85],
    [0.90, 0.35, 0.65],
];

pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

pub fn target_color(rgba: [f32; 4], srgb: bool) -> [f32; 4] {
    let f = |c: f32| if srgb { srgb_to_linear(c) } else { c } * rgba[3];
    [f(rgba[0]), f(rgba[1]), f(rgba[2]), rgba[3]]
}

fn quad_buffer(device: &wgpu::Device, cap: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("quads"),
        size: cap * size_of::<QuadInst>() as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn live_buffer(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, cap: u64) -> LiveStrokeBuffer {
    let buf = gpu::points_buffer(device, cap, wgpu::BufferUsages::COPY_DST);
    let bind_group = gpu::points_bind_group(device, layout, &buf);
    LiveStrokeBuffer { buf, cap, bind_group }
}

/// Uploads `records` and returns how many instances to draw (the two trailing zero records are not).
fn fill(slot: &mut LiveStrokeBuffer, device: &wgpu::Device, queue: &wgpu::Queue, layout: &wgpu::BindGroupLayout, records: &[[u32; 2]]) -> u32 {
    let n = records.len().saturating_sub(2) as u32;
    if n > 0 {
        if records.len() as u64 > slot.cap {
            *slot = live_buffer(device, layout, (records.len() as u64).next_power_of_two());
        }
        queue.write_buffer(&slot.buf, 0, bytemuck::cast_slice(records));
    }
    n
}

impl Renderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ink"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("ink.wgsl"))),
        });
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ink-uniforms"),
            size: size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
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
        let globals = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ink-globals"),
            layout: &globals_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: palette.as_entire_binding() },
            ],
        });
        let points_layout = gpu::points_layout(device);
        let premultiplied = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = |label, shader: &wgpu::ShaderModule, layouts: &[Option<&wgpu::BindGroupLayout>], buffers: &[wgpu::VertexBufferLayout], vs, fs, topology| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: layouts,
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState { color: premultiplied, alpha: premultiplied }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState { topology, ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let ink_pipeline = pipeline(
            "ink",
            &shader,
            &[Some(&globals_layout), Some(&points_layout)],
            &[],
            "ink_vs",
            "ink_fs",
            wgpu::PrimitiveTopology::TriangleStrip,
        );
        let grid_pipeline = pipeline("grid", &shader, &[Some(&globals_layout)], &[], "grid_vs", "grid_fs", wgpu::PrimitiveTopology::TriangleList);
        let quad_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("quad"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("quad.wgsl"))),
        });
        let quad_layout = textures::quad_layout(device);
        const ATTRS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4];
        let quad_pipeline = pipeline(
            "quad",
            &quad_shader,
            &[Some(&globals_layout), Some(&quad_layout)],
            &[wgpu::VertexBufferLayout {
                array_stride: size_of::<QuadInst>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &ATTRS,
            }],
            "quad_vs",
            "quad_fs",
            wgpu::PrimitiveTopology::TriangleStrip,
        );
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
        let quad_buf = quad_buffer(device, 256);
        let live = live_buffer(device, &points_layout, 1024);
        let preview = live_buffer(device, &points_layout, 1024);
        Self {
            ink_pipeline,
            grid_pipeline,
            uniforms,
            palette,
            globals,
            points_layout,
            globals_layout,
            quad_layout,
            quad_pipeline,
            white,
            quad_buf,
            quad_scratch: Vec::new(),
            live,
            preview,
            ink_color: [f32::NAN; 4],
            colors: [[0.0; 4]; 9],
        }
    }

    pub fn globals_layout(&self) -> &wgpu::BindGroupLayout {
        &self.globals_layout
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

    pub fn set_ink_color(&mut self, queue: &wgpu::Queue, rgba: [f32; 4], srgb: bool) {
        if rgba.iter().zip(&self.ink_color).all(|(a, b)| a == b) {
            return;
        }
        self.ink_color = rgba;
        let mut palette = [[0.0f32; 4]; 256];
        palette[0] = target_color(rgba, srgb);
        for (i, c) in COLORS.iter().enumerate() {
            palette[i + 1] = target_color([c[0], c[1], c[2], 1.0], srgb);
        }
        self.colors.copy_from_slice(&palette[..9]);
        queue.write_buffer(&self.palette, 0, bytemuck::cast_slice(&palette));
    }

    pub fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, view: &wgpu::TextureView, f: &Frame) -> u32 {
        let px_per_unit = f.zoom * f.scale;
        let n_max = ((4.0 * px_per_unit.sqrt()).ceil() as u32).clamp(2, 16);
        let (grid_step, grid_minor_alpha) = grid_level(f.zoom);
        queue.write_buffer(
            &self.uniforms,
            0,
            bytemuck::bytes_of(&Uniforms {
                offset: f.offset,
                px_per_unit,
                n_max,
                viewport: f.viewport_px,
                grid_step,
                grid_minor_alpha,
                grid_line_px: 0.5 * f.zoom.max(1.0) * f.scale,
                _pad: [0.0; 3],
                grid_color: f.grid_color,
            }),
        );
        let live_points = fill(&mut self.live, device, queue, &self.points_layout, f.live);
        let preview_points = fill(&mut self.preview, device, queue, &self.points_layout, f.preview);

        self.quad_scratch.clear();
        self.quad_scratch.extend(f.quads.iter().map(|q| QuadInst { rect: q.rect, uv: q.uv, tint: q.tint }));
        if self.quad_scratch.len() as u64 * size_of::<QuadInst>() as u64 > self.quad_buf.size() {
            self.quad_buf = quad_buffer(device, (self.quad_scratch.len() as u64).next_power_of_two());
        }
        queue.write_buffer(&self.quad_buf, 0, bytemuck::cast_slice(&self.quad_scratch));

        let verts = 2 * (n_max + 3);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("background") });
        let mut instances = live_points + preview_points;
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
                    pass.set_pipeline(&self.quad_pipeline);
                    pass.set_vertex_buffer(0, self.quad_buf.slice(..));
                    let mut i = layer.quads.start;
                    while i < layer.quads.end {
                        let tex = f.quads[i].tex;
                        let n = f.quads[i..layer.quads.end].iter().take_while(|q| q.tex == tex).count();
                        let bg = match tex {
                            None => Some(&self.white),
                            Some(k) => f.textures.bind_group(k),
                        };
                        if let Some(bg) = bg {
                            pass.set_bind_group(1, bg, &[]);
                            pass.draw(0..4, i as u32..(i + n) as u32);
                        }
                        i += n;
                    }
                }
                (f.hook)(layer.id, &mut pass, &self.globals);
                pass.set_pipeline(&self.ink_pipeline);
                pass.set_bind_group(0, &self.globals, &[]);
                if !layer.ranges.is_empty() {
                    pass.set_bind_group(1, layer.bind_group, &[]);
                }
                for range in layer.ranges {
                    instances += range.len() as u32;
                    pass.draw(0..verts, range.clone());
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