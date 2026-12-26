use myelin_core::block::BlockKind;

use super::PrepareCtx;
use crate::render::Quad;

pub(crate) const MIN_SIZE: [f32; 2] = [160.0, 40.0];
const RADIUS: f32 = 10.0;
const STRIP: f32 = 16.0;

/// shortcut: a blank card, as Tauri's thumbnails show. A sandboxed runtime belongs here; the stored HTML is never parsed or run.
pub(crate) fn prepare(ctx: &mut PrepareCtx<'_>, srgb: bool) {
    for block in ctx.blocks {
        if !matches!(block.el.kind, BlockKind::Widget { .. }) {
            continue;
        }
        let [x, y, w, h] = block.rect;
        ctx.frame_shadow(block.rect, srgb);
        ctx.quads.push(Quad::rounded(block.rect, RADIUS, ctx.card));
        let line = 1.0_f32.min(h);
        ctx.quads.push(Quad::solid(
            [x, y + STRIP.min(h - line), w, line],
            ctx.soft.map(|v| v * 0.13),
        ));
    }
}
