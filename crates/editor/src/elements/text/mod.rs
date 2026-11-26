use std::{
    borrow::Cow,
    cell::Cell,
    rc::Rc,
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

use gpui::{
    AnyElement, ColorExt, rgb_to_hsla, Context, Font, InteractiveElement, FontId, GlyphId, GlyphRenderMode, Hsla, IntoElement, ParentElement, PreparedRasterStyle, Rgba, RasterizedGlyphFormat,
    RenderGlyphParams, SharedString, Styled, Subscription, TextRun, Window, WindowTextSystem, black, div, font, px, relative,
};
use gpui_elements::editable_text::{
    EditableTextState, StringStorage,
    actions::{DEFAULT_INPUT_CONTEXT, Escape, default_bindings},
    text_area,
};
use gpui_wgpu::wgpu;
use myelin_core::{
    canvas::Canvas,
    doc::LayerId,
    element::{ElementId, Kind},
};

use super::{Init, Prepare};
use crate::view::CanvasView;

pub mod atlas;
pub mod cache;

use atlas::{Atlas, Key, Slot, bucket, bucket_px, nearest};
use cache::Cache;

const ATLAS_SIZE: u32 = 2048;
const LINE_HEIGHT: f32 = 1.25;
const RASTER_BUDGET: u32 = 256;
const MAX_LAYOUTS: usize = 8192;
const FAMILY: &str = ".SystemUIFont";

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Inst {
    rect: [f32; 4],
    uv: [f32; 4],
    tint: [f32; 4],
}

struct Glyph {
    font: usize,
    id: u32,
    /// Baseline origin relative to the element's top-left, world units.
    pos: [f32; 2],
}

struct Layout {
    glyphs: Vec<Glyph>,
    height: f32,
}

#[derive(Default)]
struct LayerBuf {
    buf: Option<wgpu::Buffer>,
    cap: u64,
    count: u32,
    sig: Option<u64>,
    incomplete: bool,
}

pub struct TextLayer {
    pipeline: wgpu::RenderPipeline,
    atlas_bg: wgpu::BindGroup,
    texture: wgpu::Texture,
    atlas: Atlas,
    system: Arc<WindowTextSystem>,
    font: Font,
    layouts: Cache<Layout>,
    layers: HashMap<LayerId, LayerBuf>,
    scratch: Vec<Inst>,
    heights: Vec<(ElementId, f32)>,
    editing: Option<ElementId>,
    edit_sub: Option<Subscription>,
    pending: bool,
    keys_bound: bool,
    escaped: Rc<Cell<bool>>,
    palette: [[f32; 4]; 9],
    srgb: bool,
}

fn shape(system: &WindowTextSystem, font: &Font, text: &str, size: f32, w: f32) -> Layout {
    let line_height = size * LINE_HEIGHT;
    if text.is_empty() {
        return Layout { glyphs: Vec::new(), height: line_height };
    }
    let run = TextRun { len: text.len(), font: font.clone(), color: black(), background_color: None, underline: None, strikethrough: None, letter_spacing: None };
    let Ok(shaped) = system.shape_text(SharedString::from(text.to_owned()), px(size), &[run], Some(px(w.max(1.0))), None) else {
        return Layout { glyphs: Vec::new(), height: line_height };
    };
    let (ascent, descent) = (shaped.ascent().as_f32(), shaped.descent().as_f32());
    let top = (line_height - ascent - descent) / 2.0 + ascent;
    let mut glyphs = Vec::new();
    for (i, line) in shaped.visual_lines().iter().enumerate() {
        // shortcut: left-to-right alignment only; honour right-aligned and RTL lines when text alignment is exposed.
        let (x, base) = (line.offset.as_f32(), i as f32 * line_height + top);
        for frag in shaped.fragments_for_line(line) {
            glyphs.extend(frag.glyphs.iter().filter(|g| !g.is_emoji).map(|g| Glyph {
                font: frag.font_id.0,
                id: g.id.0,
                pos: [x + g.position.x.as_f32(), base + g.position.y.as_f32()],
            }));
        }
    }
    Layout { glyphs, height: shaped.line_count().max(1) as f32 * line_height }
}

fn rasterize(system: &WindowTextSystem, atlas: &mut Atlas, texture: &wgpu::Texture, queue: &wgpu::Queue, key: Key) -> (Slot, bool) {
    let params = RenderGlyphParams {
        font_id: FontId(key.0),
        glyph_id: GlyphId(key.1),
        font_size: px(bucket_px(key.2)),
        subpixel_variant: Default::default(),
        scale_factor: 1.0,
        raster_style: PreparedRasterStyle::independent(GlyphRenderMode::Grayscale),
    };
    let g = match system.rasterize_glyph(&params) {
        Ok(g) if g.format == RasterizedGlyphFormat::AlphaMask => g,
        _ => return atlas.insert(key, [0, 0], [0, 0]),
    };
    let (slot, reset) = atlas.insert(key, [g.bounds.origin.x.0, g.bounds.origin.y.0], [g.size.width.0 as u32, g.size.height.0 as u32]);
    if let Some([x, y, w, h]) = slot.rect {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All },
            &g.pixels,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w), rows_per_image: None },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
    }
    (slot, reset)
}

