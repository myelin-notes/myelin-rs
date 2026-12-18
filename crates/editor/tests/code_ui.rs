mod common;

use std::{rc::Rc, time::Duration};

use editor::Editor;
use gpui::AppContext as _;
use myelin_core::{
    block::{BlockKind, Page},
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

fn main() {
    run(&[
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
