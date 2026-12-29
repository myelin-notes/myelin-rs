mod common;

use common::{Files, block, uuid};
use migrate::from_json;
use myelin_core::{
    block::BlockKind,
    doc::{CanvasPattern, Document},
    node::Kind,
};
use serde_json::{Value, json};

const PNG: &str = "data:image/png;base64,iVBORw0KGgo=";

fn note(style: Value, elements: Value) -> Document {
    let note = json!({ "version": 1, "canvasStyle": style, "elements": elements });
    from_json(&note, &Files::default()).unwrap()
}

#[test]
fn an_old_export_keeps_its_text_marks_page_and_pictures() {
    let marked = json!([{ "type": "textStyle", "attrs": { "bold": true } }]);
    let d = note(
        json!({ "pattern": "dots", "image": { "src": PNG, "width": 10, "height": 10 } }),
        json!([
            { "type": 1, "uuid": uuid(1), "offsetX": 64, "offsetY": 8, "scaleX": 1, "scaleY": 1,
              "text": "{title}", "color": "#64748b", "fontSize": 24, "boxWidth": 300, "boxHeight": 40,
              "pageAnchor": null,
              "richText": { "type": "doc", "content": [{ "type": "text", "text": "{title}", "marks": marked }] } },
            { "type": 3, "uuid": uuid(2), "offsetX": 0, "offsetY": 0, "contentFormat": 3,
              "content": { "type": "doc", "content": [
                  { "type": "heading", "attrs": { "level": 2 }, "content": [
                      { "type": "text", "text": "😀 one " },
                      { "type": "text", "text": "two", "marks": [{ "type": "bold" }] },
                  ] },
                  { "type": "mathBlock", "content": [{ "type": "text", "text": "x^2" }] },
              ] } },
            { "uuid": "no type" },
        ]),
    );
    let BlockKind::Text { text, .. } = &block(&d, 1).kind else {
        panic!("a text box");
    };
    assert_eq!(text, "{title}");
    assert!(d.text_block_runs(common::id(1)).unwrap()[0].1.bold);
    let nodes = d.nodes(common::id(2));
    assert_eq!(nodes[0].kind, Kind::Heading(2));
    assert_eq!(nodes[0].text, "😀 one two");
    assert_eq!(nodes[0].data().runs()[1].0, 3);
    assert_eq!(d.canvas_style().pattern, Some(CanvasPattern::Dots));
    let tile = d.canvas_style().tile.flatten().expect("the background");
    assert!(d.blobs.get(&tile.blob).is_some());
}

#[test]
fn a_background_that_is_no_picture_leaves_the_device_its_own() {
    let image = json!({ "src": "https://example.com/tile.png", "width": 10, "height": 10 });
    let d = note(json!({ "image": image }), json!([]));
    assert_eq!(d.canvas_style().tile, None);
}

#[test]
fn a_newer_or_broken_file_is_refused() {
    let read = |v: Value| from_json(&v, &Files::default()).err();
    assert!(read(json!({ "version": 2, "elements": [] })).is_some());
    assert!(read(json!({ "version": 1 })).is_some());
}
