mod camera;
mod canvas;
mod ink;
mod render;
mod synth;

use gpui::{App, AppContext, Bounds, QuitMode, WindowBounds, WindowOptions, px, size};

/// Desktop `main` and the mobile shells (via `mobl_main`) both start here.
pub fn run() -> gpui::ApplicationHandle {
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let app = gpui_platform::application();
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let app = mobl_adapter::application();

    app.with_quit_mode(QuitMode::LastWindowClosed).run(|cx: &mut App| {
        #[cfg(target_family = "wasm")]
        cx.text_system()
            .add_fonts(vec![std::borrow::Cow::Borrowed(*gpui_fonts::IBM_PLEX)])
            .expect("load bundled font");
        let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(320.), px(240.))),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| canvas::CanvasView::new(window, cx)),
        )
        .unwrap();
        cx.activate(true);
    })
}

#[cfg(any(target_os = "ios", target_os = "android"))]
mobl_adapter::main!(run);
