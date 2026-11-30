mod common;
use common::Harness;
use gpui::AppContext as _;

fn main() {
    let mut ui = Harness::open(1180, 820, |window, cx| cx.new(|cx| editor::CanvasScreen::new(window, cx)));
    for _ in 0..6 {
        ui.frame();
        ui.frame();
    }
    let pen = ui.find("canvas.toolbar.tool.pen");
    assert!(pen.is_some(), "pen button lost from the a11y tree");
    // Idle frames reuse the cached chrome; its nodes must survive and stay clickable.
    for _ in 0..4 {
        ui.frame();
    }
    ui.click("canvas.toolbar.tool.select");
    for _ in 0..4 {
        ui.frame();
    }
    ui.find("canvas.toolbar.tool.pen").expect("pen button lost after idle frames");
    ui.click("canvas.toolbar.tool.pen");
}
