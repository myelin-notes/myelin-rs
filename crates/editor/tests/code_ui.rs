mod common;

use std::{rc::Rc, time::Duration};

use editor::Editor;
use gpui::AppContext as _;
use myelin_core::{
    block::{BlockKind, OutputPlacement, OutputSource, Page, Sizing},
    code::RunOutput,
    doc::{Document, ElementHandle},
    node::{Kind, NodeData},
};
use ui::testing::{Harness, run};

fn bash_missing() -> bool {
    std::process::Command::new("bash")
        .arg("--version")
        .output()
        .is_err()
}

/// Redraws everything: the canvas is a cached view, so its controls are in the accessibility tree only on a frame that re-rendered it.
fn redraw(ui: &mut Harness) {
    ui.cx.run_until_parked();
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx)
        })
        .expect("window");
}

fn open() -> Harness {
    let setup = |cx: &mut gpui::App| {
        editor::bind_text_input_keys(cx);
        cx.set_global(editor::Gate(|_| true));
    };
    Harness::open(1100., 720., setup, |window, cx| {
        cx.new(|cx| Editor::new(window, cx))
    })
}

fn with_code(script: &str) -> (Harness, String) {
    let mut ui = open();
    let node = ui
        .cx
        .update_window(ui.window, |root, _, cx| {
            root.downcast::<Editor>()
                .expect("root view")
                .update(cx, |ed, cx| {
                    ed.edit_canvas(cx, |doc, session| {
                        session.flow.set_shaper(Rc::new(common::Mono));
                        let layer = doc.add_layer();
                        let page = doc
                            .add_block(
                                layer,
                                [40.0, 40.0, 600.0, 400.0],
                                BlockKind::Page(Page::custom()),
                            )
                            .expect("page");
                        doc.insert_node(
                            page,
                            0,
                            NodeData::plain(
                                Kind::Code {
                                    lang: "bash".into(),
                                    id: None,
                                },
                                script,
                            ),
                        )
                        .expect("node");
                        doc.nodes(page)[0].id.to_string()
                    })
                })
        })
        .expect("window");
    redraw(&mut ui);
    (ui, node)
}

fn clicking_run_streams_both_pipes_and_reports_the_exit_code() {
    if bash_missing() {
        return;
    }
    let (mut ui, node) = with_code("echo out\necho err >&2\nexit 3");
    assert_eq!(
        ui.get(&format!("code-run-{node}")).label.as_deref(),
        Some("Run")
    );
    ui.click(&format!("code-run-{node}"));
    let mut status = None;
    for _ in 0..200 {
        std::thread::sleep(Duration::from_millis(25));
        ui.cx.advance_clock(Duration::from_millis(50));
        redraw(&mut ui);
        status = ui
            .ids("code-status-")
            .first()
            .and_then(|id| ui.get(id).label)
            .filter(|l| l.starts_with("Exit"));
        if status.is_some() {
            break;
        }
    }
    assert_eq!(status.as_deref(), Some("Exit 3"));
    let mut lines: Vec<_> = ui
        .ids("code-line-")
        .iter()
        .filter_map(|id| ui.get(id).label)
        .collect();
    lines.sort();
    assert_eq!(lines, ["Process exited with code 3", "err", "out"]);
    assert_eq!(
        ui.get(&format!("code-run-{node}")).label.as_deref(),
        Some("Run")
    );
}

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

fn rich_output_shows_an_image_at_its_metadata_width_and_a_table_with_sortable_headers() {
    if bash_missing() {
        return;
    }
    let image = format!(
        r#"{{"data":{{"image/png":"{PNG}","text/plain":"fig"}},"metadata":{{"image/png":{{"width":40}}}}}}"#
    );
    let table = r#"{"data":{"application/vnd.dataresource+json":{"schema":{"fields":[{"name":"n","type":"integer"},{"name":"s"}]},"data":[{"n":2,"s":"b"},{"n":1,"s":"a"}]}}}"#;
    let (mut ui, node) = with_code(&format!(
        "printf '\\033]myelin;%s\\007\\n' '{image}' '{table}'"
    ));
    ui.click(&format!("code-run-{node}"));
    let mut found = (None, None);
    for _ in 0..200 {
        std::thread::sleep(Duration::from_millis(25));
        ui.cx.advance_clock(Duration::from_millis(50));
        redraw(&mut ui);
        found = (
            ui.ids("code-image-").first().cloned(),
            ui.ids("code-sort-").first().cloned(),
        );
        if found.0.is_some() && found.1.is_some() {
            break;
        }
    }
    let (Some(image), Some(sort)) = found else {
        panic!("rich output never rendered: {found:?}")
    };
    let b = ui.get(&image).bounds.expect("image bounds");
    assert_eq!(
        (
            b.size.width.as_f32().round(),
            b.size.height.as_f32().round()
        ),
        (40.0, 40.0)
    );
    assert!(
        ui.ids("code-line-").is_empty(),
        "rich items must not also render their text"
    );
    ui.click(&sort);
    redraw(&mut ui);
    assert_eq!(ui.get(&sort).label.as_deref(), Some("n"));
}

