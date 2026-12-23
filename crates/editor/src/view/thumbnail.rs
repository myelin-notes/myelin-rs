#[cfg(not(target_family = "wasm"))]
use std::{sync::mpsc, time::Duration};

use gpui::{App, DevicePixels, Task, Window};
use gpui_wgpu::{WgpuContextHandle, WgpuRenderTarget, wgpu};
use myelin_core::camera::Camera;
use ui::Theme;

use super::{CanvasView, Editor, NoteView, covered, gpu_state};
use crate::{render::Renderer, textures::Raster};

pub const MAX_SIDE: f32 = 600.0;
const ASPECT: f32 = 16.0 / 10.0;

/// The GPU the canvas draws with: the window's, or a bare device in tests.
#[derive(Clone)]
pub(super) struct Context {
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: wgpu::TextureFormat,
    pub window: Option<WgpuContextHandle>,
}

impl Context {
    pub fn new(window: WgpuContextHandle) -> Self {
        Self {
            device: window.device().clone(),
            queue: window.queue().clone(),
            format: window.texture_format(),
            window: Some(window),
        }
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub fn texture_format(&self) -> wgpu::TextureFormat {
        self.format
    }
}

pub(super) enum Target {
    Window(WgpuRenderTarget),
    Offscreen(Offscreen),
}

pub(super) struct Offscreen {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: [u32; 2],
}

impl Offscreen {
    fn new(ctx: &Context, size: [u32; 2]) -> Self {
        let size = size.map(|v| v.max(1));
        let texture = ctx.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("canvas-offscreen"),
            size: extent(size),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: ctx.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        Self {
            texture,
            view,
            size,
        }
    }
}

impl Target {
    pub fn view(&self) -> &wgpu::TextureView {
        match self {
            Self::Window(t) => t.view(),
            Self::Offscreen(t) => &t.view,
        }
    }

    pub fn size(&self) -> [u32; 2] {
        match self {
            Self::Window(t) => [t.size().width.0 as u32, t.size().height.0 as u32],
            Self::Offscreen(t) => t.size,
        }
    }

    pub fn resize(&mut self, ctx: &Context, to: gpui::Size<DevicePixels>) {
        let px = [to.width.0.max(1) as u32, to.height.0.max(1) as u32];
        match self {
            Self::Window(t) => {
                if let Some(window) = &ctx.window {
                    t.resize(window, to);
                }
            }
            Self::Offscreen(t) if t.size != px => *t = Offscreen::new(ctx, px),
            Self::Offscreen(_) => {}
        }
    }
}

fn extent([width, height]: [u32; 2]) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

/// The camera and pixel size of a thumbnail.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Framing {
    pub offset: [f32; 2],
    pub zoom: f32,
    pub size: [u32; 2],
}

/// The legacy app's crop: the visible world rect, its short side grown about the centre to 16:10, never enlarged past one
/// pixel per world unit.
pub fn framing(offset: [f32; 2], zoom: f32, viewport: [f32; 2]) -> Option<Framing> {
    let [w, h] = viewport.map(|v| v / zoom);
    if !(w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite()) {
        return None;
    }
    let [cw, ch] = if w / h < ASPECT {
        [h * ASPECT, h]
    } else {
        [w, w / ASPECT]
    };
    let scale = (MAX_SIDE / cw.max(ch)).min(1.0);
    Some(Framing {
        offset: [offset[0] + (cw - w) / 2.0, offset[1] + (ch - h) / 2.0],
        zoom: scale,
        size: [cw, ch].map(|v| (v * scale).round().max(1.0) as u32),
    })
}

/// `framing` of what shows to the right of a panel covering `left` px.
pub fn visible_framing(
    offset: [f32; 2],
    zoom: f32,
    viewport: [f32; 2],
    left: f32,
) -> Option<Framing> {
    framing(
        [offset[0] - left / zoom, offset[1]],
        zoom,
        [viewport[0] - left, viewport[1]],
    )
}

