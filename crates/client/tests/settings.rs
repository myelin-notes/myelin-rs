use std::{cell::RefCell, rc::Rc};

use client::{prefs::Prefs, repository, settings, shell::EditorShell, sync};
use editor::{CanvasPattern, Editor};
use gpui::{AppContext as _, Entity};
use myelin_core::repository::RepositoryConfig;
use ui::{
    Theme,
    testing::{Harness, run},
};

fn open(path: std::path::PathBuf) -> (Harness, Rc<RefCell<Option<Entity<Editor>>>>) {
    let editor = Rc::new(RefCell::new(None));
    let slot = editor.clone();
    let ui = Harness::open(
        1440.,
        900.,
        move |cx| {
            let prefs = Prefs::open(path);
            sync::init(repository::load_config(&prefs), cx);
            cx.set_global(prefs);
            cx.set_reduce_motion(true);
        },
        move |window, cx| {
            let e = cx.new(|cx| Editor::new(window, cx));
            *slot.borrow_mut() = Some(e.clone());
            cx.new(|cx| EditorShell::new(e, window, cx))
        },
    );
    (ui, editor)
}

fn tmp(name: &str) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("myelin-settings-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("prefs.json")
}

fn settings_button_toggles_the_page() {
    let (mut ui, _) = open(tmp("toggle"));
    assert!(ui.find("settings-theme-dark").is_none());
    assert_eq!(ui.get("tab-bar-settings").selected, Some(false));
    ui.click("tab-bar-settings");
    assert_eq!(ui.get("tab-bar-settings").selected, Some(true));
    assert!(ui.find("settings-theme-dark").is_some());
    ui.click("tab-bar-settings");
    assert!(ui.find("settings-theme-dark").is_none());
}

fn choices_apply_and_persist() {
    let path = tmp("choices");
    let (mut ui, editor) = open(path.clone());
    ui.click("tab-bar-settings");

    ui.click("settings-theme-dark");
    assert!(ui.cx.update(|cx| Theme::get(cx).dark));
    assert_eq!(ui.get("settings-theme-dark").selected, Some(true));

    ui.click("settings-language-fr");
    assert_eq!(ui.cx.update(|cx| ui::i18n::locale(cx)), "fr");

    ui.click("settings-rail-input");
    ui.click("settings-pen-barrel");
    let editor = editor.borrow().clone().unwrap();
    assert!(ui.cx.update(|cx| editor.read(cx).pen_barrel_immediate(cx)));

    let saved = Prefs::open(path);
    assert_eq!(
        saved.get::<String>(settings::THEME).as_deref(),
        Some("dark")
    );
    assert_eq!(
        saved.get::<String>(settings::LANGUAGE).as_deref(),
        Some("fr")
    );
    assert_eq!(
        saved.get::<bool>(settings::PEN_BARREL_IMMEDIATE),
        Some(true)
    );
}

fn tab_walks_the_settings_controls() {
    let (mut ui, _) = open(tmp("tab"));
    ui.click("tab-bar-settings");
    assert_eq!(ui.focused(), None, "a pointer press leaves focus alone");
    ui.press("tab");
    assert_eq!(ui.focused().as_deref(), Some("settings-rail-appearance"));
    ui.press("tab");
    assert_eq!(ui.focused().as_deref(), Some("settings-rail-language"));
    ui.press("shift-tab");
    assert_eq!(ui.focused().as_deref(), Some("settings-rail-appearance"));
    ui.press("enter");
    assert_eq!(ui.focused().as_deref(), Some("settings-rail-appearance"));
}

fn space_and_enter_toggle_the_pen_switch() {
    let (mut ui, editor) = open(tmp("switch"));
    ui.click("tab-bar-settings");
    let on = |ui: &mut Harness| {
        ui.cx.update(|cx| {
            editor
                .borrow()
                .clone()
                .unwrap()
                .read(cx)
                .pen_barrel_immediate(cx)
        })
    };
    ui.focus("settings-pen-barrel");
    ui.press("space");
    assert!(on(&mut ui));
    ui.press("enter");
    assert!(!on(&mut ui));
}

fn clicking_the_pen_row_or_its_switch_toggles_it() {
    let (mut ui, editor) = open(tmp("row"));
    ui.click("tab-bar-settings");
    let on = |ui: &mut Harness| {
        ui.cx.update(|cx| {
            editor
                .borrow()
                .clone()
                .unwrap()
                .read(cx)
                .pen_barrel_immediate(cx)
        })
    };
    ui.click("settings-rail-input");
    let knob = ui
        .get("settings-pen-barrel")
        .bounds
        .expect("bounds")
        .center();
    ui.mouse_click(knob);
    assert!(on(&mut ui));
    ui.mouse_click(gpui::point(knob.x - gpui::px(200.), knob.y));
    assert!(!on(&mut ui));
}

