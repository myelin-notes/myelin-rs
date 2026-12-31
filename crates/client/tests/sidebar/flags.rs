use super::*;
use myelin_core::{
    block::{BlockId, BlockKind},
    repository::SettingKind,
};

pub const CASES: &[(&str, fn())] = &[
    (
        "the_flags_page_opens_a_note_at_the_flag_and_remembers_only_its_filter",
        the_flags_page_opens_a_note_at_the_flag_and_remembers_only_its_filter,
    ),
    (
        "selected_flags_are_edited_together_and_only_while_shown",
        selected_flags_are_edited_together_and_only_while_shown,
    ),
    (
        "a_flags_menu_renames_retypes_and_deletes_it_alone",
        a_flags_menu_renames_retypes_and_deletes_it_alone,
    ),
    (
        "types_are_added_named_and_removed_with_their_flags",
        types_are_added_named_and_removed_with_their_flags,
    ),
    (
        "a_type_added_while_another_is_named_keeps_both",
        a_type_added_while_another_is_named_keeps_both,
    ),
    (
        "a_type_of_a_flag_not_yet_saved_asks_before_it_goes",
        a_type_of_a_flag_not_yet_saved_asks_before_it_goes,
    ),
    (
        "the_page_follows_notes_and_says_which_it_cannot_read",
        the_page_follows_notes_and_says_which_it_cannot_read,
    ),
    (
        "back_closes_what_is_open_on_the_page_then_the_page",
        back_closes_what_is_open_on_the_page_then_the_page,
    ),
    (
        "a_phone_reaches_the_page_and_holds_for_the_menu",
        a_phone_reaches_the_page_and_holds_for_the_menu,
    ),
    (
        "the_flags_page_looks_right_light",
        the_flags_page_looks_right_light,
    ),
    (
        "the_flags_page_looks_right_dark",
        the_flags_page_looks_right_dark,
    ),
];

/// A flag's note, label and type.
type Stored = (String, String, String);

struct Flags {
    app: Desk,
    data: PathBuf,
    ids: Ids,
    membrane: BlockId,
    ribosome: BlockId,
}

fn flagged(
    repo: &mut Repository<FsStorage>,
    note: &str,
    flags: &[(&str, &str)],
) -> Vec<BlockId> {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let mut add = |(i, &(label, type_id)): (usize, &(&str, &str))| {
        let kind = BlockKind::Flag {
            type_id: type_id.into(),
            label: label.into(),
        };
        let rect = [5000., 3000. + 200. * i as f32, 0., 0.];
        doc.add_block(layer, rect, kind).unwrap()
    };
    let ids = flags.iter().enumerate().map(&mut add).collect();
    repo.save_document(note, &doc, 5).unwrap();
    ids
}

fn fill_flags(data: &std::path::Path, ids: &Ids) -> [BlockId; 4] {
    let mut repo = Repository::open(FsStorage(root(data))).unwrap();
    let types = serde_json::json!([
        {"id": "review", "name": "Review", "color": "#eab308"},
        {"id": "todo", "name": "To do", "color": "#ef4444"},
    ]);
    repo.set_setting(SettingKind::FlagTypes, types).unwrap();
    let cells = [("Membrane", "review"), ("Ribosome", "todo")];
    let cells = flagged(&mut repo, &ids.cells, &cells);
    let dna = flagged(&mut repo, &ids.dna, &[("Helicase", "todo")]);
    let ideas = flagged(&mut repo, &ids.ideas, &[("", "review")]);
    [cells[0], cells[1], dna[0], ideas[0]]
}

fn open_page(name: &str) -> Flags {
    let data = home(name);
    let ids = fill(&data);
    let [membrane, ribosome, ..] = fill_flags(&data, &ids);
    let mut flags = Flags {
        app: start(&data, 1100., 720.),
        data,
        ids,
        membrane,
        ribosome,
    };
    flags.app.ui.click("tab-bar-flags");
    flags.wait();
    flags
}

fn flag_row(note: &str, id: BlockId) -> String {
    format!("flags-row-{note}/{id}")
}

impl Flags {
    /// Reads and writes are queued off the main thread.
    fn wait(&mut self) {
        for _ in 0..6 {
            self.app.settle();
        }
    }

    fn click(&mut self, id: &str) {
        self.app.ui.click(id);
        self.wait();
    }

    fn stored(&self) -> Vec<Stored> {
        let repo = Repository::open(FsStorage(root(&self.data))).unwrap();
        let mut flags: Vec<Stored> = repo
            .list_flags()
            .flags
            .into_iter()
            .map(|f| {
                (
                    repo.get(&f.at.canvas).unwrap().name.clone(),
                    f.label,
                    f.type_id,
                )
            })
            .collect();
        flags.sort();
        flags
    }

