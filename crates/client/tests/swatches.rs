//! Saved swatches between the toolbar and where the app keeps them.
#![cfg(not(target_family = "wasm"))]

use std::path::{Path, PathBuf};

use client::{prefs::Prefs, sync, toolbar};
use editor::{Editor, SwatchStore, TextStore};
use gpui::{App, AppContext as _, Entity};
use myelin_core::repository::{FsStorage, Repository, RepositoryConfig, SettingKind};
use serde_json::{Value, json};
use ui::testing::{Harness, run};

/// A fresh home, so the app's data directory is this test's own.
fn home(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("myelin-swatches-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: cases run one at a time on the main thread, before the platform starts any.
    unsafe { std::env::set_var("HOME", &dir) };
    dir.join("prefs.json")
}

fn repository(config: &RepositoryConfig) -> Repository<FsStorage> {
    let root = platform_adapter::app_data_dir().expect("a data directory");
    Repository::open(FsStorage(root.join(config.storage_dir()))).expect("repository")
}

fn colors(config: &RepositoryConfig) -> Value {
    repository(config).settings().colors.clone()
}

fn open(prefs: &Path) -> (Harness, Entity<Editor>) {
    let (path, mut editor) = (prefs.to_owned(), None);
    let ui = Harness::open(
        900.,
        700.,
        move |cx| cx.set_global(Prefs::open(path)),
        |window, cx| {
            let e = cx.new(|cx| Editor::new(window, cx));
            editor = Some(e.clone());
            e
        },
    );
    (ui, editor.unwrap())
}

/// What the canvas does when the user saves a pen colour.
fn add(editor: &Entity<Editor>, rgb: [u8; 3], cx: &mut App) {
    let saved = editor.update(cx, |e, cx| {
        e.edit_canvas(cx, |_, s| {
            s.swatches.add(editor::palette::SwatchTool::Pen, rgb);
            s.swatches.0.clone()
        })
    });
    (cx.global::<SwatchStore>().0)(&saved, cx);
}

fn shown(ui: &mut Harness, editor: &Entity<Editor>) -> Value {
    ui.cx.run_until_parked();
    ui.cx
        .update(|cx| editor.update(cx, |e, cx| e.edit_canvas(cx, |_, s| s.swatches.0.clone())))
}

fn a_swatch_added_before_the_repository_opens_is_kept() {
    let prefs = home("early");
    let local = RepositoryConfig::Local;
    let stored = json!({ "pen": ["#111111"], "text": [], "other": ["kept"] });
    repository(&local)
        .set_setting(SettingKind::Colors, stored)
        .unwrap();
    let (mut ui, editor) = open(&prefs);
    ui.cx.update(|cx| {
        sync::init(local.clone(), cx);
        sync::bind_swatches(&editor, cx);
        add(&editor, [0x22; 3], cx);
    });
    let now = shown(&mut ui, &editor);
    assert_eq!(now["pen"], json!(["#111111", "#222222"]));
    assert_eq!(now["other"], json!(["kept"]));
    assert_eq!(colors(&local), now);

    // Once open, a change is saved as it is.
    ui.cx.update(|cx| add(&editor, [0x33; 3], cx));
    let now = shown(&mut ui, &editor);
    assert_eq!(now["pen"], json!(["#111111", "#222222", "#333333"]));
    assert_eq!(colors(&local), now);

    // While another repository opens, the toolbar still shows this one's: only the new colour crosses.
    let other = RepositoryConfig::GitHub {
        owner: "o".into(),
        repo: "r".into(),
        branch: "main".into(),
        credential_id: String::new(),
    };
    ui.cx.update(|cx| {
        sync::global(cx).update(cx, |s, cx| s.set_config(other.clone(), cx));
        add(&editor, [0x44; 3], cx);
    });
    let after = shown(&mut ui, &editor);
    assert_eq!(after["pen"], json!(["#444444"]));
    assert_eq!(colors(&other)["pen"], after["pen"]);
    assert_eq!(colors(&local), now);
}

fn web_swatches_and_the_text_colour_come_back_from_preferences() {
    let prefs = home("web");
    let (mut ui, editor) = open(&prefs);
    ui.cx.update(|cx| {
        toolbar::bind_web_swatches(&editor, cx);
        toolbar::bind_text_style(&editor, cx);
        add(&editor, [1, 2, 3], cx);
        let style = json!({ "color": "#0a0b0c", "fontSize": 30, "fontFamily": "Lora" });
        (cx.global::<TextStore>().0)(&style, cx);
    });
    let (mut ui, editor) = open(&prefs);
    ui.cx.update(|cx| {
        toolbar::bind_web_swatches(&editor, cx);
        toolbar::bind_text_style(&editor, cx);
    });
    assert_eq!(shown(&mut ui, &editor)["pen"], json!(["#010203"]));
    let style = ui
        .cx
        .update(|cx| editor.update(cx, |e, cx| e.edit_canvas(cx, |_, s| s.text_style.clone())));
    assert_eq!((style.color, style.size), (Some([10, 11, 12]), 30));
}

fn main() {
    run(&[
        (
            "a_swatch_added_before_the_repository_opens_is_kept",
            a_swatch_added_before_the_repository_opens_is_kept,
        ),
        (
            "web_swatches_and_the_text_colour_come_back_from_preferences",
            web_swatches_and_the_text_colour_come_back_from_preferences,
        ),
    ]);
}