fn arrows_move_the_theme_choice_and_wrap() {
    let (mut ui, _) = open(tmp("arrows"));
    ui.click("tab-bar-settings");
    let dark = |ui: &mut Harness| ui.cx.update(|cx| Theme::get(cx).dark);
    ui.focus("settings-theme-light");
    ui.press("right");
    assert_eq!(
        (ui.focused().as_deref(), dark(&mut ui)),
        (Some("settings-theme-dark"), true)
    );
    ui.press("right");
    ui.press("right");
    assert_eq!(
        ui.focused().as_deref(),
        Some("settings-theme-light"),
        "wraps"
    );
    assert_eq!(ui.get("settings-theme-light").selected, Some(true));
    ui.press("end");
    assert_eq!(ui.get("settings-theme-system").selected, Some(true));
    ui.press("tab");
    assert!(
        ui.focused()
            .is_some_and(|id| !id.starts_with("settings-theme-")),
        "the group is one tab stop"
    );
}

fn language_rows_follow_the_arrows() {
    let (mut ui, _) = open(tmp("language"));
    ui.click("tab-bar-settings");
    ui.focus("settings-language-en");
    ui.press("down");
    assert_eq!(ui.focused().as_deref(), Some("settings-language-es"));
    assert_eq!(ui.cx.update(|cx| ui::i18n::locale(cx)), "es");
}

fn kind_choice_persists_and_reaches_sync() {
    let path = tmp("kind");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, r#"{"repository-config": {"kind": "google-drive", "folderName": "Myelin", "folderId": "x", "credentialId": "default"}}"#).unwrap();
    let (mut ui, _) = open(path.clone());
    let config = |ui: &mut Harness| {
        ui.cx
            .update(|cx| sync::global(cx).read(cx).status().config.clone())
    };
    // Google Drive has no client here, and must not pass for the local library.
    assert_eq!(config(&mut ui), RepositoryConfig::Unsupported);

    ui.click("tab-bar-settings");
    ui.click("settings-rail-sync");
    assert_eq!(ui.get("settings-sync-kind-local").selected, Some(false));
    ui.click("settings-sync-kind-local");
    assert_eq!(config(&mut ui), RepositoryConfig::Local);
    assert_eq!(ui.get("settings-sync-kind-local").selected, Some(true));
    assert!(ui.find("settings-sync-sign-in").is_none());

    ui.click("settings-sync-kind-github");
    let github = RepositoryConfig::GitHub {
        owner: String::new(),
        repo: String::new(),
        branch: "main".into(),
        credential_id: "default".into(),
    };
    assert_eq!(config(&mut ui), github);
    assert_eq!(ui.get("settings-sync-kind-github").selected, Some(true));
    assert!(ui.find("settings-sync-sign-in").is_some());
    assert_eq!(
        Prefs::open(path.clone()).get::<RepositoryConfig>(repository::REPOSITORY_CONFIG),
        Some(github)
    );

    ui.click("settings-sync-kind-local");
    assert_eq!(config(&mut ui), RepositoryConfig::Local);
    assert_eq!(
        Prefs::open(path).get::<RepositoryConfig>(repository::REPOSITORY_CONFIG),
        Some(RepositoryConfig::Local)
    );
}

fn shell(ui: &mut Harness) -> Entity<EditorShell> {
    ui.cx
        .update_window(ui.window, |root, _, _| {
            root.downcast::<EditorShell>().unwrap()
        })
        .unwrap()
}

fn scroll(ui: &mut Harness) -> gpui::ScrollHandle {
    let shell = shell(ui);
    ui.cx
        .update(|cx| shell.read(cx).settings().read(cx).scroll().clone())
}

fn wheel(ui: &mut Harness, dy: f32) {
    let event = gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(700.), gpui::px(400.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(dy))),
        ..Default::default()
    };
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.dispatch_event(gpui::PlatformInput::ScrollWheel(event), cx)
        })
        .unwrap();
    ui.frame();
    ui.frame();
}

const PAN: &str = "settings-keybind-canvas:pan";

fn label(ui: &mut Harness, id: &str) -> String {
    ui.get(id).label.expect("label")
}