    fn labels(&self) -> Vec<String> {
        self.stored().into_iter().map(|f| f.1).collect()
    }

    fn types(&self) -> Vec<String> {
        let repo = Repository::open(FsStorage(root(&self.data))).unwrap();
        let types = repo.settings().flag_types.as_array().unwrap().iter();
        types
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    }

    fn stored_type_id(&self, at: usize) -> String {
        let repo = Repository::open(FsStorage(root(&self.data))).unwrap();
        let types = &repo.settings().flag_types;
        types[at]["id"].as_str().unwrap().to_owned()
    }

    /// The names of the rows, without their checkboxes.
    fn rows(&mut self) -> Vec<String> {
        let tree = self.app.ui.tree();
        let row = |id: &str| id.starts_with("flags-row-") || id.starts_with("flags-group-");
        tree.into_iter()
            .filter(|n| {
                let id = n.id.as_deref().unwrap_or_default();
                row(id) && !id.starts_with("flags-group-check-")
            })
            .filter_map(|n| n.label)
            .collect()
    }

    fn menu_on(&mut self, row: &str) {
        let at = self.app.center(row);
        self.app.right_click_at(at);
        self.wait();
    }

    fn cells(&self, id: BlockId) -> String {
        flag_row(&self.ids.cells, id)
    }

    fn page_open(&mut self) -> bool {
        self.app.has("flags")
    }
}

fn the_flags_page_opens_a_note_at_the_flag_and_remembers_only_its_filter() {
    let mut f = open_page("flags-open");
    assert_eq!(
        f.rows(),
        [
            "School",
            "Biology",
            "Cell structure",
            "Membrane",
            "Ribosome",
            "DNA replication",
            "Helicase",
            "Ideas",
            "Flag"
        ]
    );
    f.click(&format!("flags-group-{}", f.ids.ideas.clone()));
    f.click("flags-type-todo");
    assert_eq!(f.rows().last().unwrap(), "Helicase");

    let ribosome = f.cells(f.ribosome);
    f.click(&ribosome);
    assert!(!f.page_open());
    assert_eq!(f.app.current(), Some(f.ids.cells.clone()));
    let centred = |f: &mut Flags| {
        let editor = f.app.editor.clone();
        f.app.ui.cx.update(|cx| {
            editor.update(cx, |e, cx| {
                e.edit_canvas(cx, |_, s| {
                    let at = s.view.center();
                    [0, 1].map(|i| (at[i] / s.camera.zoom - s.camera.offset[i]).round())
                })
            })
        })
    };
    assert_eq!(centred(&mut f), [5000., 3200.]);

    f.click("tab-bar-flags");
    f.click("flags-type-all");
    assert_eq!(f.rows().last().unwrap(), "Flag", "open again");
    // The note is already the one open.
    let membrane = f.cells(f.membrane);
    f.click(&membrane);
    assert!(!f.page_open());
    assert_eq!(centred(&mut f), [5000., 3000.]);

    f.click("tab-bar-flags");
    f.click("tab-bar-settings");
    assert!(!f.page_open(), "one page at a time");
    f.click("tab-bar-flags");
    assert!(f.page_open());
    f.click("tab-bar-flags");
    assert!(!f.page_open());
}

fn selected_flags_are_edited_together_and_only_while_shown() {
    let mut f = open_page("flags-bulk");
    assert!(!f.app.has("flags-bulk"));
    f.click("flags-select-all");
    // The two of type Review are hidden, so the edit leaves them alone.
    f.click("flags-type-todo");
    f.click("flags-bulk-type");
    f.click("flags-pick-review");
    assert!(f.stored().iter().all(|s| s.2 == "review"));
    assert!(f.rows().is_empty(), "none is a to-do now");
    f.click("flags-type-all");
    let label = f.app.ui.get("flags-bulk").label;
    assert_eq!(label.as_deref(), Some("2 selected"), "those not edited");
    f.click("flags-bulk-clear");
    assert!(!f.app.has("flags-bulk"));

    f.click(&format!("flags-group-check-{}", f.ids.biology.clone()));
    f.click("flags-bulk-delete");
    f.click("flags-delete-cancel");
    assert_eq!(f.stored().len(), 4);
    f.click("flags-bulk-delete");
    f.click("flags-delete-confirm");
    assert_eq!(f.labels(), [""]);
    assert_eq!(f.rows(), ["Ideas", "Flag"]);
    assert!(!f.app.has("flags-bulk"));
}

