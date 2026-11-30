mod common;
use common::{Harness, SIZES};
use gpui::AppContext as _;

fn main() {
    for (w, h) in SIZES {
        let mut ui = Harness::open(w, h, |window, cx| cx.new(|cx| editor::CanvasScreen::new(window, cx)));
        let button = ui.find("canvas.toolbar.tool.pen").expect("pen tool in the a11y tree");
        assert!(button.bounds.expect("bounds").size.width > gpui::px(0.));
        ui.click("canvas.toolbar.tool.select");
        let shot = ui.screenshot("canvas", w, h);
        assert!(std::fs::metadata(shot).unwrap().len() > 0);
    }
}

