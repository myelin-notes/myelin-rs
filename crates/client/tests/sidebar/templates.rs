use super::*;
use client::templates::FIELDS;
use gpui::ClipboardItem;
use myelin_core::{
    block::{BlockId, BlockKind, Page},
    node::{Kind, NodeData},
    repository::note_json,
};

pub const CASES: &[(&str, fn())] = &[
    (
        "fields_fill_when_the_naming_of_a_new_note_ends",
        fields_fill_when_the_naming_of_a_new_note_ends,
    ),
    (
        "a_folders_default_template_makes_its_new_canvases",
        a_folders_default_template_makes_its_new_canvases,
    ),
    (
        "each_of_two_notes_made_at_once_is_filled",
        each_of_two_notes_made_at_once_is_filled,
    ),
    (
        "templates_are_exported_and_imported",
        templates_are_exported_and_imported,
    ),
    (
        "one_unreadable_file_imports_nothing",
        one_unreadable_file_imports_nothing,
    ),
    (
        "the_field_bar_types_into_text_and_copies_otherwise",
        the_field_bar_types_into_text_and_copies_otherwise,
    ),
    (
        "in_a_split_the_field_bar_stays_with_its_template",
        in_a_split_the_field_bar_stays_with_its_template,
    ),
    ("the_field_bar_looks_right", the_field_bar_looks_right),
];

fn with_text(text: &str) -> Document {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let kind = BlockKind::Text {
        text: text.into(),
        size: 16.,
        color: 0,
    };
    doc.add_block(layer, [0., 0., 300., 40.], kind).unwrap();
    doc
}

fn first_text(doc: &Document) -> Option<(BlockId, String)> {
    let block = doc.blocks(doc.layers().first()?.id).first()?;
    match &block.kind {
        BlockKind::Text { text, .. } => Some((block.id, text.clone())),
        _ => None,
    }
}

/// A library with one template, `Daily`, holding `text`.
fn library(name: &str, text: &str) -> (PathBuf, Ids, String, String) {
    let data = home(name);
    let ids = fill(&data);
    let mut repo = Repository::open(FsStorage(root(&data))).unwrap();
    let folder = repo.ensure_templates_root(1).unwrap().id;
    let daily = repo
        .create_document("Daily", Some(&folder), &with_text(text), 1)
        .unwrap()
        .id;
    (data, ids, folder, daily)
}

impl Desk {
    fn text_of(&mut self, id: &str) -> Option<String> {
        let store = self.store.clone();
        self.ui.cx.update(|cx| {
            let repository = store.read(cx).repository().unwrap().lock().unwrap();
            first_text(&repository.load_document(id).unwrap()).map(|t| t.1)
        })
    }

    fn renamed(&mut self) -> String {
        self.update(|s, _, _| s.renaming().map(str::to_owned))
            .expect("a name being typed")
    }

    fn new_from(&mut self, folder: &str, template: &str) -> String {
        self.right_click(folder);
        self.choose("sidebar-menu-new");
        self.choose("sidebar-new-from-template");
        self.choose(&format!("sidebar-new-template-{template}"));
        self.renamed()
    }

    fn named(&mut self, name: &str) -> Option<String> {
        let store = self.store.clone();
        self.ui.cx.update(|cx| {
            let library = store.read(cx).library().unwrap();
            let templates = library.templates();
            let mut all = templates.into_iter().filter_map(|s| library.get(s));
            all.find(|i| i.name == name).map(|i| i.id.to_owned())
        })
    }

    fn edit<R>(
        &mut self,
        f: impl FnOnce(&mut Document, &mut editor::session::Session) -> R,
    ) -> R {
        let editor = self.editor.clone();
        let edit = |cx: &mut App| editor.update(cx, |e, cx| e.edit_canvas(cx, f));
        let out = self.ui.cx.update(edit);
        self.settle();
        out
    }

    fn copy(&mut self, text: &str) {
        let item = ClipboardItem::new_string(text.into());
        self.ui.cx.update(|cx| cx.write_to_clipboard(item));
    }