fn a_flags_menu_renames_retypes_and_deletes_it_alone() {
    let mut f = open_page("flags-menu");
    let (membrane, ribosome) = (f.cells(f.membrane), f.cells(f.ribosome));
    f.click("flags-select-all");
    f.menu_on(&ribosome);
    f.click("flags-menu-rename");
    f.app.type_text(" tail ");
    assert_eq!(f.labels()[1], "Ribosome");
    f.app.press("enter");
    f.wait();
    assert_eq!(f.labels(), ["Membrane", "tail", "Helicase", ""]);
    assert_eq!(f.app.focused(), ribosome);

    // Shift-F10 on the focused row; a blank label is allowed.
    f.app.press("shift-f10");
    f.app.press("enter");
    f.app.press("backspace");
    f.app.press("enter");
    f.wait();
    assert_eq!(f.labels()[0], "");
    f.app.press("shift-f10");
    f.app.press("enter");
    f.app.type_text("no");
    f.app.press("escape");
    f.wait();
    assert_eq!(f.labels()[0], "");

    f.menu_on(&membrane);
    f.app.ui.focus("flags-menu-type");
    f.app.press("right");
    assert_eq!(f.app.focused(), "flags-pick-todo", "past its own type");
    f.app.press("enter");
    f.wait();
    let types: Vec<_> = f.stored().into_iter().map(|s| s.2).collect();
    assert_eq!(types, ["todo", "todo", "todo", "review"]);

    f.menu_on(&membrane);
    f.click("flags-menu-delete");
    f.click("flags-delete-confirm");
    assert_eq!(f.labels(), ["", "Helicase", ""]);
}

fn types_are_added_named_and_removed_with_their_flags() {
    let mut f = open_page("flags-types");
    f.click("flags-type-add");
    assert!(f.app.has("flags-type-done"));
    f.app.type_text("Exam");
    f.click("flag-color-2");
    f.app.press("enter");
    f.wait();
    assert_eq!(f.types(), ["Review", "To do", "Exam"]);
    assert!(!f.app.has("flags-type-done"));

    let exam = f.app.ui.ids("flags-type-remove-").pop().unwrap();
    f.click(&exam);
    assert_eq!(f.types(), ["Review", "To do"], "unused, so without asking");

    // Escape leaves the name as it was, from the field or a colour.
    f.click("flags-type-add");
    f.app.type_text("Exam");
    f.app.press("escape");
    f.wait();
    assert_eq!(f.types()[2], "New flag");
    assert!(!f.app.has("flags-type-done"));
    let added = f.app.ui.ids("flags-type-remove-").pop().unwrap();
    f.click(&added);
    f.click("flags-type-add");
    f.app.type_text("Exam");
    f.app.ui.focus("flag-color-2");
    f.app.press("escape");
    f.wait();
    assert_eq!(f.types()[2], "New flag");
    let added = f.app.ui.ids("flags-type-remove-").pop().unwrap();
    f.click(&added);

    f.click("flags-type-remove-todo");
    f.click("flag-type-remove-cancel");
    assert_eq!((f.types().len(), f.stored().len()), (2, 4));
    f.click("flags-type-remove-todo");
    f.click("flag-type-remove-confirm");
    assert_eq!(f.types(), ["Review"]);
    assert_eq!(f.labels(), ["Membrane", ""]);
    assert!(
        f.app.ui.ids("flags-type-remove-").is_empty(),
        "the last stays"
    );
}

fn a_type_added_while_another_is_named_keeps_both() {
    let mut f = open_page("flags-type-race");
    let ribosome = f.cells(f.ribosome);
    f.click(&ribosome);
    // The panel of the flag tool, on the canvas.
    f.click("tool-7");
    f.click("tool-7");
    f.click("flag-type-edit-0");
    f.app.press("secondary-a");
    f.app.type_text("exam");
    f.click("flag-type-add");
    assert_eq!(f.types(), ["exam", "To do", "New flag"]);
}