impl TextLayer {
    pub fn new(init: &Init) -> Self {
        let device = init.device;
        let size = ATLAS_SIZE.min(device.limits().max_texture_dimension_2d);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph-atlas"),
            size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glyph-atlas-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let atlas_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("glyph-atlas"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&texture.create_view(&Default::default())) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("glyph"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("text.wgsl"))),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("glyph"),
            bind_group_layouts: &[Some(init.globals_layout), Some(&layout)],
            immediate_size: 0,
        });
        const ATTRS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4];
        let premultiplied = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("glyph"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("glyph_vs"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: size_of::<Inst>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &ATTRS,
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("glyph_fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: init.format,
                    blend: Some(wgpu::BlendState { color: premultiplied, alpha: premultiplied }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            pipeline,
            atlas_bg,
            texture,
            atlas: Atlas::new(size),
            system: init.text_system.clone(),
            font: font(FAMILY),
            layouts: Cache::default(),
            layers: HashMap::new(),
            scratch: Vec::new(),
            heights: Vec::new(),
            editing: None,
            edit_sub: None,
            pending: false,
            keys_bound: false,
            escaped: Rc::new(Cell::new(false)),
            palette: [[0.0; 4]; 9],
            srgb: init.format.is_srgb(),
        }
    }

    pub fn prepare(&mut self, ctx: &mut Prepare) {
        self.palette = std::array::from_fn(|i| ctx.color(i as u32));
        let ppu = ctx.px_per_unit();
        let mut hasher = DefaultHasher::new();
        (ctx.elements_rev, self.atlas.generation, &self.editing).hash(&mut hasher);
        for it in ctx.elements {
            if let Kind::Text { size, color, .. } = &it.el.kind {
                (&it.el.id, it.rect.map(f32::to_bits), bucket(size * ppu), ctx.color(*color).map(f32::to_bits)).hash(&mut hasher);
            }
        }
        let sig = hasher.finish();
        let current = self.layers.entry(ctx.layer.clone()).or_default();
        if current.sig == Some(sig) && !current.incomplete {
            return;
        }

        self.scratch.clear();
        let mut budget = RASTER_BUDGET;
        let mut incomplete = false;
        let atlas_px = self.atlas.size() as f32;
        for it in ctx.elements {
            let Kind::Text { text, size, color } = &it.el.kind else { continue };
            let [x, y, w, _] = it.rect;
            let system = &self.system;
            let font = &self.font;
            let (layout, _) = self.layouts.get(&it.el.id, text, *size, w, || shape(system, font, text, *size, w));
            if (layout.height - it.rect[3]).abs() > 0.01 {
                self.heights.push((it.el.id.clone(), layout.height));
            }
            if self.editing.as_ref() == Some(&it.el.id) {
                continue;
            }
            let k = bucket(size * ppu);
            let tint = ctx.color(*color);
            for g in &layout.glyphs {
                let key = (g.font, g.id, k);
                let found = match self.atlas.get(&key) {
                    Some(slot) => Some((slot, k)),
                    None if budget > 0 => {
                        budget -= 1;
                        let (slot, reset) = rasterize(&self.system, &mut self.atlas, &self.texture, ctx.queue, key);
                        incomplete |= reset;
                        Some((slot, k))
                    }
                    None => {
                        incomplete = true;
                        nearest(k, |j| self.atlas.contains(&(g.font, g.id, j))).and_then(|j| self.atlas.get(&(g.font, g.id, j)).map(|s| (s, j)))
                    }
                };
                let Some((slot, used)) = found else { continue };
                let Some(r) = slot.rect else { continue };
                let s = bucket_px(used) / size;
                self.scratch.push(Inst {
                    rect: [x + g.pos[0] + slot.origin[0] as f32 / s, y + g.pos[1] + slot.origin[1] as f32 / s, r[2] as f32 / s, r[3] as f32 / s],
                    uv: [r[0] as f32 / atlas_px, r[1] as f32 / atlas_px, (r[0] + r[2]) as f32 / atlas_px, (r[1] + r[3]) as f32 / atlas_px],
                    tint,
                });
            }
        }

        let current = self.layers.get_mut(ctx.layer).unwrap();
        let n = self.scratch.len() as u64;
        if n == 0 {
            current.buf = None;
            current.cap = 0;
        } else {
            if n > current.cap {
                current.cap = n.next_power_of_two();
                current.buf = Some(ctx.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("glyphs"),
                    size: current.cap * size_of::<Inst>() as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            }
            ctx.queue.write_buffer(current.buf.as_ref().unwrap(), 0, bytemuck::cast_slice(&self.scratch));
        }
        current.count = n as u32;
        current.sig = Some(sig);
        current.incomplete = incomplete;
        self.pending |= incomplete;
        self.layouts.evict(MAX_LAYOUTS);
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, layer: &LayerId, globals: &wgpu::BindGroup) {
        let Some(LayerBuf { buf: Some(buf), count, .. }) = self.layers.get(layer) else { return };
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &self.atlas_bg, &[]);
        pass.set_vertex_buffer(0, buf.slice(..));
        pass.draw(0..4, 0..*count);
    }

    fn ink(&self, idx: u32) -> Hsla {
        let [r, g, b, a] = self.palette.get(idx as usize).copied().unwrap_or(self.palette[0]);
        let un = |c: f32| {
            let c = if a > 0.0 { c / a } else { 0.0 };
            if self.srgb { if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 } } else { c }
        };
        rgb_to_hsla(Rgba::new(un(r), un(g), un(b), a))
    }

    pub fn overlay(&mut self, canvas: &mut Canvas, window: &mut Window, cx: &mut Context<CanvasView>) -> Option<AnyElement> {
        for (id, h) in self.heights.drain(..) {
            let Some((_, el)) = canvas.doc.find_element(&id) else { continue };
            let mut rect = el.rect;
            if (rect[3] - h).abs() > 0.01 {
                rect[3] = h;
                canvas.doc.set_rect(&id, rect);
                cx.notify();
            }
        }
        if std::mem::take(&mut self.pending) {
            window.request_animation_frame();
        }

        let editing = canvas.editing.clone().filter(|id| matches!(canvas.doc.find_element(id), Some((_, e)) if matches!(e.kind, Kind::Text { .. })));
        if editing != self.editing {
            if let Some(old) = std::mem::replace(&mut self.editing, editing.clone()) {
                let empty = matches!(canvas.doc.find_element(&old), Some((_, e)) if matches!(&e.kind, Kind::Text { text, .. } if text.trim().is_empty()));
                if empty {
                    canvas.doc.remove_element(&old);
                }
            }
            self.edit_sub = None;
            cx.notify();
        }
        if self.escaped.take() {
            canvas.stop_editing();
            cx.notify();
            return None;
        }
        let id = editing?;
        let (_, el) = canvas.doc.find_element(&id)?;
        let Kind::Text { text, size, color } = el.kind.clone() else { return None };
        let rect = canvas.element_rect(el);

        if !self.keys_bound {
            cx.bind_keys(default_bindings().as_keybindings(Some(DEFAULT_INPUT_CONTEXT)));
            self.keys_bound = true;
        }
        let key = SharedString::from(format!("text-edit-{id}"));
        let initial = text.clone();
        let state = EditableTextState::use_keyed_init(key.clone(), window, cx, move |_, _| StringStorage::from(initial.as_str()));
        if self.edit_sub.is_none() {
            self.edit_sub = Some(cx.observe(&state, |_, _, cx| cx.notify()));
            state.update(cx, |s, cx| s.move_to(text.len(), cx));
            window.focus(&gpui::Focusable::focus_handle(state.read(cx), cx), cx);
        }
        let typed = state.read(cx).as_str();
        if typed != text {
            // shortcut: the box text is a plain last-writer-wins string; a yrs Text type would merge concurrent edits.
            canvas.doc.set_kind(&id, Kind::Text { text: typed.to_owned(), size, color });
        }

        let ink = self.ink(color);
        let escaped = self.escaped.clone();
        let (o, z) = (canvas.camera.offset, canvas.camera.zoom);
        Some(
            div()
                .absolute()
                .left(px((rect[0] + o[0]) * z))
                .top(px((rect[1] + o[1]) * z))
                .w(px(rect[2] * z))
                .capture_action(move |_: &Escape, window, _| {
                    escaped.set(true);
                    window.refresh();
                })
                .child(
                    text_area(key)
                        .state(state.downgrade())
                        .w_full()
                        .text_color(ink)
                        .text_size(px(size * z))
                        .line_height(relative(LINE_HEIGHT))
                        .whitespace_normal()
                        .caret_color(ink)
                        .selection_color(ink.opacity(0.3)),
                )
                .into_any_element(),
        )
    }
}