    fn clipboard(&mut self) -> Option<String> {
        let read = |cx: &mut App| cx.read_from_clipboard()?.text();
        self.ui.cx.update(read)
    }
}

fn fields_fill_when_the_naming_of_a_new_note_ends() {
    let (data, ids, _, daily) = library("fields", "{title} in {folder} {nope}");
    let mut app = start(&data, 1100., 720.);

    let note = app.new_from(&ids.school, &daily);
    assert_eq!(
        app.text_of(&note).as_deref(),
        Some("{title} in {folder} {nope}")
    );
    app.type_text("lab");
    app.press("enter");
    assert_eq!(app.name_of(&note).as_deref(), Some("lab"));
    assert_eq!(app.text_of(&note).as_deref(), Some("lab in School {nope}"));

    let kept = app.new_from(&ids.school, &daily);
    app.type_text("dropped");
    app.press("escape");
    let name = app.name_of(&kept).unwrap();
    assert_ne!(name, "dropped");
    assert_eq!(
        app.text_of(&kept),
        Some(format!("{name} in School {{nope}}"))
    );
    assert_eq!(
        app.text_of(&daily).as_deref(),
        Some("{title} in {folder} {nope}")
    );

    // Only naming a new note fills it: these braces were typed.
    let store = app.store.clone();
    app.ui.cx.update(|cx| {
        let repository = store.read(cx).repository().unwrap().clone();
        let mut repository = repository.lock().unwrap();
        repository
            .save_document(&note, &with_text("{title}"), 9)
            .unwrap();
    });
    app.click(&note);
    app.press("f2");
    app.type_text("again");
    app.press("enter");
    assert_eq!(app.name_of(&note).as_deref(), Some("again"));
    assert_eq!(app.text_of(&note).as_deref(), Some("{title}"));
}

fn a_folders_default_template_makes_its_new_canvases() {
    let (data, ids, _, daily) = library("default", "from {folder}");
    let mut repo = Repository::open(FsStorage(root(&data))).unwrap();
    for (id, template) in [(&ids.school, daily.as_str()), (&ids.biology, "gone")] {
        let mut node = repo.get(id).unwrap().clone();
        node.extra
            .insert("defaultTemplateId".into(), template.into());
        repo.put_node(&node).unwrap();
    }
    drop(repo);
    let mut app = start(&data, 1100., 720.);
    let create = |app: &mut Desk, folder: &str, what: &str| {
        app.right_click(folder);
        app.choose("sidebar-menu-new");
        app.choose(what);
        let id = app.renamed();
        app.press("escape");
        app.text_of(&id)
    };
    let plain = "sidebar-new-note";
    assert_eq!(
        create(&mut app, &ids.school, plain).as_deref(),
        Some("from School")
    );
    assert_eq!(
        create(&mut app, &ids.biology, plain),
        None,
        "its template is gone"
    );
    app.right_click(&ids.school);
    app.choose("sidebar-menu-new");
    app.choose("sidebar-new-from-template");
    app.choose("sidebar-new-blank");
    let blank = app.renamed();
    app.press("escape");
    assert_eq!(app.text_of(&blank), None);
}

fn each_of_two_notes_made_at_once_is_filled() {
    let (data, ids, _, daily) = library("at-once", "from {folder}");
    let mut repo = Repository::open(FsStorage(root(&data))).unwrap();
    let mut node = repo.get(&ids.school).unwrap().clone();
    node.extra
        .insert("defaultTemplateId".into(), daily.as_str().into());
    repo.put_node(&node).unwrap();
    let before: Vec<String> = repo.nodes().iter().map(|n| n.id.clone()).collect();
    drop(repo);
    let mut app = start(&data, 1100., 720.);
    app.update(|s, window, cx| {
        for _ in 0..2 {
            s.new_note(Some(ids.school.as_str().into()), window, cx);
        }
    });
    app.settle();
    app.press("enter");
    let store = app.store.clone();
    let new = app.ui.cx.update(|cx| {
        let repository = store.read(cx).repository().unwrap().lock().unwrap();
        let ids = repository.nodes().into_iter().map(|n| n.id.clone());
        ids.filter(|id| !before.contains(id)).collect::<Vec<_>>()
    });
    assert_eq!(new.len(), 2);
    for id in new {
        assert_eq!(app.text_of(&id).as_deref(), Some("from School"));
    }
}

