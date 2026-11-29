mod common;
use common::{Harness, SIZES};
use gpui::AppContext as _;

fn main() {
    for (w, h) in SIZES {
        let mut ui = Harness::open(w, h, |window, cx| cx.new(|cx| editor::CanvasView::new(window, cx)));
        let button = ui.find("canvas.debug.add-layer").expect("add-layer in the a11y tree");
        let bounds = button.bounds.expect("bounds");
        assert!(bounds.size.width > gpui::px(0.));
        let before = ui.cx.capture_screenshot(ui.window).expect("screenshot");
        ui.click("canvas.debug.add-layer");
        let after = ui.cx.capture_screenshot(ui.window).expect("screenshot");
        assert_ne!(before.as_raw(), after.as_raw(), "{w}x{h}: clicking + Layer changed nothing");
        let shot = ui.screenshot("canvas", w, h);
        assert!(std::fs::metadata(shot).unwrap().len() > 0);
    }
}

