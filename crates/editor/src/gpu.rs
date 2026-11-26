use gpui_wgpu::wgpu;
use crate::ink::{Ink, LEVELS};

const MIN_CAP: u64 = 4096;
const POINT_BYTES: u64 = 8;

struct LodBuffer {
    buf: wgpu::Buffer,
    cap: u64,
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

pub fn points_buffer(device: &wgpu::Device, cap: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ink-points"),
        size: cap * POINT_BYTES,
        usage: usage | wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    })
}

pub fn points_bind_group(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, buf: &wgpu::Buffer) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ink-points-bg"),
        layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
    })
}

const LEVEL_USAGE: wgpu::BufferUsages = wgpu::BufferUsages::COPY_DST.union(wgpu::BufferUsages::COPY_SRC);

pub struct GpuInk {
    layout: wgpu::BindGroupLayout,
    levels: [LodBuffer; LEVELS],
}

impl GpuInk {
    pub fn new(device: &wgpu::Device, layout: wgpu::BindGroupLayout) -> Self {
        let levels = std::array::from_fn(|_| {
            let buf = points_buffer(device, MIN_CAP, LEVEL_USAGE);
            let bind_group = points_bind_group(device, &layout, &buf);
            LodBuffer { buf, cap: MIN_CAP, len: 0, bind_group }
        });
        Self { layout, levels }
    }

    pub fn bind_group(&self, level: usize) -> &wgpu::BindGroup {
        &self.levels[level].bind_group
    }

    pub fn gpu_bytes(&self) -> u64 {
        self.levels.iter().map(|l| l.cap * POINT_BYTES).sum()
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
            if need > lv.cap {
                let cap = (lv.cap * 2).max(need);
                let buf = points_buffer(device, cap, LEVEL_USAGE);
                let mut enc = device.create_command_encoder(&Default::default());
                enc.copy_buffer_to_buffer(&lv.buf, 0, &buf, 0, lv.len as u64 * POINT_BYTES);
                queue.submit([enc.finish()]);
                lv.bind_group = points_bind_group(device, &self.layout, &buf);
                (lv.buf, lv.cap) = (buf, cap);
            }
            queue.write_buffer(&lv.buf, lv.len as u64 * POINT_BYTES, bytemuck::cast_slice(staged));
            lv.len += staged.len() as u32;
        }
        let clears = ink.take_clears();
        if !clears.is_empty() {
            let mut enc = device.create_command_encoder(&Default::default());
            for (k, r) in clears {
                enc.clear_buffer(&self.levels[k].buf, r.start as u64 * POINT_BYTES, Some(r.len() as u64 * POINT_BYTES));
            }
            queue.submit([enc.finish()]);
        }
        ink.clear_staged();
    }
}
