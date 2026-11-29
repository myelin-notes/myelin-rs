use gpui::{App, AppContext, Bounds, QuitMode, WindowBounds, WindowOptions, px, size};

mod dialogs;
mod library;
pub mod nav;
mod palette;
mod sample;
pub mod search;
mod settings;
pub mod shell;

#[cfg(all(feature = "automation", not(any(target_os = "ios", target_os = "android", target_family = "wasm"))))]
mod automation;
#[cfg(any(feature = "automation", target_os = "ios", target_os = "android"))]
mod frame_stats;

#[cfg(not(target_family = "wasm"))]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub fn run() -> gpui::ApplicationHandle {
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let app = gpui_platform::application();
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let app = mobl_adapter::application();

    app.with_assets(ui::Assets).with_quit_mode(QuitMode::LastWindowClosed).run(|cx: &mut App| {
        #[cfg(target_family = "wasm")]
        cx.text_system()
            .add_fonts(vec![std::borrow::Cow::Borrowed(*gpui_fonts::IBM_PLEX)])
            .expect("load bundled font");
        ui::init(cx);
        palette::bind(cx);
        let dark = std::env::var("MYELIN_THEME").is_ok_and(|t| t == "dark");
        let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
        let mut options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(320.), px(240.))),
            ..Default::default()
        };
        if cfg!(any(target_os = "macos", windows)) {
            options.titlebar = Some(gpui::TitlebarOptions {
                title: Some("Myelin".into()),
                appears_transparent: true,
                traffic_light_position: Some(gpui::point(px(14.), px(10.))),
            });
        }
        if let Some((Some(w), Some(h))) = std::env::var("MYELIN_SIZE").ok().and_then(|s| s.split_once('x').map(|(w, h)| (w.parse::<f32>().ok(), h.parse::<f32>().ok()))) {
            options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(None, size(px(w), px(h)), cx)));
        }
        let window: gpui::AnyWindowHandle = if std::env::var("MYELIN_SCREEN").is_ok_and(|s| s == "gallery") {
            let open = std::env::var("MYELIN_OPEN").ok();
            cx.open_window(options, |window, cx| cx.new(|cx| ui::gallery::Gallery::new(dark, open, window, cx))).unwrap().into()
        } else {
            if dark {
                ui::Theme::set(std::sync::Arc::new(ui::theme::dark()), cx);
            }
            nav::go(shell::screen_from_env(), cx);
            cx.open_window(options, |window, cx| cx.new(|cx| shell::Root::new(window, cx))).unwrap().into()
        };
        #[cfg(all(feature = "automation", not(any(target_os = "ios", target_os = "android", target_family = "wasm"))))]
        automation::start(window.into(), cx);
        #[cfg(all(debug_assertions, any(target_os = "ios", target_os = "android")))]
        frame_stats::log_every_5s(cx);
        let _ = window;
        cx.activate(true);
    })
}

#[cfg(any(target_os = "ios", target_os = "android"))]
mobl_adapter::main!(run);