/// Bytes per row of a texture-to-buffer copy, which wgpu pads.
pub fn padded_row(width: u32) -> u32 {
    (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

/// Tightly packed RGBA from a copied buffer.
pub fn unpad(data: &[u8], width: u32, bgra: bool) -> Vec<u8> {
    let mut rgba: Vec<u8> = data
        .chunks(padded_row(width) as usize)
        .flat_map(|row| &row[..width as usize * 4])
        .copied()
        .collect();
    if bgra {
        rgba.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|p| p.swap(0, 2));
    }
    rgba
}

/// What `render_gpu` draws instead of the window: no gesture previews or editing state, and no on-screen cache upkeep.
pub(super) struct Still {
    pub camera: Camera,
    pub size: [u32; 2],
    pub view: wgpu::TextureView,
}

#[cfg(not(target_family = "wasm"))]
pub struct Shot {
    /// Read back off the UI thread; `None` if the GPU never answered.
    pub pixels: Task<Option<Raster>>,
    /// Some picture or glyph wasn't ready; a later shot may show more.
    pub incomplete: bool,
}

// wgpu's handles can't leave the thread on the web, which has no library to show these in.
#[cfg(not(target_family = "wasm"))]
impl NoteView {
    /// Draws the current view at thumbnail size. `None` without a GPU or before the first frame. When `leaving`, nothing
    /// is queued for a later shot.
    pub fn thumbnail(&self, leaving: bool, cx: &mut App) -> Option<Shot> {
        self.0.update(cx, |c, cx| c.thumbnail(leaving, cx))
    }

    /// Whether a pointer gesture is in progress, which a thumbnail would catch half done.
    pub fn gesturing(&self, cx: &App) -> bool {
        self.0.read(cx).session.gesturing()
    }
}

#[cfg(not(target_family = "wasm"))]
impl CanvasView {
    fn thumbnail(&mut self, leaving: bool, cx: &App) -> Option<Shot> {
        let camera = &self.session.camera;
        let framing = visible_framing(camera.offset, camera.zoom, self.viewport?, covered(cx))?;
        let gpu = self.gpu.as_mut()?;
        if gpu.ctx.window.as_ref().is_some_and(|w| w.device_lost()) {
            return None;
        }
        let ctx = gpu.ctx.clone();
        let target = Offscreen::new(&ctx, framing.size);
        let mut camera = Camera::default();
        (camera.offset, camera.zoom) = (framing.offset, framing.zoom);
        let still = Still {
            camera,
            size: target.size,
            view: target.view.clone(),
        };
        let text = gpu.text.set_aside();
        let page = gpu.page.set_aside();
        gpu.textures.take_missing();
        let drag = std::mem::take(&mut self.drag);
        let size = target.size.map(|v| v as f32);
        self.render_gpu(size, 1.0, Some(&still), &Theme::get(cx), cx);
        self.drag = drag;
        let gpu = self.gpu.as_mut()?;
        let glyphs = gpu.text.restore(text) | gpu.page.restore(page);
        let incomplete = gpu.textures.take_missing() | glyphs;
        if incomplete && !leaving {
            // Starts what the shot asked for; entries the last frame used are safe from eviction.
            gpu.textures.end_frame();
        }

        let [width, height] = target.size;
        let row = padded_row(width);
        let buffer = ctx.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("thumbnail-readback"),
            size: u64::from(row * height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = ctx.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            extent(target.size),
        );
        ctx.queue.submit([encoder.finish()]);
        let (mapped, answer) = mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = mapped.send(r.is_ok());
        });
        let bgra = matches!(
            ctx.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        let (device, executor) = (ctx.device, self.executor.clone());
        let pixels = self.executor.spawn(async move {
            // Polled, never waited on: a lost device must not pin a thread.
            for _ in 0..1000 {
                let _ = device.poll(wgpu::PollType::Poll);
                match answer.try_recv() {
                    Ok(true) => {
                        let data = buffer.slice(..).get_mapped_range();
                        return Some(Raster {
                            width,
                            height,
                            rgba: unpad(&data, width, bgra),
                        });
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        executor.timer(Duration::from_millis(5)).await;
                    }
                    _ => break,
                }
            }
            None
        });
        Some(Shot { pixels, incomplete })
    }
}

#[cfg(not(target_family = "wasm"))]
impl Editor {
    /// Draws the canvas with a device of its own in a window that has no GPU, for tests of the offscreen paths.
    /// `false` when there is no adapter.
    pub fn use_test_gpu(&self, window: &Window, cx: &mut App) -> bool {
        let Some((device, queue)) = gpui::block_on(async {
            let instance =
                wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
            let adapter = instance.request_adapter(&Default::default()).await.ok()?;
            adapter.request_device(&Default::default()).await.ok()
        }) else {
            return false;
        };
        let ctx = Context {
            device,
            queue,
            format: wgpu::TextureFormat::Bgra8Unorm,
            window: None,
        };
        let to = super::target_size(window);
        let target = Target::Offscreen(Offscreen::new(
            &ctx,
            [to.width.0 as u32, to.height.0 as u32],
        ));
        let renderer = Renderer::new(&ctx.device, &ctx.queue, ctx.format);
        self.view().0.update(cx, |c, cx| {
            c.gpu = Some(gpu_state(
                ctx,
                renderer,
                target,
                window,
                c.executor.clone(),
                c.wake.clone(),
            ));
            cx.notify();
        });
        true
    }
}
