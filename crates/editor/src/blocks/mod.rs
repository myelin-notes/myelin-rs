use gpui_wgpu::wgpu;
use myelin_core::{
    doc::LayerId,
    block::{Blobs, Block},
};

use crate::{render::Quad, textures::TextureCache};

pub mod latex;
pub mod pdf;
pub mod text;

pub struct RendererInit<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub format: wgpu::TextureFormat,
    /// Group 0 of any pipeline that draws in world space (see `globals.wgsl`).
    pub globals_layout: &'a wgpu::BindGroupLayout,
    /// Group 1 of `quad_shader`: a texture and a sampler.
    pub quad_layout: &'a wgpu::BindGroupLayout,
    pub quad_shader: &'a wgpu::ShaderModule,
    pub text_system: std::sync::Arc<gpui::WindowTextSystem>,
}

/// A block with the drag override applied.
pub struct VisibleBlock<'a> {
    pub el: &'a Block,
    pub rect: [f32; 4],
}

pub struct PrepareCtx<'a> {
    pub layer: LayerId,
    /// This module's visible, culled blocks of the layer, bottom first.
    pub blocks: &'a [VisibleBlock<'a>],
    pub offset: [f32; 2],
    pub zoom: f32,
    pub scale: f32,
    pub viewport_px: [f32; 2],
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub textures: &'a mut TextureCache,
    pub blobs: &'a Blobs,
    /// `Document::blocks_rev`; unchanged means no block changed since the last frame.
    pub blocks_rev: u64,
    /// Appended in draw order, before the layer's glyphs and ink.
    pub quads: &'a mut Vec<Quad>,
    pub(crate) colors: &'a [[f32; 4]; 9],
}

impl PrepareCtx<'_> {
    /// Screen pixels per world unit.
    pub fn px_per_unit(&self) -> f32 {
        self.zoom * self.scale
    }

    /// Target-space premultiplied colour for a block colour index (0 = theme ink).
    pub fn color(&self, idx: u32) -> [f32; 4] {
        self.colors.get(idx as usize).copied().unwrap_or(self.colors[0])
    }
}