fn mouse_down(ui: &mut Harness, button: gpui::MouseButton, at: gpui::Point<gpui::Pixels>) {
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button,
                    position: at,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
        })
        .unwrap();
    ui.frame();
    ui.frame();
}

fn a_captured_key_is_bound_and_kept_until_reset() {
    let path = tmp("keybinds");
    let (mut ui, _) = open(path.clone());
    ui.cx.update(client::shell::bind_keys);
    ui.click("tab-bar-settings");
    ui.click("settings-rail-keybinds");
    let default = label(&mut ui, PAN);
    assert!(ui.get("settings-keybinds-reset").disabled);

    ui.click(PAN);
    let waiting = label(&mut ui, PAN);
    assert_ne!(waiting, default);
    ui.press("escape");
    assert_eq!(label(&mut ui, PAN), default);

    // Bound to closing the tab, and Enter would press the row again.
    for keys in ["secondary-w", "enter"] {
        ui.click(PAN);
        assert_eq!(label(&mut ui, PAN), waiting);
        ui.press(keys);
        let bound = label(&mut ui, PAN);
        assert!(bound != waiting && bound != default, "{bound}");
    }
    let saved = |path: &std::path::Path| {
        Prefs::open(path.to_owned()).get::<serde_json::Value>("keybindings")
    };
    assert_eq!(
        saved(&path),
        Some(serde_json::json!({"canvas:pan": {"key": "Enter"}}))
    );

    ui.click("settings-keybinds-reset");
    assert_eq!(label(&mut ui, PAN), default);
    assert_eq!(saved(&path), Some(serde_json::json!({})));
}

fn capture_takes_other_mouse_buttons_and_a_left_press_elsewhere_ends_it() {
    let (mut ui, _) = open(tmp("keybinds-mouse"));
    ui.click("tab-bar-settings");
    ui.click("settings-rail-keybinds");
    let away = ui.get("tab-bar-settings").bounds.unwrap().center();
    let default = label(&mut ui, PAN);

    ui.click(PAN);
    let on = ui.get(PAN).bounds.unwrap().center();
    let waiting = label(&mut ui, PAN);
    mouse_down(&mut ui, gpui::MouseButton::Left, on);
    assert_eq!(label(&mut ui, PAN), waiting);
    mouse_down(&mut ui, gpui::MouseButton::Left, away);
    assert_eq!(label(&mut ui, PAN), default);

    ui.click(PAN);
    mouse_down(&mut ui, gpui::MouseButton::Right, away);
    assert!(label(&mut ui, PAN).ends_with("Right Click"));

    let bold = "settings-keybind-editor:bold";
    let before = label(&mut ui, bold);
    ui.click(bold);
    mouse_down(&mut ui, gpui::MouseButton::Right, away);
    assert_eq!(label(&mut ui, bold), before);

    // Closed while waiting, it must not eat the canvas's next key.
    ui.click(PAN);
    ui.click("tab-bar-settings");
    ui.press("h");
    ui.click("tab-bar-settings");
    assert!(label(&mut ui, PAN).ends_with("Right Click"));
}

fn closing_settings_returns_focus_to_the_canvas() {
    let (mut ui, editor) = open(tmp("focus"));
    let editor = editor.borrow().clone().unwrap();
    let focused = |ui: &mut Harness| {
        ui.cx
            .update_window(ui.window, |_, window, cx| {
                editor.read(cx).is_focused(window, cx)
            })
            .unwrap()
    };
    assert!(focused(&mut ui));
    ui.click("tab-bar-settings");
    ui.cx
        .update_window(ui.window, |_, window, cx| window.blur(cx))
        .unwrap();
    ui.click("tab-bar-settings");
    assert!(focused(&mut ui));
}

fn rail_click_scrolls_and_highlights_the_target() {
    let (mut ui, _) = open(tmp("rail"));
    ui.click("tab-bar-settings");
    let scroll = scroll(&mut ui);
    assert_eq!(ui.get("settings-rail-appearance").selected, Some(true));

    ui.click("settings-rail-language");
    let b = scroll.bounds_for_item(2).unwrap();
    assert_eq!(scroll.offset().y, -(b.origin.y - scroll.bounds().origin.y));
    assert_eq!(ui.get("settings-rail-language").selected, Some(true));

    // The last section can't reach the top, but the click still marks it, until the user scrolls away.
    ui.click("settings-rail-about");
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    assert_eq!(ui.get("settings-rail-about").selected, Some(true));
    wheel(&mut ui, 600.);
    assert_eq!(ui.get("settings-rail-about").selected, Some(false));
}

