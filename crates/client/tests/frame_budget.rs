mod common;
use client::{nav::{self, Screen}, shell::Root};
use common::{Harness, percentile};
use gpui::{AppContext as _, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, Pixels, Point, point, px};

fn send(ui: &mut Harness, event: PlatformInput) {
    ui.cx.update_window(ui.window, |_, window, cx| window.dispatch_event(event, cx)).expect("window");
}

fn hover(ui: &mut Harness, position: Point<Pixels>, ms: &mut Vec<f64>) {
    send(ui, PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() }));
    ms.push(ui.frame().as_secs_f64() * 1e3);
}

fn main() {
    let mut ui = Harness::open_with(1180, 820, |cx| nav::go(Screen::Home, cx), |window, cx| cx.new(|cx| Root::new(window, cx)));
    ui.click("home.open-canvas");
    let mut ms = Vec::new();

    // A long pen stroke across the canvas.
    let at = |i: usize| point(px(720. + i as f32 * 0.7), px(450. + (i as f32 * 0.07).sin() * 160.));
    hover(&mut ui, at(0), &mut ms);
    send(&mut ui, PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at(0), modifiers: Modifiers::default(), click_count: 1, first_mouse: false }));
    ms.push(ui.frame().as_secs_f64() * 1e3);
    for i in 1..600 {
        send(&mut ui, PlatformInput::MouseMove(MouseMoveEvent { position: at(i), pressed_button: Some(MouseButton::Left), modifiers: Modifiers::default() }));
        ms.push(ui.frame().as_secs_f64() * 1e3);
    }
    send(&mut ui, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at(599), modifiers: Modifiers::default(), click_count: 1 }));
    ms.push(ui.frame().as_secs_f64() * 1e3);

    ui.screenshot("frame-budget-stroke", 1180, 820);

    // Hover over every button in the toolbar and sidebar.
    let centers: Vec<_> = ui.tree().into_iter().filter(|n| n.role == "Button").filter_map(|n| n.bounds).map(|b| b.center()).collect();
    assert!(centers.len() > 8, "expected toolbar and sidebar buttons, found {}", centers.len());
    for c in centers.iter().cycle().take(centers.len().max(120)) {
        hover(&mut ui, *c, &mut ms);
    }

    // Open and close a menu.
    for _ in 0..10 {
        ui.click("shell.sidebar.sort");
        ms.push(ui.frame().as_secs_f64() * 1e3);
        ui.cx.update_window(ui.window, |_, window, cx| window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx)).expect("window");
        ms.push(ui.frame().as_secs_f64() * 1e3);
    }

    ms.sort_by(f64::total_cmp);
    let (p95, max) = (percentile(&ms, 0.95), *ms.last().unwrap());
    println!("frame_budget: {} frames, p50 {:.2} ms p95 {p95:.2} ms max {max:.2} ms", ms.len(), percentile(&ms, 0.5));
    // ponytail: the 4 ms / 8 ms budget is a release-build target; debug builds only report.
    if !cfg!(debug_assertions) {
        assert!(p95 < 4.0 && max < 8.0, "frame budget exceeded: p95 {p95:.2} ms, max {max:.2} ms");
    }
}
