#[cfg(not(target_family = "wasm"))]
pub mod dates;
#[cfg(not(target_family = "wasm"))]
pub mod flags;
#[cfg(not(target_family = "wasm"))]
pub mod home;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod keybinds;
#[cfg(not(target_family = "wasm"))]
pub mod models;
#[cfg(not(target_family = "wasm"))]
pub mod panes;
pub mod prefs;
#[cfg(not(target_family = "wasm"))]
pub mod repository;
pub mod settings;
pub mod shell;
#[cfg(not(target_family = "wasm"))]
pub mod sidebar;
#[cfg(not(target_family = "wasm"))]
pub mod store;
#[cfg(not(target_family = "wasm"))]
pub mod tab_strip;
#[cfg(not(target_family = "wasm"))]
pub mod tabs;
#[cfg(not(target_family = "wasm"))]
mod template_files;
#[cfg(not(target_family = "wasm"))]
pub mod templates;
#[cfg(not(target_family = "wasm"))]
pub mod thumbnails;
pub mod toolbar;
#[cfg(not(target_family = "wasm"))]
mod transcription;
#[cfg(not(target_family = "wasm"))]
pub mod workspace;
#[cfg(not(target_family = "wasm"))]
pub mod writer;

use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, QuitMode, TitlebarOptions, WindowBounds,
    WindowOptions, point, px, size,
};

#[cfg(not(target_family = "wasm"))]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

// The legacy app had no GitHub sync on the web either: it needs the OS credential store and a loopback or deep-link redirect.
#[cfg(not(target_family = "wasm"))]
pub mod sync;

pub fn run() -> gpui::ApplicationHandle {
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let app = gpui_platform::application();
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let app = platform_adapter::application();
    #[cfg(target_os = "android")]
    app.on_open_urls(sync::deep_link);

    let app = app
        .with_assets(ui::assets())
        .with_quit_mode(QuitMode::LastWindowClosed);
    #[cfg(not(target_family = "wasm"))]
    let app = app.with_http_client(sync::images());
    app.run(|cx: &mut App| {
        // The web platform resolves the default font to IBM Plex Sans, so it must stay registered there.
        #[cfg(target_family = "wasm")]
        cx.text_system()
            .add_fonts(vec![std::borrow::Cow::Borrowed(*gpui_fonts::IBM_PLEX)])
            .expect("load bundled font");
        cx.text_system()
            .add_fonts(ui::fonts())
            .expect("load bundled fonts");
        ui::Theme::install(cx);
        ui::i18n::init(cx);
        let mut prefs = prefs::Prefs::load();
        cx.set_global(editor::PeerId(prefs.peer_id()));
        #[cfg(not(target_family = "wasm"))]
        cx.set_global(editor::ImageFetcher(sync::fetch_image));
        if let Some(language) = prefs
            .get::<String>(settings::LANGUAGE)
            .filter(|l| !l.is_empty())
        {
            ui::i18n::set_locale(cx, &language);
        }
        #[cfg(not(target_family = "wasm"))]
        flags::follow(&sync::init(repository::load_config(&prefs), cx), cx);
        #[cfg(not(target_family = "wasm"))]
        models::apply(&prefs);
        cx.set_global(prefs::keybinds(&prefs));
        cx.set_global(prefs);
        #[cfg(not(any(target_family = "wasm", target_os = "ios", target_os = "android")))]
        cx.set_global(editor::Gate(|cx| {
            models::is_pro(cx.global::<prefs::Prefs>())
        }));
        editor::bind_text_input_keys(cx);
        #[cfg(not(target_family = "wasm"))]
        shell::bind_keys(cx);
        open_window(None, cx).unwrap();
        cx.activate(true);
    })
}

/// A new window, or one for a tab torn off `from`'s window: the window and the file.
pub fn open_window(from: Option<(AnyWindowHandle, &str)>, cx: &mut App) -> gpui::Result<()> {
    let source = from.and_then(|(source, _)| {
        source
            .update(cx, |_, window, cx| {
                (window.bounds().origin, window.display(cx).map(|d| d.id()))
            })
            .ok()
    });
    let bounds = match source {
        Some((at, _)) => Bounds::new(at + point(px(25.), px(25.)), size(px(1100.), px(700.))),
        None => Bounds::centered(None, size(px(1100.), px(720.)), cx),
    };
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id: source.and_then(|(_, display)| display),
            window_min_size: Some(size(px(320.), px(240.))),
            // The tab bar is the title bar: macOS overlays its traffic lights on it, Windows goes frameless.
            titlebar: Some(TitlebarOptions {
                title: None,
                appears_transparent: true,
                traffic_light_position: Some(point(px(12.), px(9.))),
            }),
            // Or macOS moves the window by whatever is drawn there, tabs included.
            app_owns_titlebar_drag: true,
            ..Default::default()
        },
        |window, cx| {
            let editor = cx.new(|cx| editor::Editor::new(window, cx));
            let pen_barrel = cx
                .global::<prefs::Prefs>()
                .get::<bool>(settings::PEN_BARREL_IMMEDIATE)
                .unwrap_or(false);
            editor.update(cx, |e, cx| e.set_pen_barrel_immediate(pen_barrel, cx));
            #[cfg(not(target_family = "wasm"))]
            sync::bind_swatches(&editor, cx);
            #[cfg(target_family = "wasm")]
            toolbar::bind_web_swatches(&editor, cx);
            toolbar::bind_text_style(&editor, cx);
            #[cfg(not(target_family = "wasm"))]
            let workspace = workspace::init(&editor, window, cx);
            editor.update(cx, |e, cx| e.focus(window, cx));
            let shell = cx.new(|cx| {
                // Fires now and on every activation; a live observer is not worth it.
                cx.observe_window_activation(window, |_, window, cx| {
                    cx.set_reduce_motion(platform_adapter::reduce_motion());
                    // Only one window follows the system's appearance, and it may have closed.
                    ui::theme::Theme::set_color_mode(
                        settings::color_mode(cx.global::<prefs::Prefs>()),
                        window,
                        cx,
                    );
                })
                .detach();
                #[cfg(not(target_family = "wasm"))]
                return shell::LibraryShell::new(workspace.clone(), window, cx);
                #[cfg(target_family = "wasm")]
                return shell::EditorShell::new(editor, window, cx);
            });
            #[cfg(not(target_family = "wasm"))]
            if let Some((_, id)) = from {
                workspace.update(cx, |w, cx| {
                    w.close_when_empty();
                    w.open_note(id, window, cx);
                });
            }
            shell
        },
    )?;
    Ok(())
}

#[cfg(any(target_os = "ios", target_os = "android"))]
platform_adapter::main!(run);