fn templates_are_exported_and_imported() {
    let (data, _, folder, daily) = library("files", "{title}");
    let mut app = start(&data, 1100., 720.);
    let file = data.join("out.myelin-template");
    app.click(&folder);
    app.right_click(&daily);
    app.choose("sidebar-menu-export-template");
    app.ui
        .cx
        .simulate_new_path_selection(|_| Some(file.clone()));
    app.settle();
    let json = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let doc = note_json::read(&json).unwrap();
    assert_eq!(first_text(&doc).unwrap().1, "{title}");

    // One from before version 2, named by its file.
    let old = data.join("Old one.myelin-template");
    let element = serde_json::json!({
        "type": 1, "uuid": "6f1c1f0e-9a5e-4c43-8f0c-2f1d8d2b7a11", "offsetX": 0, "offsetY": 0,
        "scaleX": 1, "scaleY": 1, "text": "{date}", "color": "#64748b", "fontSize": 24,
        "boxWidth": 300, "boxHeight": 40,
    });
    let json = serde_json::json!({ "version": 1, "name": " ", "elements": [element] });
    std::fs::write(&old, json.to_string()).unwrap();

    app.click(&folder);
    app.right_click(&folder);
    app.choose("sidebar-menu-import-template");
    app.ui.choose_paths(vec![file, old]);
    app.settle();
    for (name, text) in [("Daily 1", "{title}"), ("Old one", "{date}")] {
        let id = app.named(name).expect(name);
        assert_eq!(app.parent_of(&id), Some(folder.clone()));
        assert_eq!(app.text_of(&id).as_deref(), Some(text));
        assert!(app.has(&row(&id)), "the folder opened to show it");
    }
}