fn a_type_of_a_flag_not_yet_saved_asks_before_it_goes() {
    let mut f = open_page("flags-unsaved");
    f.click("flags-type-add");
    f.app.press("enter");
    f.wait();
    let ribosome = f.cells(f.ribosome);
    f.click(&ribosome);
    let added = f.stored_type_id(2);
    let editor = f.app.editor.clone();
    let of = added.clone();
    f.app.ui.cx.update(|cx| {
        editor.update(cx, |e, cx| {
            e.edit_canvas(cx, |doc, _| {
                let layer = doc.layers()[0].id;
                let kind = BlockKind::Flag {
                    type_id: of,
                    label: "Late".into(),
                };
                doc.add_block(layer, [0.; 4], kind).unwrap();
            })
        })
    });
    f.click("tab-bar-flags");
    f.click(&format!("flags-type-remove-{added}"));
    assert_eq!(f.types().len(), 3, "it asks first");
    f.click("flag-type-remove-confirm");
    assert_eq!(f.types().len(), 2);
    assert!(!f.labels().contains(&"Late".to_owned()));
}

fn the_page_follows_notes_and_says_which_it_cannot_read() {
    let data = home("flags-unread");
    let ids = fill(&data);
    fill_flags(&data, &ids);
    let mut repo = Repository::open(FsStorage(root(&data))).unwrap();
    let mut node = Node::new("lost", "Lost note", NodeKind::File, 1);
    node.file_type = Some("myelin".into());
    repo.put_node(&node).unwrap();
    drop(repo);
    let mut app = start(&data, 1100., 720.);
    app.ui.click("tab-bar-flags");
    for _ in 0..6 {
        app.settle();
    }
    let said = app.ui.get("flags-notice").label.unwrap();
    assert!(said.contains("Lost note"), "{said}");
    app.delete("lost");
    app.delete(&ids.ideas);
    assert!(!app.has("flags-notice"));
    assert!(!app.has(&format!("flags-group-{}", ids.ideas)));
    app.choose("flags-search");
    app.type_text("nowhere");
    let said = app.ui.get("flags-empty").label.unwrap();
    assert_eq!(said, "No flags match.");
}

fn back_closes_what_is_open_on_the_page_then_the_page() {
    let mut f = open_page("flags-back");
    let back = |f: &mut Flags| {
        let shell = f.app.shell.clone();
        f.app
            .ui
            .cx
            .update_window(f.app.ui.window, |_, window, cx| {
                shell.update(cx, |s, cx| s.back(window, cx))
            })
            .unwrap();
        f.wait();
    };
    let membrane = f.cells(f.membrane);
    f.menu_on(&membrane);
    back(&mut f);
    assert!(!f.app.has("flags-menu") && f.page_open());
    f.menu_on(&membrane);
    f.click("flags-menu-rename");
    f.app.type_text("Wall");
    // Leaving the page keeps what was typed.
    f.click("tab-bar-flags");
    assert!(!f.page_open());
    assert!(f.labels().contains(&"Wall".to_owned()));
    f.click("tab-bar-flags");
    back(&mut f);
    assert!(!f.page_open());
}

fn a_phone_reaches_the_page_and_holds_for_the_menu() {
    let data = home("flags-phone");
    let ids = fill(&data);
    let [.., loose] = fill_flags(&data, &ids);
    let phone = Some(ui::FormFactor::Phone);
    let mut app = start_as(&data, 390., 844., RepositoryConfig::Local, phone);
    app.tap("library-flags");
    app.settle();
    let row = flag_row(&ids.ideas, loose);
    app.long_press(&row);
    assert!(app.has("flags-menu") && app.has("flags"));
    app.press("escape");
    app.tap(&row);
    app.settle();
    assert_eq!(app.current(), Some(ids.ideas));
    assert!(!app.has("flags"));
}

fn page_golden(dark: bool) {
    let theme = if dark { "dark" } else { "light" };
    let layouts = [
        ("wide", 1100., 720., ui::FormFactor::Desktop),
        ("phone", 390., 844., ui::FormFactor::Phone),
    ];
    for (device, width, height, layout) in layouts {
        let data = home(&format!("gold-flags-{device}-{theme}"));
        let ids = fill(&data);
        let [_, ribosome, ..] = fill_flags(&data, &ids);
        let mut app = start_as(&data, width, height, RepositoryConfig::Local, Some(layout));
        app.theme(dark);
        app.ui.click(match device {
            "phone" => "library-flags",
            _ => "tab-bar-flags",
        });
        for _ in 0..6 {
            app.settle();
        }
        app.ui
            .click(&format!("flags-check-{}/{ribosome}", ids.cells));
        app.pass(Duration::from_secs(1));
        let region = Bounds::new(point(px(0.), px(0.)), size(px(width), px(height)));
        let name = format!("flags-{device}-{theme}");
        app.ui.golden(env!("CARGO_MANIFEST_DIR"), &name, region);
    }
}

fn the_flags_page_looks_right_light() {
    page_golden(false);
}

fn the_flags_page_looks_right_dark() {
    page_golden(true);
}
