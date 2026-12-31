use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

use editor::{Editor, FlagError, FlagHost, TypeTest, Used, session::Session};
use gpui::{App, AppContext as _, Task, point, px};
use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Document, FlagEdit},
    repository::{MemStorage, Node, NodeKind, Repository, SettingKind},
};
use serde_json::Value;
use ui::testing::{Harness, run};

thread_local! {
    static REPO: RefCell<Option<Repository<MemStorage>>> = const { RefCell::new(None) };
}

fn repo<R>(f: impl FnOnce(&mut Repository<MemStorage>) -> R) -> R {
    REPO.with_borrow_mut(|r| f(r.as_mut().unwrap()))
}

fn save_types(value: Value, cx: &mut App) {
    repo(|r| r.set_setting(SettingKind::FlagTypes, value.clone())).unwrap();
    editor::set_flag_types(value, cx);
}

fn used(test: TypeTest, _: &mut App) -> Task<Result<Used, FlagError>> {
    let listing = repo(|r| r.list_flags());
    if !listing.unread.is_empty() {
        return Task::ready(Err(FlagError::Unreadable(listing.unread)));
    }
    Task::ready(Ok(listing
        .flags
        .into_iter()
        .filter(|f| test(&f.type_id))
        .map(|f| (f.canvas, f.id))
        .collect()))
}

fn remove(flags: Used, _: &mut App) -> Task<Result<(), FlagError>> {
    let mut targets: HashMap<String, HashSet<BlockId>> = HashMap::new();
    for (canvas, id) in flags {
        targets.entry(canvas).or_default().insert(id);
    }
    repo(|r| r.edit_flags(&targets, &FlagEdit::Remove, 9)).unwrap();
    Task::ready(Ok(()))
}

fn open() -> Harness {
    let mut ui = Harness::open(1000., 800., editor::bind_text_input_keys, |window, cx| {
        cx.new(|cx| Editor::new(window, cx))
    });
    ui.cx.update(|cx| {
        cx.set_global(FlagHost {
            save_types,
            used,
            remove,
        })
    });
    ui
}

fn state<R>(ui: &mut Harness, f: impl FnOnce(&mut Document, &mut Session) -> R) -> R {
    let out = ui
        .cx
        .update_window(ui.window, |root, _, cx| {
            let editor = root.downcast::<Editor>().unwrap();
            editor.update(cx, |e, cx| e.edit_canvas(cx, f))
        })
        .unwrap();
    ui.frame();
    out
}

fn stored() -> Vec<(String, String, String)> {
    repo(|r| r.settings().flag_types.clone())
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            let text = |k: &str| t[k].as_str().unwrap().to_owned();
            (text("id"), text("name"), text("color"))
        })
        .collect()
}

fn click_at(ui: &mut Harness, x: f32, y: f32) {
    ui.mouse_click(point(px(x), px(y)));
}

/// Waits out a closing dialog, whose scrim covers the panel until it has faded.
fn settle(ui: &mut Harness) {
    for _ in 0..10 {
        ui.advance(std::time::Duration::from_millis(100));
    }
}

fn types_are_added_renamed_recoloured_and_deleted_with_their_flags_everywhere() {
    let mut saved = Repository::open(MemStorage::default()).unwrap();
    // A closed canvas holding one flag of each default type.
    let mut closed = Document::new();
    let layer = closed.add_layer();
    for type_id in ["todo", "review"] {
        let kind = BlockKind::Flag {
            type_id: type_id.into(),
            label: type_id.into(),
        };
        closed.add_block(layer, [0.0; 4], kind).unwrap();
    }
    saved
        .put_node(&Node::new("closed", "closed", NodeKind::File, 1))
        .unwrap();
    saved.save_document("closed", &closed, 1).unwrap();
    REPO.set(Some(saved));

    let mut ui = open();
    ui.click("tool-7");
    ui.click("tool-7");
    ui.click("flag-type-add");
    ui.frame();
    let added = stored()[2].clone();
    assert_eq!((&*added.1, &*added.2), ("New flag", "#f97316"));
    assert_eq!(state(&mut ui, |_, s| s.flag_type.clone()), added.0);
    ui.press("secondary-a");
    for key in ["u", "r", "g"] {
        ui.press(key);
    }
    ui.click("flag-color-3");
    ui.frame();
    ui.press("enter");
    ui.frame();
    assert_eq!(
        stored()[2],
        (added.0.clone(), "urg".into(), "#22c55e".into())
    );

    // Escape keeps the name.
    ui.click("flag-type-edit-2");
    ui.press("x");
    ui.press("escape");
    ui.frame();
    assert_eq!(stored()[2].1, "urg");
    assert!(ui.find("flag-type-name").is_none());
    ui.click("flag-type-edit-2");
    ui.press("x");
    ui.focus("flag-color-3");
    ui.press("escape");
    ui.frame();
    assert_eq!(stored()[2].1, "urg");
    assert!(ui.find("flag-type-0").is_some(), "the panel stays");

    // One open flag of the to-do type, then one of the new type.
    ui.click("flag-type-1");
    click_at(&mut ui, 500., 400.);
    ui.click("tool-7");
    ui.click("flag-type-2");
    click_at(&mut ui, 600., 400.);
    ui.click("tool-7");

    ui.click("flag-type-remove-1");
    ui.frame();
    assert_eq!(stored().len(), 3, "nothing changes before consent");
    ui.click("flag-type-remove-cancel");
    settle(&mut ui);
    assert_eq!(repo(|r| r.list_flags()).flags.len(), 2);

    ui.click("flag-type-remove-1");
    ui.frame();
    ui.click("flag-type-remove-confirm");
    settle(&mut ui);
    assert_eq!(
        stored().iter().map(|t| &*t.0).collect::<Vec<_>>(),
        ["review", &*added.0]
    );
    let left = repo(|r| r.list_flags()).flags;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].type_id, "review");
    let open_types = state(&mut ui, |d, _| {
        d.flag_blocks()
            .map(|(_, t, _)| t.to_owned())
            .collect::<Vec<_>>()
    });
    assert_eq!(open_types, std::slice::from_ref(&added.0));

    // The list offers every type rather than stepping to the next.
    ui.click("flags-chip");
    ui.click("flag-change-0");
    ui.click("flag-pick-0");
    let picked = state(&mut ui, |d, _| d.flag_blocks().next().unwrap().1.to_owned());
    assert_eq!(picked, "review");
    assert!(ui.find("flag-pick-0").is_none());

    // A type no flag uses goes without asking, and the last one cannot go.
    ui.click("tool-7");
    ui.click("flag-type-remove-1");
    ui.frame();
    assert_eq!(stored().len(), 1);
    assert!(ui.find("flag-type-remove-0").is_none());
}

