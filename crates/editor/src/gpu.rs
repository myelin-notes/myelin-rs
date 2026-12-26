use crate::ink::{Ink, LEVELS};
use gpui_wgpu::wgpu;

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
        &[],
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
    constants: &[(&str, f64)],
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
            compilation_options: wgpu::PipelineCompilationOptions {
                constants,
                ..Default::default()
            },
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
    high_water: u32,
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
                high_water: 0,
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

    pub fn sync(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, ink: &mut Ink) {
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
            // A compacted layer may reuse a longer GPU allocation.
            if lv.len < lv.high_water {
                queue.write_buffer(&lv.buf.buf, lv.len as u64 * POINT_BYTES, &[0; 16]);
            } else {
                lv.high_water = lv.len;
            }
        }
        // Reserve may have replaced the backing buffer. Patch its final copy.
        for (lv, patches) in self.levels.iter().zip(ink.take_patches()) {
            for (start, words) in patches {
                queue.write_buffer(
                    &lv.buf.buf,
                    start as u64 * POINT_BYTES,
                    bytemuck::cast_slice(&words),
                );
            }
        }
        let clears = ink.take_clears();
        if !clears.is_empty() {
            let mut enc = device.create_command_encoder(&Default::default());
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
