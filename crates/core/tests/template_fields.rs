mod common;

use common::new_page;
use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Document, ElementHandle},
    node::{Kind, MarkEdit, NodeData, Pos},
    repository::{Node, NodeKind, note_json},
    table::{CellData, Table},
};

fn value(name: &str) -> Option<String> {
    match name {
        "title" => Some("Übung {date} {title}".into()),
        "date" => Some("July 10".into()),
        "folder" => Some(String::new()),
        _ => None,
    }
}

fn text(d: &Document, id: BlockId) -> String {
    match &d.find_block(id).unwrap().1.kind {
        BlockKind::Text { text, .. } => text.clone(),
        BlockKind::Flag { label, .. } => label.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn fields_fill_once_everywhere_past_locks_and_keep_their_marks() {
    let (mut d, page) = new_page(&["é {title} and {cost} {{date}} {date"]);
    let layer = d.layers()[0].id;
    let bold = MarkEdit::Bold(true);
    // `é ` is three bytes, so this is `{title}` alone.
    d.set_marks(page, Pos { node: 0, at: 3 }, Pos { node: 0, at: 10 }, &bold);
    let end = d.nodes(page)[0].text.len();
    d.insert_object(page, Pos { node: 0, at: end }, "x_{date}")
        .unwrap();
    let code = Kind::Code {
        lang: "py".into(),
        id: None,
    };
    d.insert_node(page, 1, NodeData::plain(code, "f'{date}'"))
        .unwrap();
    let table = Table {
        columns: vec!["a".into()],
        align: vec![Default::default()],
        header: vec!["{title}".into()],
        rows: vec![vec!["{date}".into()]],
        col_style: vec![Default::default()],
        cells: vec![CellData::new(1, 0)],
        ..Table::default()
    };
    d.insert_node(page, 2, NodeData::new(Kind::Table(Box::new(table))))
        .unwrap();
    let kind = BlockKind::Text {
        text: "{date}{folder}|{other}".into(),
        size: 16.0,
        color: 0,
    };
    let boxed = d.add_block(layer, [0.0, 0.0, 100.0, 20.0], kind).unwrap();
    d.format_text_block(boxed, 0..6, &bold);
    let kind = BlockKind::Flag {
        type_id: "x".into(),
        label: "Due {date}".into(),
    };
    let flag = d.add_block(layer, [1.0, 2.0, 0.0, 0.0], kind).unwrap();
    for id in [page, boxed, flag] {
        assert!(d.set_locked(&ElementHandle::Block(id), true));
    }

    assert_eq!(d.fill_fields(value), 9);
    for d in [&d, &Document::load(&d.encode()).unwrap()] {
        let nodes = d.nodes(page);
        let title = "Übung {date} {title}";
        assert!(
            nodes[0]
                .text
                .starts_with(&format!("é {title} and {{cost}} {{July 10}} {{date")),
            "{:?}",
            nodes[0].text
        );
        let runs = nodes[0].data().runs();
        assert_eq!((runs[0].0, runs[0].1.bold), (3, false));
        assert_eq!((runs[1].0, runs[1].1.bold), (title.len(), true));
        assert_eq!(nodes[0].objects[0].1.as_str(), "x_July 10");
        assert_eq!(nodes[1].text, "f'July 10'");
        let Kind::Table(table) = &nodes[2].kind else {
            panic!("a table");
        };
        assert_eq!(table.header, [title]);
        assert_eq!(table.rows, [["July 10"]]);
        assert_eq!(text(d, boxed), "July 10|{other}");
        let runs = d.text_block_runs(boxed).unwrap();
        assert_eq!((runs[0].0.as_str(), runs[0].1.bold), ("July 10", true));
        assert_eq!(text(d, flag), "Due July 10");
        assert_eq!(d.locked_elements().len(), 3);
    }
}

#[test]
fn a_note_survives_its_json_file_with_its_media() {
    let (mut d, page) = new_page(&["hello"]);
    let layer = d.layers()[0].id;
    let blob = d.blobs.insert(b"picture".to_vec().into());
    let image = myelin_core::block::ImageBlock {
        blob: blob.clone(),
        source_size: [4, 2],
        crop: [0.0, 0.0, 4.0, 2.0],
        source_url: None,
    };
    d.add_block(layer, [0.0, 0.0, 4.0, 2.0], BlockKind::Image(image));
    d.blobs.insert(b"unused".to_vec().into());
    let node = Node::new("n", "Lab", NodeKind::File, 7);

    let mut json: serde_json::Value =
        serde_json::from_slice(&note_json::write(&node, &d).unwrap()).unwrap();
    assert_eq!(json["name"], "Lab");
    assert_eq!(json["media"].as_object().unwrap().len(), 1);
    let read = note_json::read(&json).unwrap();
    assert_eq!(read.encode(), d.encode());
    assert_eq!(read.nodes(page)[0].text, "hello");
    assert_eq!(read.blobs.get(&blob).as_deref(), Some(&b"picture"[..]));

    json["version"] = 3.into();
    assert!(note_json::read(&json).is_err());
}
