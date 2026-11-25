//! The custom wgpu pass: background, grid, each layer's ink at one LOD, and the live stroke at the active layer's depth.

use std::{borrow::Cow, ops::Range};

use gpui_wgpu::wgpu;

use crate::gpu;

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
    /// Live stroke records followed by two zero records.
    pub live: &'a [[u32; 2]],
}

pub struct LayerDraw<'a> {
    pub bind_group: &'a wgpu::BindGroup,
    pub ranges: &'a [Range<u32>],
    pub live: bool,
}

struct Live {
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
    live: Live,
    ink_color: [f32; 4],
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

/// Premultiplied colour in the target's space.
pub fn target_color(rgba: [f32; 4], srgb: bool) -> [f32; 4] {
    let f = |c: f32| if srgb { srgb_to_linear(c) } else { c } * rgba[3];
    [f(rgba[0]), f(rgba[1]), f(rgba[2]), rgba[3]]
}

fn live_buffer(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, cap: u64) -> Live {
    let buf = gpu::points_buffer(device, cap, wgpu::BufferUsages::COPY_DST);
    let bind_group = gpu::points_bind_group(device, layout, &buf);
    Live { buf, cap, bind_group }
}

impl Renderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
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
        let pipeline = |label, layouts: &[Option<&wgpu::BindGroupLayout>], vs, fs, topology| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: layouts,
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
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
            &[Some(&globals_layout), Some(&points_layout)],
            "ink_vs",
            "ink_fs",
            wgpu::PrimitiveTopology::TriangleStrip,
        );
        let grid_pipeline = pipeline("grid", &[Some(&globals_layout)], "grid_vs", "grid_fs", wgpu::PrimitiveTopology::TriangleList);
        let live = live_buffer(device, &points_layout, 1024);
        Self { ink_pipeline, grid_pipeline, uniforms, palette, globals, points_layout, live, ink_color: [f32::NAN; 4] }
    }

    pub fn points_layout(&self) -> &wgpu::BindGroupLayout {
        &self.points_layout
    }

    /// Rewrites the palette when the theme's ink colour (sRGB rgba) changes.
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
        queue.write_buffer(&self.palette, 0, bytemuck::cast_slice(&palette));
    }

    /// Instances drawn.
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
        let live_points = f.live.len().saturating_sub(2) as u32;
        if live_points > 0 {
            if f.live.len() as u64 > self.live.cap {
                self.live = live_buffer(device, &self.points_layout, (f.live.len() as u64).next_power_of_two());
            }
            queue.write_buffer(&self.live.buf, 0, bytemuck::cast_slice(f.live));
        }

        let verts = 2 * (n_max + 3);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("ink") });
        let mut instances = live_points;
        {
            let [r, g, b, a] = f.background.map(f64::from);
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ink"),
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
                if !layer.ranges.is_empty() {
                    pass.set_bind_group(1, layer.bind_group, &[]);
                }
                for range in layer.ranges {
                    instances += range.len() as u32;
                    pass.draw(0..verts, range.clone());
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

/// Port of myelin's `backgroundGridLevel`: (step in world units, alpha of the odd lines).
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