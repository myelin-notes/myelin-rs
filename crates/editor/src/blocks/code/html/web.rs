use super::{Key, Layout, MAX_HEIGHT, MIN_HEIGHT, Msg, document};
use futures::channel::mpsc::UnboundedSender;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/src/blocks/code/html/output.js")]
extern "C" {
    fn create(page: &str, resize: &Closure<dyn Fn(f64)>) -> JsValue;
    fn place(frame: &JsValue, bounds: &[i32], zoom: f32, clip: i32, mask: &[i32]);
    fn hide(frame: &JsValue);
    fn destroy(frame: &JsValue);
}

pub(super) struct View {
    frame: JsValue,
    _resize: Closure<dyn Fn(f64)>,
}

impl View {
    pub(super) fn new(
        _: &gpui::Window,
        key: Key,
        html: &str,
        tx: UnboundedSender<(Key, Msg)>,
    ) -> Option<Self> {
        let resize = Closure::new(move |height: f64| {
            if height.is_finite() {
                tx.unbounded_send((
                    key,
                    Msg::Height((height as f32).clamp(MIN_HEIGHT, MAX_HEIGHT)),
                ))
                .ok();
            }
        });
        Some(Self {
            frame: create(&document(html), &resize),
            _resize: resize,
        })
    }
    pub(super) fn place(&self, layout: Layout<'_>) -> bool {
        place(
            &self.frame,
            &layout.bounds,
            layout.zoom,
            layout.clip,
            layout.mask.as_flattened(),
        );
        true
    }
    pub(super) fn hide(&self) {
        hide(&self.frame);
    }
}

impl Drop for View {
    fn drop(&mut self) {
        destroy(&self.frame);
    }
}
