#![allow(dead_code)] // fields are consumed by the feature modules, still stubs

use gpui_wgpu::wgpu;
use myelin_core::{
    doc::LayerId,
    element::{Blobs, Element},
};

use crate::{render::Quad, textures::TextureCache};

pub mod latex;
pub mod pdf;
pub mod text;

pub struct LayerInit<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub format: wgpu::TextureFormat,
    /// Group 0 of any pipeline that draws in world space (see `quad.wgsl` for its layout).
    pub globals_layout: &'a wgpu::BindGroupLayout,
    pub text_system: std::sync::Arc<gpui::WindowTextSystem>,
}

/// An element with the drag override applied.
pub struct VisibleElement<'a> {
    pub el: &'a Element,
    pub rect: [f32; 4],
}

pub struct PrepareCtx<'a> {
    pub layer: &'a LayerId,
    /// This module's visible, culled elements of the layer, bottom first.
    pub elements: &'a [VisibleElement<'a>],
    pub offset: [f32; 2],
    pub zoom: f32,
    pub scale: f32,
    pub viewport_px: [f32; 2],
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub textures: &'a mut TextureCache,
    pub blobs: &'a Blobs,
    /// `Document::elements_rev`; unchanged means no element changed since the last frame.
    pub elements_rev: u64,
    /// Appended in draw order, before the layer's glyphs and ink.
    pub quads: &'a mut Vec<Quad>,
    pub(crate) colors: &'a [[f32; 4]; 9],
}

impl PrepareCtx<'_> {
    /// Screen pixels per world unit.
    pub fn px_per_unit(&self) -> f32 {
        self.zoom * self.scale
    }

    /// Target-space premultiplied colour for an element colour index (0 = theme ink).
    pub fn color(&self, idx: u32) -> [f32; 4] {
        self.colors.get(idx as usize).copied().unwrap_or(self.colors[0])
    }
}
