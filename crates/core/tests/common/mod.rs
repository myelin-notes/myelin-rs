#![allow(dead_code)]
use myelin_core::{
    block::{BlockId, BlockKind, Page, Preset},
    doc::Document,
    node::{Kind, Marks, NodeData},
};

pub const KEYS: [&str; 10] = [
    "12345678-9abc-4def-8123-000000000000",
    "12345678-9abc-4def-8123-000000000001",
    "12345678-9abc-4def-8123-000000000002",
    "12345678-9abc-4def-8123-000000000003",
    "12345678-9abc-4def-8123-000000000004",
    "12345678-9abc-4def-8123-000000000005",
    "12345678-9abc-4def-8123-000000000006",
    "12345678-9abc-4def-8123-000000000007",
    "12345678-9abc-4def-8123-000000000008",
    "12345678-9abc-4def-8123-000000000009",
];

/// The 33-byte order marker; the token doubles as the record's `placement`.
pub fn marker(id: &str, token: u8) -> (yrs::Any, yrs::Any) {
    let id: u128 = u128::from_str_radix(&id.replace('-', ""), 16).unwrap();
    let token = [token; 16];
    let mut bytes = vec![1];
    bytes.extend(id.to_be_bytes());
    bytes.extend(token);
    (
        yrs::Any::Buffer(bytes.into()),
        yrs::Any::Buffer(token.as_slice().into()),
    )
}

/// A hand-authored page's `nodes` records and `nodeOrder` markers.
pub fn node_containers(
    nodes: Vec<(&str, Vec<(String, yrs::In)>)>,
) -> (yrs::MapPrelim, yrs::ArrayPrelim) {
    let mut order = Vec::new();
    let records: Vec<_> = nodes
        .into_iter()
        .enumerate()
        .map(|(i, (id, mut fields))| {
            if id.parse::<BlockId>().is_ok() {
                let (marker, token) = marker(id, i as u8 + 1);
                order.push(yrs::In::from(marker));
                fields.push(("placement".into(), yrs::In::from(token)));
            }
            (
                id.to_string(),
                yrs::In::from(yrs::MapPrelim::from_iter(fields)),
            )
        })
        .collect();
    (
        yrs::MapPrelim::from_iter(records),
        order.into_iter().collect(),
    )
}

pub fn page(d: &Document, id: BlockId) -> Page {
    match &d.find_block(id).unwrap().1.kind {
        BlockKind::Page(p) => p.clone(),
        k => panic!("{k:?}"),
    }
}

pub fn new_page(paras: &[&str]) -> (Document, BlockId) {
    let mut d = Document::new();
    let l = d.add_layer();
    let id = d
        .add_block(
            l,
            [0.0, 0.0, 794.0, 1123.0],
            BlockKind::Page(Page::preset(Preset::A4)),
        )
        .unwrap();
    for (i, p) in paras.iter().enumerate() {
        d.insert_node(id, i, NodeData::plain(Kind::Para, p))
            .unwrap();
    }
    (d, id)
}

pub fn pair(paras: &[&str]) -> (Document, Document, BlockId) {
    let (a, id) = new_page(paras);
    let mut b = Document::new();
    b.apply_snapshot(&a.encode()).unwrap();
    (a, b, id)
}

pub fn sync(a: &mut Document, b: &mut Document) {
    let (ua, ub) = (a.encode(), b.encode());
    a.apply_snapshot(&ub).unwrap();
    b.apply_snapshot(&ua).unwrap();
}

pub fn texts(d: &Document, id: BlockId) -> Vec<String> {
    d.nodes(id).iter().map(|n| n.text.clone()).collect()
}

/// Everything a replica must agree on: ids and revs differ legitimately.
pub type Shape = Vec<(Kind, String, Vec<(usize, Marks)>)>;

pub fn shape(d: &Document, id: BlockId) -> Shape {
    d.nodes(id)
        .iter()
        .map(|n| (n.kind.clone(), n.text.clone(), n.marks.clone()))
        .collect()
}

pub fn bold() -> Marks {
    Marks {
        bold: true,
        ..Marks::default()
    }
}

pub fn italic() -> Marks {
    Marks {
        italic: true,
        ..Marks::default()
    }
}