fn a_detached_output_reopened_from_bytes_renders_its_saved_content() {
    let (mut ui, node) = with_code("echo never run");
    let text = r#"{"language":"bash","dropped":0,"result":null,"items":[
        {"kind":"line","stream":"stdout","text":"kept line"},
        {"kind":"display","metadata":{},"data":{"application/vnd.dataresource+json":
            {"schema":{"fields":[{"name":"n"}]},"data":[{"n":1}]}}}]}"#;
    let output: RunOutput = serde_json::from_str(text).unwrap();
    let saved = ui
        .cx
        .update_window(ui.window, |root, _, cx| {
            root.downcast::<Editor>()
                .expect("root view")
                .update(cx, |ed, cx| {
                    ed.edit_canvas(cx, |doc, _| {
                        let layer = doc.layers()[0].id;
                        let frame = doc.blocks(layer)[0].id;
                        let card = BlockKind::CodeOutput {
                            source: OutputSource::Live {
                                frame,
                                node: node.parse().unwrap(),
                                placement: OutputPlacement::Attached,
                            },
                            sizing: Sizing::Automatic,
                        };
                        let rect = [660.0, 40.0, 320.0, 200.0];
                        let id = doc.add_block(layer, rect, card).unwrap();
                        assert!(doc.snapshot_output(id, rect, output.clone()));
                        doc.encode()
                    })
                })
        })
        .expect("window");

    let mut ui = open();
    ui.cx
        .update_window(ui.window, |root, _, cx| {
            root.downcast::<Editor>()
                .expect("root view")
                .update(cx, |ed, cx| {
                    ed.edit_canvas(cx, |doc, _| *doc = Document::load(&saved).unwrap())
                })
        })
        .expect("window");
    redraw(&mut ui);
    let lines: Vec<_> = ui
        .ids("code-line-")
        .iter()
        .filter_map(|id| ui.get(id).label)
        .collect();
    assert_eq!(lines, ["kept line"]);
    assert_eq!(ui.ids("code-sort-").len(), 1);
    assert!(ui.ids("code-output-").len() == 1);
}

fn edit<R>(
    ui: &mut Harness,
    f: impl FnOnce(&mut Document, &mut editor::session::Session) -> R,
) -> R {
    ui.cx
        .update_window(ui.window, |root, _, cx| {
            root.downcast::<Editor>()
                .expect("root view")
                .update(cx, |ed, cx| ed.edit_canvas(cx, f))
        })
        .expect("window")
}

fn wait_for_output(ui: &mut Harness) -> Vec<String> {
    for _ in 0..200 {
        std::thread::sleep(Duration::from_millis(25));
        ui.cx.advance_clock(Duration::from_millis(50));
        redraw(ui);
        let done = ui
            .ids("code-status-")
            .first()
            .and_then(|id| ui.get(id).label)
            .is_some_and(|l| l.starts_with("Done"));
        if done {
            break;
        }
    }
    let ids = ui.ids("code-line-");
    ids.iter().filter_map(|id| ui.get(id).label).collect()
}