fn deleting_a_type_spares_a_retyped_flag_with_the_same_id_in_a_copied_canvas() {
    let mut original = Document::new();
    let layer = original.add_layer();
    let kind = BlockKind::Flag {
        type_id: "todo".into(),
        label: String::new(),
    };
    let id = original.add_block(layer, [0.0; 4], kind).unwrap();
    let mut saved = Repository::open(MemStorage::default()).unwrap();
    saved
        .put_node(&Node::new("original", "original", NodeKind::File, 1))
        .unwrap();
    saved.save_document("original", &original, 1).unwrap();
    REPO.set(Some(saved));

    let mut ui = open();
    state(&mut ui, |doc, _| {
        *doc = Document::load(&original.encode()).unwrap();
        doc.edit_flags(&HashSet::from([id]), &FlagEdit::SetType("review".into()));
    });
    ui.click("tool-7");
    ui.click("tool-7");
    ui.click("flag-type-remove-1");
    ui.frame();
    ui.click("flag-type-remove-confirm");
    settle(&mut ui);
    assert!(repo(|r| r.list_flags()).flags.is_empty());
    assert_eq!(state(&mut ui, |doc, _| doc.flag_blocks().count()), 1);
}

fn a_type_stays_while_a_note_that_may_use_it_cannot_be_read() {
    let mut saved = Repository::open(MemStorage::default()).unwrap();
    let mut node = Node::new("lost", "Lost", NodeKind::File, 1);
    node.file_type = Some("myelin".into());
    saved.put_node(&node).unwrap();
    REPO.set(Some(saved));

    let mut ui = open();
    ui.click("tool-7");
    ui.click("tool-7");
    ui.click("flag-type-remove-1");
    settle(&mut ui);
    assert!(ui.find("flag-type-remove-confirm").is_none());
    assert!(ui.find("flag-type-1").is_some());
}

fn a_free_plan_does_not_limit_types_or_flags() {
    REPO.set(Some(Repository::open(MemStorage::default()).unwrap()));
    let mut ui = open();
    ui.cx.update(|cx| cx.set_global(editor::Gate(|_| false)));
    ui.click("tool-7");
    ui.click("tool-7");
    ui.click("flag-type-add");
    ui.frame();
    assert_eq!(stored().len(), 3);
    ui.click("tool-7");
    for i in 0..30 {
        click_at(
            &mut ui,
            300. + 40. * (i % 10) as f32,
            300. + 60. * (i / 10) as f32,
        );
    }
    assert_eq!(state(&mut ui, |doc, _| doc.flag_blocks().count()), 30);

    ui.click("flags-chip");
    ui.click("flags-close");
    assert!(ui.find("flags-panel").is_none());
}

fn main() {
    run(&[
        (
            "types_are_added_renamed_recoloured_and_deleted_with_their_flags_everywhere",
            types_are_added_renamed_recoloured_and_deleted_with_their_flags_everywhere,
        ),
        (
            "deleting_a_type_spares_a_retyped_flag_with_the_same_id_in_a_copied_canvas",
            deleting_a_type_spares_a_retyped_flag_with_the_same_id_in_a_copied_canvas,
        ),
        (
            "a_type_stays_while_a_note_that_may_use_it_cannot_be_read",
            a_type_stays_while_a_note_that_may_use_it_cannot_be_read,
        ),
        (
            "a_free_plan_does_not_limit_types_or_flags",
            a_free_plan_does_not_limit_types_or_flags,
        ),
    ]);
}
