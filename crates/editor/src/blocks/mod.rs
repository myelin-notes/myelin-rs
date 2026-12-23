use gpui_wgpu::wgpu;
use myelin_core::{
    anchor::Slot,
    block::{Blobs, Block, BlockId, BlockKind},
    doc::LayerId,
};

use std::collections::HashMap;

use crate::{
    render::{Quad, target_color},
    textures::TextureCache,
};

/// Corner radius of a paper-like block's frame (page sheets, audio cards).
pub const FRAME_RADIUS: f32 = 4.0;

pub mod audio;
pub mod code;
pub mod edit;
pub mod flag;
pub mod image;
pub mod latex;
pub mod page;
pub mod pdf;
pub mod shape;
pub mod text;
pub(crate) mod widget;

#[derive(Clone, Copy)]
pub struct Caps {
    /// Sits behind other content, so a tap or sweep on it is not a grab.
    pub backdrop: bool,
    /// Flows its own content, so it only changes width.
    pub text_like: bool,
    /// Selected through a tap-through-ink gesture like a stroke.
    pub ink_like: bool,
    /// The tool whose tap edits an existing block of this kind.
    pub tool: Option<crate::session::Tool>,
}

pub fn caps(kind: &BlockKind) -> Caps {
    use crate::session::Tool;
    let (backdrop, text_like, ink_like, tool) = match kind {
        BlockKind::Text { .. } => (false, true, false, Some(Tool::Text)),
        BlockKind::Latex { .. } => (false, false, false, Some(Tool::Latex)),
        BlockKind::Page(_) => (true, true, false, Some(Tool::Page)),
        BlockKind::Pdf { .. } => (true, false, false, None),
        BlockKind::Audio { .. } => (false, false, false, None),
        BlockKind::Shape { .. } => (false, false, true, None),
        BlockKind::CodeOutput { .. }
        | BlockKind::Widget { .. }
        | BlockKind::Image(_)
        | BlockKind::Flag { .. } => (false, false, false, None),
    };
    Caps {
        backdrop,
        text_like,
        ink_like,
        tool,
    }
}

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
    pub(crate) colors: &'a [[f32; 4]; 256],
    pub dark: bool,
    /// Target-space theme card colour (page paper) and soft text colour (body text).
    pub card: [f32; 4],
    pub soft: [f32; 4],
    pub editing: Option<BlockId>,
    /// Drawing a thumbnail: leave out what only the live view shows.
    pub(crate) still: bool,
}

impl PrepareCtx<'_> {
    /// Screen pixels per world unit.
    pub fn px_per_unit(&self) -> f32 {
        self.zoom * self.scale
    }

    /// Target-space premultiplied colour for a block colour index (0 = theme ink).
    pub fn color(&self, idx: u32) -> [f32; 4] {
        self.colors
            .get(idx as usize)
            .copied()
            .unwrap_or(self.colors[0])
    }

    /// The shadow and hairline edge shared by paper-like blocks; draw the fill after it.
    pub fn frame_shadow(&mut self, r: [f32; 4], srgb: bool) {
        let rgb = if self.dark {
            [0.0; 3]
        } else {
            [28.0, 39.0, 56.0]
        };
        // Farthest layer first, as CSS stacks them; the last is the edge hairline.
        for (y, blur, spread, a) in [
            (24.0, 48.0, -16.0, 0.22),
            (6.0, 14.0, -4.0, 0.12),
            (1.0, 2.0, 0.0, 0.10),
            (0.0, 0.0, 0.5, 0.14),
        ] {
            let c = target_color([rgb[0] / 255.0, rgb[1] / 255.0, rgb[2] / 255.0, a], srgb);
            self.quads
                .push(Quad::shadow(r, FRAME_RADIUS, [0.0, y], blur, spread, c));
        }
    }
}
