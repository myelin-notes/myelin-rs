use std::{cell::RefCell, rc::Rc};

use client::{prefs::Prefs, repository, settings, sync, tab_bar::Shell};
use myelin_core::repository::RepositoryConfig;
use editor::Editor;
use gpui::{AppContext as _, Entity};
use ui::{Theme, testing::{Harness, run}};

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
    let dir = std::env::temp_dir().join(format!("myelin-settings-{}-{name}", std::process::id()));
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
    assert_eq!(saved.get::<String>(settings::THEME).as_deref(), Some("dark"));
    assert_eq!(saved.get::<String>(settings::LANGUAGE).as_deref(), Some("fr"));
    assert_eq!(saved.get::<bool>(settings::PEN_BARREL_IMMEDIATE), Some(true));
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
    let on = |ui: &mut Harness| ui.cx.update(|cx| editor.borrow().clone().unwrap().read(cx).pen_barrel_immediate(cx));
    ui.focus("settings-pen-barrel");
    ui.press("space");
    assert!(on(&mut ui));
    ui.press("enter");
    assert!(!on(&mut ui));
}

fn arrows_move_the_theme_choice_and_wrap() {
    let (mut ui, _) = open(tmp("arrows"));
    ui.click("tab-bar-settings");
    let dark = |ui: &mut Harness| ui.cx.update(|cx| Theme::get(cx).dark);
    ui.focus("settings-theme-light");
    ui.press("right");
    assert_eq!((ui.focused().as_deref(), dark(&mut ui)), (Some("settings-theme-dark"), true));
    ui.press("right");
    ui.press("right");
    assert_eq!(ui.focused().as_deref(), Some("settings-theme-light"), "wraps");
    assert_eq!(ui.get("settings-theme-light").selected, Some(true));
    ui.press("end");
    assert_eq!(ui.get("settings-theme-system").selected, Some(true));
    ui.press("tab");
    assert!(ui.focused().is_some_and(|id| !id.starts_with("settings-theme-")), "the group is one tab stop");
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
    let config = |ui: &mut Harness| ui.cx.update(|cx| sync::global(cx).read(cx).status().config.clone());
    assert_eq!(config(&mut ui), RepositoryConfig::Local);

    ui.click("tab-bar-settings");
    ui.click("settings-rail-sync");
    assert_eq!(ui.get("settings-sync-kind-local").selected, Some(true));
    assert!(ui.find("settings-sync-sign-in").is_none());

    ui.click("settings-sync-kind-github");
    let github = RepositoryConfig::GitHub { owner: String::new(), repo: String::new(), branch: "main".into(), credential_id: "default".into() };
    assert_eq!(config(&mut ui), github);
    assert_eq!(ui.get("settings-sync-kind-github").selected, Some(true));
    assert!(ui.find("settings-sync-sign-in").is_some());
    assert_eq!(Prefs::open(path.clone()).get::<RepositoryConfig>(repository::REPOSITORY_CONFIG), Some(github));

    ui.click("settings-sync-kind-local");
    assert_eq!(config(&mut ui), RepositoryConfig::Local);
    assert_eq!(Prefs::open(path).get::<RepositoryConfig>(repository::REPOSITORY_CONFIG), Some(RepositoryConfig::Local));
}

fn main() {
    // The sync worker opens its repository under the app data dir, which follows HOME.
    // SAFETY: nothing else is running yet.
    unsafe { std::env::set_var("HOME", std::env::temp_dir().join(format!("myelin-settings-home-{}", std::process::id()))) };
    run(&[
        ("settings_button_toggles_the_page", settings_button_toggles_the_page),
        ("choices_apply_and_persist", choices_apply_and_persist),
        ("tab_walks_the_settings_controls", tab_walks_the_settings_controls),
        ("space_and_enter_toggle_the_pen_switch", space_and_enter_toggle_the_pen_switch),
        ("arrows_move_the_theme_choice_and_wrap", arrows_move_the_theme_choice_and_wrap),
        ("language_rows_follow_the_arrows", language_rows_follow_the_arrows),
        ("kind_choice_persists_and_reaches_sync", kind_choice_persists_and_reaches_sync),
    ]);
}