fn scroll_without_a_wheel_event_moves_the_highlight() {
    let (mut ui, _) = open(tmp("spy"));
    ui.click("tab-bar-settings");
    let scroll = scroll(&mut ui);
    // gpui applies this during prepaint, after render has read the offset.
    scroll.scroll_to_top_of_item(2);
    let settings = shell(&mut ui).read_with(&ui.cx, |s, _| s.settings().clone());
    ui.cx.update(|cx| settings.update(cx, |_, cx| cx.notify()));
    ui.frame();
    assert_eq!(ui.get("settings-rail-language").selected, Some(true));
    assert_eq!(ui.get("settings-rail-appearance").selected, Some(false));
}

fn dragging_the_scrollbar_thumb_scrolls_and_moves_the_highlight() {
    let (mut ui, _) = open(tmp("drag"));
    ui.click("tab-bar-settings");
    let scroll = scroll(&mut ui);
    let bar = ui
        .get("settings-scrollbar")
        .bounds
        .expect("scrollbar has bounds");
    let at = |y| gpui::point(bar.center().x, bar.top() + gpui::px(y));
    let send = |ui: &mut Harness, e: gpui::PlatformInput| {
        ui.cx
            .update_window(ui.window, |_, window, cx| window.dispatch_event(e, cx))
            .unwrap();
        ui.frame();
        ui.frame();
    };
    let mods = gpui::Modifiers::default();
    let btn = gpui::MouseButton::Left;
    send(
        &mut ui,
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: btn,
            position: at(4.),
            modifiers: mods,
            click_count: 1,
            first_mouse: false,
        }),
    );
    for y in [20., 200., 5000.] {
        send(
            &mut ui,
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: at(y),
                pressed_button: Some(btn),
                modifiers: mods,
            }),
        );
    }
    send(
        &mut ui,
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: btn,
            position: at(5000.),
            modifiers: mods,
            click_count: 1,
        }),
    );
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    assert_eq!(ui.get("settings-rail-appearance").selected, Some(false));
    assert_eq!(
        ui.ids("settings-rail-")
            .into_iter()
            .filter(|id| ui.get(id).selected == Some(true))
            .count(),
        1
    );
    assert_eq!(ui.get("settings-scrollbar").value, Some(1.));
}

fn transcription_shows_the_bundled_model_active_and_undownloaded_ones_disabled() {
    let (mut ui, _) = open(tmp("transcription"));
    ui.click("tab-bar-settings");
    assert_eq!(ui.get("settings-transcription-base").selected, Some(true));
    assert!(!ui.get("settings-transcription-base").disabled);
    let small = ui.get("settings-transcription-small");
    assert_eq!((small.selected, small.disabled), (Some(false), true));
    assert!(ui.find("settings-transcription-small-download").is_some());
    ui.click("settings-transcription-small");
    assert_eq!(ui.get("settings-transcription-base").selected, Some(true));
}

fn transcription_arrows_select_the_next_ready_model() {
    // Debug builds count as pro, and readiness only checks the file exists.
    let file = platform_adapter::app_data_dir()
        .unwrap()
        .join("transcription-models/ggml-small-q5_1.bin");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"").unwrap();
    let (mut ui, _) = open(tmp("transcription-arrows"));
    ui.click("tab-bar-settings");
    ui.focus("settings-transcription-base");
    ui.press("down");
    std::fs::remove_file(&file).unwrap();
    assert_eq!(
        ui.focused().as_deref(),
        Some("settings-transcription-small")
    );
    assert_eq!(
        ui.cx
            .update(|cx| cx
                .global::<Prefs>()
                .get::<String>(client::models::TRANSCRIPTION_MODEL))
            .as_deref(),
        Some("small")
    );
}

const PIXEL: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\x0d\x49\x44\x41\x54\x78\x9c\x63\xe0\xe4\x60\xff\x0f\x00\x01\x4e\x01\x18\x29\x9f\x35\xc7\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";

