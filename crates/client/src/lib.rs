mod tab_bar;

use gpui::{App, AppContext, Bounds, QuitMode, TitlebarOptions, WindowBounds, WindowOptions, point, px, size};

#[cfg(not(target_family = "wasm"))]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub fn run() -> gpui::ApplicationHandle {
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let app = gpui_platform::application();
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let app = platform_adapter::application();

    app.with_assets(ui::assets()).with_quit_mode(QuitMode::LastWindowClosed).run(|cx: &mut App| {
        // The web platform resolves the default font to IBM Plex Sans, so it must stay registered there.
        #[cfg(target_family = "wasm")]
        cx.text_system().add_fonts(vec![std::borrow::Cow::Borrowed(*gpui_fonts::IBM_PLEX)]).expect("load bundled font");
        cx.text_system().add_fonts(ui::fonts()).expect("load bundled fonts");
        ui::Theme::install(cx);
        ui::i18n::init(cx);
        editor::bind_text_input_keys(cx);
        let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(320.), px(240.))),
                // The tab bar is the title bar: macOS overlays its traffic lights on it, Windows goes frameless.
                titlebar: Some(TitlebarOptions { title: None, appears_transparent: true, traffic_light_position: Some(point(px(12.), px(9.))) }),
                ..Default::default()
            },
            |window, cx| {
                ui::theme::Theme::set_color_mode(ui::theme::ColorMode::System, window, cx);
                let editor = cx.new(|cx| {
                    // Fires now and on every activation; a live observer is not worth it.
                    cx.observe_window_activation(window, |_, _, cx| cx.set_reduce_motion(platform_adapter::reduce_motion())).detach();
                    editor::Editor::new(window, cx)
                });
                cx.new(|_| tab_bar::Shell { content: editor.into() })
            },
        )
        .unwrap();
        cx.activate(true);
    })
}

#[cfg(any(target_os = "ios", target_os = "android"))]
platform_adapter::main!(run);
