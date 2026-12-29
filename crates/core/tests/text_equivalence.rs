use myelin_core::{
    block::Id,
    doc::Document,
    node::{MarkEdit, Pos},
};

fn load(file: &str) -> Document {
    let dir =
        std::env::var_os("MYELIN_TEXT_EXCHANGE").expect("run yarn test text-equivalence first");
    Document::load(&std::fs::read(std::path::Path::new(&dir).join(file)).unwrap()).unwrap()
}

fn id(suffix: u128) -> Id {
    Id::from_u128(0x00000000_0000_4000_8000_000000000000 | suffix)
}

fn at(d: &Document) -> usize {
    d.page_slots(id(0x20))
        .iter()
        .find(|s| s.id == id(0x41))
        .unwrap()
        .spot
        .unwrap()
        .at
}

#[test]
#[ignore = "requires Tauri text exchange snapshots"]
fn utf16_spots_resolve_in_native_byte_offsets_after_formatting() {
    let mut d = load("astral.myelin");
    assert_eq!(at(&d), "🪴界zwölf 数 ".len());
    d.set_marks(
        id(0x20),
        Pos { node: 0, at: 0 },
        Pos { node: 0, at: 23 },
        &MarkEdit::Bold(true),
    )
    .unwrap();
    assert_eq!(at(&Document::load(&d.encode()).unwrap()), 18);
}

#[test]
#[ignore = "requires Tauri text exchange snapshots"]
fn titled_link_preserves_ink_and_block_spots() {
    let d = load("title.myelin");
    let node = &d.nodes(id(0x20))[0];
    assert_eq!(node.text, "zwölf 数 words");
    assert_eq!(node.marks[0].1.extra().title.as_deref(), Some("word"));
    let slots = d.page_slots(id(0x20));
    let positions = [0x11, 0x12, 0x41, 0x44].map(|key| {
        slots
            .iter()
            .find(|s| s.id == id(key))
            .unwrap()
            .spot
            .unwrap()
            .at
    });
    assert_eq!(positions, [11; 4]);
}

#[test]
#[ignore = "requires Tauri text exchange snapshots"]
fn changing_href_preserves_title() {
    let d = load("href.myelin");
    let marks = d
        .nodes(id(0x20))
        .iter()
        .flat_map(|node| &node.marks)
        .find(|(_, m)| m.link() == Some("https://example.com"))
        .unwrap();
    assert_eq!(marks.1.extra().title.as_deref(), Some("A"));
}

#[test]
#[ignore = "requires Tauri text exchange snapshots"]
fn measured_aspect_survives_reopening() {
    let d = load("aspect.myelin");
    let n = d.nodes(id(0x20)).iter().find(|n| n.id == id(0xb)).unwrap();
    let myelin_core::node::Kind::Figure { aspect, .. } = &n.kind else {
        panic!("missing figure")
    };
    assert_eq!(*aspect, Some(1.25));
}