fn one_unreadable_file_imports_nothing() {
    let data = home("bad-file");
    let ids = fill(&data);
    let mut app = start(&data, 1100., 720.);
    let good = data.join("good.myelin-template");
    let node = Node::new("n", "Good", NodeKind::File, 1);
    std::fs::write(&good, note_json::write(&node, &with_text("x")).unwrap()).unwrap();
    let bad = data.join("bad.myelin-template");
    std::fs::write(&bad, r#"{ "version": 9 }"#).unwrap();
    app.right_click(TEMPLATES_PLACEHOLDER);
    app.choose("sidebar-menu-import-template");
    app.ui.choose_paths(vec![good, bad]);
    app.settle();
    assert_eq!(app.named("Good"), None);
    assert!(app.has(&row(TEMPLATES_PLACEHOLDER)), "no folder was made");
    assert!(app.has(&row(&ids.school)));
}

fn the_field_bar_types_into_text_and_copies_otherwise() {
    let (data, ids, _, daily) = library("bar", "Due ");
    let mut app = start(&data, 1100., 720.);
    app.open_note(&ids.ideas);
    assert!(!app.has("template-fields"));
    app.open_note(&daily);
    assert!(app.has("template-fields"));

    app.copy("before");
    app.choose("template-field-date-short");
    assert_eq!(app.clipboard().as_deref(), Some("{date:short}"));

    app.ui
        .cx
        .update_window(app.ui.window, |_, window, cx| {
            let editor = app.editor.clone();
            editor.update(cx, |e, cx| e.use_headless_page_ui(window, cx));
        })
        .unwrap();
    app.copy("before");
    let boxed = app.edit(|doc, session| {
        let id = first_text(doc).unwrap().0;
        session.set_editing(doc, Some(id));
        id
    });
    app.press("cmd-a");
    app.press("right");
    app.choose("template-field-title");
    app.choose("template-field-time");
    app.type_text("!");
    let (page, text) = app.edit(|doc, session| {
        session.set_editing(doc, None);
        let text = first_text(doc).unwrap();
        let layer = doc.layers()[0].id;
        let kind = BlockKind::Page(Page::custom());
        let page = doc.add_block(layer, [40., 200., 600., 400.], kind).unwrap();
        doc.insert_node(page, 0, NodeData::plain(Kind::Para, "On "))
            .unwrap();
        session.set_editing(doc, Some(page));
        (page, text)
    });
    assert_eq!(text, (boxed, "Due {title}{time}!".to_owned()));
    app.press("cmd-a");
    app.press("right");
    app.choose("template-field-date");
    app.type_text("!");
    assert_eq!(
        app.edit(|doc, _| doc.nodes(page)[0].text.clone()),
        "On {date}!"
    );
    assert_eq!(
        app.clipboard().as_deref(),
        Some("before"),
        "nothing was copied"
    );

    let workspace = app.workspace.clone();
    app.ui
        .cx
        .update_window(app.ui.window, |_, window, cx| {
            workspace.update(cx, |w, cx| w.show_home(w.focused(), window, cx))
        })
        .unwrap();
    app.settle();
    assert!(!app.has("template-fields"));
}

fn in_a_split_the_field_bar_stays_with_its_template() {
    let (data, ids, _, daily) = library("bar-split", "Due ");
    let mut app = start(&data, 1100., 720.);
    app.open_note(&ids.ideas);
    app.open_note(&daily);
    app.split_right(&daily);
    let panes = app.pane_ids();
    app.open_note(&ids.ideas);
    assert_eq!(app.focused_pane(), panes[0]);

    let (pane, bar) = (
        app.pane_rect(panes[1]),
        app.ui.get("template-fields").bounds.unwrap(),
    );
    assert!(
        bar.left() >= px(pane.min[0]) && bar.right() <= px(pane.max[0]),
        "{bar:?} in {pane:?}"
    );

    app.copy("before");
    app.choose("template-field-title");
    assert_eq!(app.focused_pane(), panes[1]);
    assert_eq!(app.clipboard().as_deref(), Some("{title}"));

    let workspace = app.workspace.clone();
    app.ui
        .cx
        .update_window(app.ui.window, |_, window, cx| {
            let editor = workspace.read(cx).editor_of(panes[1]).unwrap().clone();
            editor.update(cx, |e, cx| e.use_headless_page_ui(window, cx));
        })
        .unwrap();
    app.canvas(panes[1], |doc, session| {
        let id = first_text(doc).unwrap().0;
        session.set_editing(doc, Some(id));
    });
    app.settle();
    app.press("cmd-a");
    app.press("right");
    // The fields after it are scrolled out of a pane this narrow.
    app.choose("template-field-folder");
    app.type_text("!");
    let text = app.canvas(panes[1], |doc, session| {
        session.set_editing(doc, None);
        first_text(doc).unwrap().1
    });
    assert_eq!(text, "Due {folder}!");
    assert_eq!(app.clipboard().as_deref(), Some("{title}"));
}

fn the_field_bar_looks_right() {
    let (data, _, _, daily) = library("bar-look", "{title}");
    for (name, width) in [("wide", 1100.), ("phone", 390.)] {
        let layout = (width < 768.).then_some(ui::FormFactor::Phone);
        let mut app = start_as(&data, width, 720., RepositoryConfig::Local, layout);
        app.open_note(&daily);
        let bar = app.ui.get("template-fields").bounds.unwrap();
        assert!(
            bar.left() >= px(16.) && bar.right() <= px(width - 16.),
            "{bar:?}"
        );
        let shown = FIELDS.iter().filter(|f| {
            let id = format!("template-field-{}", f.replace(':', "-"));
            let field = app.ui.get(&id).bounds.unwrap();
            field.left() >= bar.left() && field.right() <= bar.right()
        });
        assert_eq!(shown.count() == FIELDS.len(), width > 768.);
        // Without the round ends, as the changing frame times show at their corners.
        let inner = size(bar.size.width - px(28.), bar.size.height);
        let bar = Bounds::new(bar.origin + point(px(14.), px(0.)), inner);
        let golden = format!("template_fields_{name}");
        app.ui.golden(env!("CARGO_MANIFEST_DIR"), &golden, bar);
    }
}
