use super::{PrepareCtx, page::widget};
use crate::render::Quad;
use myelin_core::block::BlockKind;

pub(crate) fn prepare(ctx: &mut PrepareCtx<'_>) {
    for block in ctx.blocks {
        let BlockKind::Image(image) = &block.el.kind else {
            continue;
        };
        let Some(uv) = image.crop_uv() else { continue };
        let key = widget::key("image", &image.blob, false);
        if let Some(bytes) = ctx.blobs.get(&image.blob) {
            ctx.textures
                .request(key, 0, move || widget::decode_raster(&bytes));
        }
        let quad = if let Some(entry) = ctx.textures.best(key, 0) {
            Quad {
                uv,
                ..Quad::textured(block.rect, entry.key, 1.0)
            }
        } else {
            Quad::rounded(block.rect, 3.0, ctx.soft.map(|v| v * 0.13))
        };
        ctx.quads.push(quad);
    }
}
