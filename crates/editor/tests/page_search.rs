mod common;

use common::{node, nodes};
use editor::blocks::page::{
    layout::CellRef,
    search::{At, Find, find_all, find_ci, find_in},
};
use myelin_core::{
    block::{BlockKind, Page},
    doc::Document,
    node::{Kind, Marks, Node, NodeData, Pos},
    table::Table,
};

fn page(items: &[(Kind, &str)]) -> Page {
    Page {
        nodes: nodes(items),
        ..Page::custom()
    }
}

#[test]
fn case_folding_maps_back_to_original_bytes() {
    assert_eq!(find_ci("Aa aA", "aa"), [0..2, 3..5]);
    // 'İ' lowercases to two chars; the match still ends on a char boundary of the original.
    let hay = "xİy";
    let m = find_ci(hay, "i\u{307}y");
    assert_eq!(m.len(), 1);
    assert_eq!(m[0], 1..hay.len());
    assert!(find_ci("abc", "").is_empty());
    assert_eq!(find_ci("aaaa", "aa"), [0..2, 2..4]);
}

#[test]
fn matches_the_text_of_nodes_and_never_a_kind_or_marker() {
    let marks = vec![
        (2, Marks::default()),
        (
            2,
            Marks {
                bold: true,
                ..Marks::default()
            },
        ),
        (2, Marks::default()),
    ];
    let bold = Node {
        marks,
        ..node(1, Kind::Para, "a bold z")
    };
    let mut p = page(&[
        (Kind::Heading(1), "My Title"),
        (Kind::Rule, ""),
        (
            Kind::Code {
                lang: "bold".into(),
                id: None,
            },
            "`co`de",
        ),
    ]);
    p.nodes.insert(1, bold);
    assert_eq!(
        find_in(&p, "title"),
        [At::Text {
            node: 0,
            range: 3..8
        }]
    );
    // a match spans the bold run
    assert_eq!(
        find_in(&p, "a b"),
        [At::Text {
            node: 1,
            range: 0..3
        }]
    );
    assert_eq!(
        find_in(&p, "co"),
        [At::Text {
            node: 3,
            range: 1..3
        }]
    );
    assert!(
        find_in(&p, "---").is_empty()
            && find_in(&p, "heading").is_empty()
            && find_in(&p, "bold").len() == 1
    );
}

#[test]
fn finds_in_table_cells_in_reading_order() {
    let t = Table {
        columns: vec!["a".into(), "b".into()],
        align: vec![Default::default(); 2],
        header: vec!["Name".into(), "Food".into()],
        rows: vec![
            vec!["Ann".into(), "Pear".into()],
            vec!["Bob".into(), "pear tart".into()],
        ],
        col_style: vec![Vec::new(); 2],
        ratios: Vec::new(),
        widths: Vec::new(),
        head: vec![0],
        cells: Vec::new(),
    };
    let mut p = page(&[
        (Kind::Para, "pear first"),
        (Kind::Para, "x"),
        (Kind::Para, "pear last"),
    ]);
    p.nodes[1] = node(1, Kind::Table(t.into()), "");
    let hits = find_in(&p, "pear");
    let cell = |row, col, range| At::Cell {
        cell: CellRef { node: 1, row, col },
        range,
    };
    assert_eq!(
        hits,
        [
            At::Text {
                node: 0,
                range: 0..4
            },
            cell(1, 1, 0..4),
            cell(2, 1, 0..4),
            At::Text {
                node: 2,
                range: 0..4
            }
        ]
    );
}

#[test]
fn find_steps_wraps_and_keeps_the_current_hit_through_edits() {
    let mut d = Document::new();
    let l = d.add_layer();
    let hidden = d.add_layer();
    let a = d
        .add_block(l, [0.0; 4], BlockKind::Page(Page::custom()))
        .unwrap();
    d.insert_node(a, 0, NodeData::plain(Kind::Para, "one two one"))
        .unwrap();
    let t = d
        .add_block(
            l,
            [0.0; 4],
            BlockKind::Text {
                text: "Another ONE".into(),
                size: 16.0,
                color: 0,
            },
        )
        .unwrap();
    let h = d
        .add_block(hidden, [0.0; 4], BlockKind::Page(Page::custom()))
        .unwrap();
    d.insert_node(h, 0, NodeData::plain(Kind::Para, "one"))
        .unwrap();
    d.set_visible(hidden, false);
    let hits = find_all(&d, " One ");
    assert_eq!(hits.iter().map(|h| h.block).collect::<Vec<_>>(), [a, a, t]);
    let mut f = Find {
        open: true,
        ..Find::default()
    };
    f.update(&d, "one");
    assert_eq!((f.hits.len(), f.cur, f.jump), (3, 0, true));
    f.step(true);
    assert_eq!(f.cur, 2);
    f.step(false);
    assert_eq!(f.cur, 0);
    f.step(false);
    // text typed before the current hit shifts its range but not its place in the list
    d.insert(a, Pos { node: 0, at: 0 }, "zero ", &Marks::default())
        .unwrap();
    f.update(&d, "one");
    assert_eq!(
        (f.cur, f.hits[1].at.clone()),
        (
            1,
            At::Text {
                node: 0,
                range: 13..16
            }
        )
    );
    f.update(&d, "two");
    assert_eq!((f.hits.len(), f.cur), (1, 0));
    f.close();
    assert!(f.hits.is_empty() && !f.open);
}
