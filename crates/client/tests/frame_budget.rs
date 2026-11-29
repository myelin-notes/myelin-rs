mod common;
use common::{Harness, percentile};
use gpui::AppContext as _;

fn main() {
    let mut ui = Harness::open(1180, 820, |window, cx| cx.new(|cx| editor::CanvasView::new(window, cx)));
    let mut ms = Vec::new();
    ui.click("canvas.toolbar.tool.select");
    for _ in 0..240 {
        ms.push(ui.frame().as_secs_f64() * 1e3);
    }
    ms.sort_by(f64::total_cmp);
    let (p95, max) = (percentile(&ms, 0.95), *ms.last().unwrap());
    println!("frame_budget: p50 {:.2} ms p95 {p95:.2} ms max {max:.2} ms", percentile(&ms, 0.5));
    // ponytail: the 4 ms / 8 ms budget is a release-build target; debug builds are only reported. Extend the script (drawing, menus open) as screens land.
    if !cfg!(debug_assertions) {
        assert!(p95 < 4.0 && max < 8.0, "frame budget exceeded: p95 {p95:.2} ms, max {max:.2} ms");
    }
}
