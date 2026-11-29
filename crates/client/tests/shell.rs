mod common;
use common::{Harness, SIZES};
use client::{nav::{self, Screen}, shell::Root};
use gpui::{AppContext as _, HeadlessAppContext, px, size};
use std::sync::Arc;

fn open(w: u32, h: u32, screen: Screen, dark: bool) -> Harness {
    let text_system = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(ui::Assets), gpui_platform::current_headless_renderer);
    cx.update(|cx| {
        ui::init(cx);
        ui::Theme::set(Arc::new(if dark { ui::theme::dark() } else { ui::theme::light() }), cx);
        nav::go(screen, cx);
    });
    let window = cx.open_window(size(px(w as f32), px(h as f32)), |window, cx| cx.new(|cx| Root::new(window, cx))).expect("window").into();
    cx.update_window(window, |_, window, _| window.set_a11y_forced(true)).expect("window");
    let mut ui = Harness { cx, window };
    ui.frame();
    ui.frame();
    ui
}

fn main() {
    for dark in [false, true] {
        let theme = if dark { "dark" } else { "light" };
        for (w, h) in SIZES {
            let mut ui = open(w, h, Screen::Home, dark);
            ui.find("home.open-canvas").expect("home button");
            ui.screenshot(&format!("shell-home-{theme}"), w, h);
            if w < 768 {
                ui.click("shell.tabbar.sidebar");
                ui.frame();
                std::thread::sleep(std::time::Duration::from_millis(300));
                ui.frame();
                ui.find("shell.sidebar.sort").expect("drawer sidebar");
                ui.screenshot(&format!("shell-drawer-{theme}"), w, h);
            } else {
                ui.find("shell.sidebar.sort").expect("sidebar column");
                ui.find("shell.sidebar.resize").expect("resize handle");
                ui.click("f.calc");
                ui.click("shell.sidebar.tags.toggle");
                ui.screenshot(&format!("shell-sidebar-{theme}"), w, h);
                ui.click("shell.tabbar.sidebar");
                assert!(ui.find("shell.sidebar.sort").is_none(), "collapse hides the sidebar");
            }
            if !dark && w == 1440 {
                ui.click("home.open-canvas");
                assert!(ui.find("home.open-canvas").is_none(), "home button navigates to the canvas");
                ui.screenshot("shell-canvas-light", w, h);
            }
            ui.click("shell.tabbar.settings");
            ui.screenshot(&format!("shell-settings-{theme}"), w, h);
        }
    }
}
