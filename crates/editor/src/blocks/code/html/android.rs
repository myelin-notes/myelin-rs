use super::{Key, Layout, MAX_HEIGHT, MIN_HEIGHT, Msg, document};
use futures::channel::mpsc::UnboundedSender;
use platform_adapter::OutputView;

pub(super) struct View(OutputView);

impl View {
    pub(super) fn new(
        _: &gpui::Window,
        key: Key,
        html: &str,
        tx: UnboundedSender<(Key, Msg)>,
    ) -> Option<Self> {
        OutputView::new(&document(html), move |h| {
            tx.unbounded_send((key, Msg::Height((h as f32).clamp(MIN_HEIGHT, MAX_HEIGHT))))
                .ok();
        })
        .map(Self)
    }
    pub(super) fn hide(&self) {
        self.0.hide();
    }
    pub(super) fn place(&self, layout: Layout<'_>) -> bool {
        self.0.place(
            layout.bounds,
            layout.scale,
            layout.zoom,
            layout.clip,
            layout.mask,
        )
    }
}
