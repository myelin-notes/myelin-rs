use gpui::{AnyElement, Context, Window};
use gpui_wgpu::wgpu;
use myelin_core::{canvas::Canvas, doc::LayerId};

use super::{Init, Prepare};
use crate::{render::Quad, view::CanvasView};

pub struct TextLayer;

impl TextLayer {
    pub fn new(_init: &Init) -> Self {
        Self
    }

    pub fn prepare(&mut self, ctx: &mut Prepare) {
        let fill = ctx.color(0).map(|c| c * 0.1);
        ctx.quads.extend(ctx.elements.iter().map(|i| Quad::solid(i.rect, fill)));
    }

    pub fn draw(&self, _pass: &mut wgpu::RenderPass<'_>, _layer: &LayerId, _globals: &wgpu::BindGroup) {}

    pub fn overlay(&mut self, _canvas: &mut Canvas, _window: &mut Window, _cx: &mut Context<CanvasView>) -> Option<AnyElement> {
        None
    }
}
