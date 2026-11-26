use gpui::{Context, Window};

use super::{Init, Prepare};
use crate::view::CanvasView;

pub struct PdfLayer;

impl PdfLayer {
    pub fn new(_init: &Init) -> Self {
        Self
    }

    pub fn prepare(&mut self, _ctx: &mut Prepare) {}

    /// Prompts for a PDF and adds it to the active layer; may complete asynchronously through `cx`.
    pub fn import(&mut self, _window: &mut Window, _cx: &mut Context<CanvasView>) {}
}
