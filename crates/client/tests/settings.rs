use std::{cell::RefCell, rc::Rc};

use client::{prefs::Prefs, settings, tab_bar::Shell};
use editor::Editor;
use gpui::{AppContext as _, Entity};
use ui::{Theme, testing::{Harness, run}};

fn open(path: std::path::PathBuf) -> (Harness, Rc<RefCell<Option<Entity<Editor>>>>) {
    let editor = Rc::new(RefCell::new(None));
    let slot = editor.clone();
    let ui = Harness::open(
        1440.,
        900.,
        move |cx| cx.set_global(Prefs::open(path)),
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

fn main() {
    run(&[("settings_button_toggles_the_page", settings_button_toggles_the_page), ("choices_apply_and_persist", choices_apply_and_persist)]);
}
