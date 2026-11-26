use gpui::{AnyElement, Context, Window};
use myelin_core::canvas::Canvas;

use super::{Init, Prepare};
use crate::{render::Quad, view::CanvasView};

pub struct LatexLayer;

impl LatexLayer {
    pub fn new(_init: &Init) -> Self {
        Self
    }

    pub fn prepare(&mut self, ctx: &mut Prepare) {
        let fill = ctx.color(0).map(|c| c * 0.1);
        ctx.quads.extend(ctx.elements.iter().map(|i| Quad::solid(i.rect, fill)));
    }

    pub fn overlay(&mut self, _canvas: &mut Canvas, _window: &mut Window, _cx: &mut Context<CanvasView>) -> Option<AnyElement> {
        None
    }
}
