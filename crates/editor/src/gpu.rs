use crate::ink::{Ink, LEVELS, LevelMove};
use gpui_wgpu::wgpu::{self, util::DeviceExt};

const MIN_CAP: u64 = 4096;
const POINT_BYTES: u64 = 8;

/// A buffer that grows by doubling; callers rebuild any bind group over it when `reserve` reports a new allocation.
pub struct GrowBuffer {
    pub buf: wgpu::Buffer,
    label: &'static str,
    usage: wgpu::BufferUsages,
}

impl GrowBuffer {
    pub fn new(
        device: &wgpu::Device,
        label: &'static str,
        usage: wgpu::BufferUsages,
        size: u64,
    ) -> Self {
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage,
            mapped_at_creation: false,
        });
        Self { buf, label, usage }
    }

    pub fn size(&self) -> u64 {
        self.buf.size()
    }

    /// Ensures `need` bytes, copying the first `keep` over a reallocation (needs `COPY_SRC` when `keep > 0`).
    pub fn reserve(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        need: u64,
        keep: u64,
    ) -> bool {
        if need <= self.size() {
            return false;
        }
        let new = Self::new(device, self.label, self.usage, (self.size() * 2).max(need));
        if keep > 0 {
            let mut enc = device.create_command_encoder(&Default::default());
            enc.copy_buffer_to_buffer(&self.buf, 0, &new.buf, 0, keep);
            queue.submit([enc.finish()]);
        }
        self.buf = new.buf;
        true
    }
}

#[allow(clippy::too_many_arguments)]
pub fn pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    label: &str,
    shader: &wgpu::ShaderModule,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    buffers: &[wgpu::VertexBufferLayout],
    vs: &str,
    fs: &str,
    topology: wgpu::PrimitiveTopology,
) -> wgpu::RenderPipeline {
    let premultiplied = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    };
    let blend = wgpu::BlendState {
        color: premultiplied,
        alpha: premultiplied,
    };
    blend_pipeline(
        device,
        format,
        label,
        shader,
        layouts,
        buffers,
        vs,
        fs,
        topology,
        blend,
        wgpu::ColorWrites::ALL,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn blend_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    label: &str,
    shader: &wgpu::ShaderModule,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    buffers: &[wgpu::VertexBufferLayout],
    vs: &str,
    fs: &str,
    topology: wgpu::PrimitiveTopology,
    blend: wgpu::BlendState,
    write_mask: wgpu::ColorWrites,
) -> wgpu::RenderPipeline {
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
                blend: Some(blend),
                write_mask,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

struct LodBuffer {
    buf: GrowBuffer,
    len: u32,
    bind_group: wgpu::BindGroup,
}

pub fn points_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ink-points-layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

pub fn points_buffer(device: &wgpu::Device, cap: u64, usage: wgpu::BufferUsages) -> GrowBuffer {
    GrowBuffer::new(
        device,
        "ink-points",
        usage | wgpu::BufferUsages::STORAGE,
        cap * POINT_BYTES,
    )
}

pub fn points_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ink-points-bg"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buf.as_entire_binding(),
        }],
    })
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuLevelMove {
    src: u32,
    dst: u32,
    len: u32,
    first: u32,
    by: [i32; 2],
}

/// Runs `Ink`'s moves on the GPU: wgpu can't copy a buffer onto itself, and the records need shifting anyway.
pub struct LevelMover {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
}

impl LevelMover {
    pub fn new(device: &wgpu::Device) -> Self {
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ink-move-layout"),
            entries: &[storage(0, false), storage(1, true)],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ink-move"),
            source: wgpu::ShaderSource::Wgsl(include_str!("move.wgsl").into()),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ink-move"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ink-move"),
            layout: Some(&pl),
            module: &module,
            entry_point: Some("move_ink"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self { pipeline, layout }
    }

    fn encode(
        &self,
        device: &wgpu::Device,
        enc: &mut wgpu::CommandEncoder,
        buf: &wgpu::Buffer,
        moves: impl Iterator<Item = LevelMove>,
    ) {
        let mut total = 0;
        let ops: Vec<GpuLevelMove> = moves
            .map(|m| {
                let op = GpuLevelMove {
                    src: m.src,
                    dst: m.dst,
                    len: m.len,
                    first: total,
                    by: m.by,
                };
                total += m.len;
                op
            })
            .collect();
        if total == 0 {
            return;
        }
        let ops = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ink-move-ops"),
            contents: bytemuck::cast_slice(&ops),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ink-move"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: ops.as_entire_binding(),
                },
            ],
        });
        let groups = total.div_ceil(64);
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(groups.min(65535), groups.div_ceil(65535), 1);
    }
}

const LEVEL_USAGE: wgpu::BufferUsages =
    wgpu::BufferUsages::COPY_DST.union(wgpu::BufferUsages::COPY_SRC);

pub struct GpuInk {
    layout: wgpu::BindGroupLayout,
    levels: [LodBuffer; LEVELS],
}

impl GpuInk {
    pub fn new(device: &wgpu::Device, layout: wgpu::BindGroupLayout) -> Self {
        let levels = std::array::from_fn(|_| {
            let buf = points_buffer(device, MIN_CAP, LEVEL_USAGE);
            let bind_group = points_bind_group(device, &layout, &buf.buf);
            LodBuffer {
                buf,
                len: 0,
                bind_group,
            }
        });
        Self { layout, levels }
    }

    pub fn bind_group(&self, level: usize) -> &wgpu::BindGroup {
        &self.levels[level].bind_group
    }

    pub fn gpu_bytes(&self) -> u64 {
        self.levels.iter().map(|l| l.buf.size()).sum()
    }

    pub fn sync(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mover: &LevelMover,
        ink: &mut Ink,
    ) {
        for (k, lv) in self.levels.iter_mut().enumerate() {
            let (start, staged) = ink.staged(k);
            if start == 0 {
                lv.len = 0;
            } else {
                debug_assert_eq!(start, lv.len);
            }
            if staged.is_empty() {
                continue;
            }
            // Two zero records must always follow the last one: the shader reads i+1 and i+2.
            let need = lv.len as u64 + staged.len() as u64 + 2;
            if lv.buf.reserve(
                device,
                queue,
                need * POINT_BYTES,
                lv.len as u64 * POINT_BYTES,
            ) {
                lv.bind_group = points_bind_group(device, &self.layout, &lv.buf.buf);
            }
            queue.write_buffer(
                &lv.buf.buf,
                lv.len as u64 * POINT_BYTES,
                bytemuck::cast_slice(staged),
            );
            lv.len += staged.len() as u32;
        }
        let (moves, clears) = (ink.take_moves(), ink.take_clears());
        if !moves.is_empty() || !clears.is_empty() {
            let mut enc = device.create_command_encoder(&Default::default());
            // Before the clears: a move reads the records its stroke's removal clears.
            for (k, lv) in self.levels.iter().enumerate().skip(1) {
                mover.encode(
                    device,
                    &mut enc,
                    &lv.buf.buf,
                    moves.iter().filter(|m| m.k == k).cloned(),
                );
            }
            for (k, r) in clears {
                enc.clear_buffer(
                    &self.levels[k].buf.buf,
                    r.start as u64 * POINT_BYTES,
                    Some(r.len() as u64 * POINT_BYTES),
                );
            }
            queue.submit([enc.finish()]);
        }
        ink.clear_staged();
    }
}
