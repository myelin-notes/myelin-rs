use gpui_wgpu::wgpu;
use myelin_core::{
    anchor::Slot,
    doc::LayerId,
    block::{Blobs, Block, BlockId},
};

use std::collections::HashMap;

use crate::{render::{Quad, target_color}, textures::TextureCache};

pub mod edit;
pub mod latex;
pub mod page;
pub mod pdf;
pub mod text;

pub struct RendererInit<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub format: wgpu::TextureFormat,
    /// A texture and a sampler.
    pub quad_layout: &'a wgpu::BindGroupLayout,
    pub text_system: std::sync::Arc<gpui::WindowTextSystem>,
}

/// A block with the drag override applied.
pub struct VisibleBlock<'a> {
    pub el: &'a Block,
    pub rect: [f32; 4],
}

const CARD_RADIUS: f32 = 16.0;
const SHEET_RADIUS: f32 = 3.0;
// The widest card shadow: 36 down plus three sigmas of its 72 blur.
const CARD_REACH: f32 = 120.0;

pub struct PrepareCtx<'a> {
    pub layer: LayerId,
    /// A run of consecutive visible, culled blocks of this module's kind, bottom first.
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
    /// Anchored elements per page, with their node indices resolved.
    pub slots: &'a HashMap<BlockId, Vec<Slot>>,
    pub flow: &'a page::flow::Flow,
    /// Appended in draw order, before the layer's ink.
    pub quads: &'a mut Vec<Quad>,
    pub(crate) colors: &'a [[f32; 4]; 9],
    pub dark: bool,
    pub srgb: bool,
    /// Target-space theme card colour, the fill of frames and their sheets.
    pub card: [f32; 4],
    pub editing: Option<BlockId>,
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

    fn tone(&self, rgb: [f32; 3], alpha: f32) -> [f32; 4] {
        target_color([rgb[0] / 255.0, rgb[1] / 255.0, rgb[2] / 255.0, alpha], self.srgb)
    }

    /// The card, with its shadows, filling a framed block's bounds `r`, unless it is offscreen.
    pub fn card(&mut self, r: [f32; 4]) {
        let ppu = self.px_per_unit();
        let (max_x, max_y) = (self.viewport_px[0] / ppu - self.offset[0], self.viewport_px[1] / ppu - self.offset[1]);
        if r[0] - CARD_REACH > max_x || r[1] - CARD_REACH > max_y || r[0] + r[2] + CARD_REACH < -self.offset[0] || r[1] + r[3] + CARD_REACH < -self.offset[1] {
            return;
        }
        let (shade, edge) = if self.dark { ([0.0; 3], [0.0; 3]) } else { ([25.0, 28.0, 30.0], [28.0, 39.0, 56.0]) };
        // Painted from the farthest layer in, as CSS stacks them.
        for (y, blur, spread, rgb, a) in [(36.0, 72.0, -24.0, shade, 0.22), (10.0, 20.0, -8.0, shade, 0.10), (1.0, 2.0, 0.0, shade, 0.06), (0.0, 0.0, 1.0, edge, 0.10)] {
            self.quads.push(Quad::shadow(r, CARD_RADIUS, [0.0, y], blur, spread, self.tone(rgb, a)));
        }
        self.quads.push(Quad::rounded(r, CARD_RADIUS, self.card));
    }

    /// A page sheet: card fill, soft shadow and a hairline border.
    pub fn sheet(&mut self, rect: [f32; 4]) {
        let shade = if self.dark { [0.0; 3] } else { [25.0, 28.0, 30.0] };
        let ghost = if self.dark { self.tone([255.0; 3], 0.05) } else { self.tone([195.0, 199.0, 202.0], 0.15) };
        self.quads.push(Quad::shadow(rect, SHEET_RADIUS, [0.0, 4.0], 24.0, 0.0, self.tone(shade, 0.08)));
        self.quads.push(Quad::rounded(rect, SHEET_RADIUS, self.card));
        self.quads.push(Quad::ring(rect, SHEET_RADIUS, 1.0, ghost));
    }
}