fn canvas_style_defaults_are_device_prefs_that_the_canvas_inherits() {
    let path = tmp("canvas-style");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // A value from another version that this one cannot read is left alone.
    std::fs::write(&path, r#"{"canvas-pattern-color-mode":"gradient"}"#).unwrap();
    let appearance = |ui: &mut Harness, editor: &Entity<Editor>| {
        ui.cx.update(|cx| editor.read(cx).canvas_appearance(cx))
    };
    let (mut ui, slot) = open(path.clone());
    let editor = slot.borrow_mut().take().unwrap();
    assert_eq!(appearance(&mut ui, &editor).pattern, CanvasPattern::Dots);

    ui.click("tab-bar-settings");
    ui.click("settings-canvas-style-pattern-lines");
    ui.click("settings-canvas-style-background-custom");
    ui.click("settings-canvas-style-picker-apply");
    ui.click("settings-canvas-style-pattern-image");
    let file = path.with_file_name("tile.png");
    std::fs::write(&file, PIXEL).unwrap();
    ui.choose_paths(vec![file]);

    let saved = Prefs::open(path.clone());
    for (key, value) in [
        ("canvas-background", "image"),
        ("canvas-background-color-mode", "custom"),
        ("canvas-background-color", "#f7f9fb"),
        ("canvas-pattern-color-mode", "gradient"),
    ] {
        assert_eq!(saved.get::<String>(key).as_deref(), Some(value), "{key}");
    }
    let image: serde_json::Value = saved.get("canvas-background-image").unwrap();
    assert_eq!(
        (image["width"].as_f64(), image["height"].as_f64()),
        (Some(0.5), Some(0.5))
    );
    let drawn = appearance(&mut ui, &editor);
    assert_eq!(drawn.pattern, CanvasPattern::Image);
    assert_eq!(drawn.background, Some([0xf7, 0xf9, 0xfb]));
    assert!(drawn.tile.is_some());

    // A fresh start reads them back, and the canvas's own field wins over them.
    drop(editor);
    drop(ui);
    let (mut ui, slot) = open(path);
    let editor = slot.borrow_mut().take().unwrap();
    assert_eq!(appearance(&mut ui, &editor), drawn);
    ui.click("canvas-style");
    ui.click("canvas-style-pattern-grid");
    assert_eq!(appearance(&mut ui, &editor).pattern, CanvasPattern::Grid);
}

fn main() {
    // The sync worker opens its repository under the app data dir, which follows HOME.
    // SAFETY: nothing else is running yet.
    unsafe {
        std::env::set_var(
            "HOME",
            std::env::temp_dir().join(format!("myelin-settings-home-{}", std::process::id())),
        )
    };
    run(&[
        (
            "settings_button_toggles_the_page",
            settings_button_toggles_the_page,
        ),
        ("choices_apply_and_persist", choices_apply_and_persist),
        (
            "tab_walks_the_settings_controls",
            tab_walks_the_settings_controls,
        ),
        (
            "space_and_enter_toggle_the_pen_switch",
            space_and_enter_toggle_the_pen_switch,
        ),
        (
            "clicking_the_pen_row_or_its_switch_toggles_it",
            clicking_the_pen_row_or_its_switch_toggles_it,
        ),
        (
            "arrows_move_the_theme_choice_and_wrap",
            arrows_move_the_theme_choice_and_wrap,
        ),
        (
            "language_rows_follow_the_arrows",
            language_rows_follow_the_arrows,
        ),
        (
            "transcription_shows_the_bundled_model_active_and_undownloaded_ones_disabled",
            transcription_shows_the_bundled_model_active_and_undownloaded_ones_disabled,
        ),
        (
            "transcription_arrows_select_the_next_ready_model",
            transcription_arrows_select_the_next_ready_model,
        ),
        (
            "kind_choice_persists_and_reaches_sync",
            kind_choice_persists_and_reaches_sync,
        ),
        (
            "a_captured_key_is_bound_and_kept_until_reset",
            a_captured_key_is_bound_and_kept_until_reset,
        ),
        (
            "capture_takes_other_mouse_buttons_and_a_left_press_elsewhere_ends_it",
            capture_takes_other_mouse_buttons_and_a_left_press_elsewhere_ends_it,
        ),
        (
            "closing_settings_returns_focus_to_the_canvas",
            closing_settings_returns_focus_to_the_canvas,
        ),
        (
            "dragging_the_scrollbar_thumb_scrolls_and_moves_the_highlight",
            dragging_the_scrollbar_thumb_scrolls_and_moves_the_highlight,
        ),
        (
            "rail_click_scrolls_and_highlights_the_target",
            rail_click_scrolls_and_highlights_the_target,
        ),
        (
            "scroll_without_a_wheel_event_moves_the_highlight",
            scroll_without_a_wheel_event_moves_the_highlight,
        ),
        (
            "canvas_style_defaults_are_device_prefs_that_the_canvas_inherits",
            canvas_style_defaults_are_device_prefs_that_the_canvas_inherits,
        ),
    ]);
}
