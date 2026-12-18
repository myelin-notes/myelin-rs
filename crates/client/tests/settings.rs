use std::{cell::RefCell, rc::Rc};

use client::{prefs::Prefs, repository, settings, sync, tab_bar::Shell};
use editor::Editor;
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
            cx.new(|cx| Shell::new(e, cx))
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
    assert_eq!(config(&mut ui), RepositoryConfig::Local);

    ui.click("tab-bar-settings");
    ui.click("settings-rail-sync");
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

fn shell(ui: &mut Harness) -> Entity<Shell> {
    ui.cx
        .update_window(ui.window, |root, _, _| root.downcast::<Shell>().unwrap())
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
    ]);
}