fn running_a_cell_block_links_a_card_that_shows_live_and_saved_output() {
    if bash_missing() {
        return;
    }
    let mut ui = open();
    let (page, table) = edit(&mut ui, |doc, session| {
        session.flow.set_shaper(Rc::new(common::Mono));
        let layer = doc.add_layer();
        let page = doc
            .add_block(
                layer,
                [40.0, 40.0, 600.0, 400.0],
                BlockKind::Page(Page::custom()),
            )
            .expect("page");
        let bash = |id| Kind::Code {
            lang: "bash".into(),
            id,
        };
        doc.insert_node(page, 0, NodeData::plain(bash(None), "echo node"))
            .expect("node");
        doc.insert_table(page, 1, 1, 2).expect("table");
        let Kind::Table(t) = &doc.nodes(page)[1].kind else {
            panic!("table")
        };
        let col = t.columns[0].clone();
        for (row, script) in [(0, "echo first"), (1, "echo second")] {
            doc.edit_table_cell(page, 1, row, &col, 0..0, script);
            doc.set_table_cell_kind(page, 1, row, &col, 0, &bash(None));
        }
        doc.page_undo_boundary(page);
        (page, doc.nodes(page)[1].id)
    });
    redraw(&mut ui);
    let ids = |ui: &mut Harness| {
        edit(ui, |doc, _| {
            let Kind::Table(t) = &doc.nodes(page)[1].kind else {
                panic!("table")
            };
            t.code_blocks().map(|c| c.id).collect::<Vec<_>>()
        })
    };
    assert_eq!(ids(&mut ui), [None, None]);
    let run = format!("code-run-{table}-1-0-0");
    assert_eq!(ui.get(&run).label.as_deref(), Some("Run"));
    ui.click(&run);
    let mut lines = wait_for_output(&mut ui);
    // Every earlier block of the language runs with it, cells among them, in document order.
    lines.sort();
    assert_eq!(lines, ["first", "node", "second"]);

    let [None, Some(id)] = ids(&mut ui)[..] else {
        panic!("only the block that ran takes an id")
    };
    let (card, cards) = edit(&mut ui, |doc, _| {
        let layer = doc.layers()[0].id;
        let cards: Vec<_> = doc
            .blocks(layer)
            .iter()
            .filter_map(|b| match b.kind {
                BlockKind::CodeOutput {
                    source: OutputSource::Live { frame, node, .. },
                    ..
                } => Some((b.id, frame, node)),
                _ => None,
            })
            .collect();
        assert_eq!((cards[0].1, cards[0].2), (page, id));
        (cards[0].0, cards.len())
    });
    assert_eq!(cards, 1);
    let button = ui.get(&run).bounds.expect("run button");
    let output = ui.get(&format!("code-output-{card}")).bounds.expect("card");
    assert_eq!(
        output.origin.y, button.origin.y,
        "the card sits at the block's top"
    );

    // The id and the card are one undo step, and the script typed before them is not part of it.
    let blocks = |ui: &mut Harness| edit(ui, |doc, _| doc.blocks(doc.layers()[0].id).len());
    edit(&mut ui, |doc, _| assert!(doc.page_undo(page, false)));
    assert_eq!((ids(&mut ui), blocks(&mut ui)), (vec![None, None], 1));
    edit(&mut ui, |doc, _| assert!(doc.page_undo(page, true)));
    assert_eq!((ids(&mut ui), blocks(&mut ui)), (vec![None, Some(id)], 2));
    redraw(&mut ui);

    ui.click(&run);
    wait_for_output(&mut ui);
    assert_eq!(ids(&mut ui), [None, Some(id)], "a re-run keeps the id");
    assert_eq!(blocks(&mut ui), 2, "and the card");

    edit(&mut ui, |_, session| {
        session.selected = Some(ElementHandle::Block(card))
    });
    redraw(&mut ui);
    ui.click("detach");
    redraw(&mut ui);
    let saved = edit(&mut ui, |doc, _| doc.encode());
    let mut ui = open();
    edit(&mut ui, |doc, session| {
        session.flow.set_shaper(Rc::new(common::Mono));
        *doc = Document::load(&saved).unwrap();
    });
    redraw(&mut ui);
    let ids = ui.ids("code-line-");
    let mut lines: Vec<_> = ids.iter().filter_map(|id| ui.get(id).label).collect();
    lines.sort();
    assert_eq!(lines, ["first", "node", "second"]);
}

fn main() {
    run(&[
        (
            "running_a_cell_block_links_a_card_that_shows_live_and_saved_output",
            running_a_cell_block_links_a_card_that_shows_live_and_saved_output,
        ),
        (
            "a_detached_output_reopened_from_bytes_renders_its_saved_content",
            a_detached_output_reopened_from_bytes_renders_its_saved_content,
        ),
        (
            "clicking_run_streams_both_pipes_and_reports_the_exit_code",
            clicking_run_streams_both_pipes_and_reports_the_exit_code,
        ),
        (
            "rich_output_shows_an_image_at_its_metadata_width_and_a_table_with_sortable_headers",
            rich_output_shows_an_image_at_its_metadata_width_and_a_table_with_sortable_headers,
        ),
    ]);
}
