//! page-heavy [trials] [PAGESxINKS_PER_PAGE]
use super::workload::{Record, Replicas, header, list, visible};
use myelin_core::{
    block::{BlockKind, Id, Page},
    doc::{Document, ElementHandle, LayerId},
    node::{Kind, NodeData},
    stroke,
};
use std::time::Instant;

/// World points of ink `i` on the page whose left edge is `x`.
fn line(x: f32, i: usize) -> Vec<[u32; 2]> {
    let (x, y) = (x + (i % 10) as f32 * 40. + 10., (i / 10) as f32 * 6. + 10.);
    (0..12)
        .map(|j| stroke::pack([x + j as f32 * 2., y, 1.], 1, j != 0))
        .collect()
}

struct Fixture {
    snapshot: Vec<u8>,
    layer: LayerId,
    pages: Vec<Id>,
    inks: Vec<Vec<Id>>,
}

fn build(backing: &str, pages: usize, per_page: usize) -> Fixture {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let mut ids = Vec::new();
    let mut inks = Vec::new();
    for p in 0..pages {
        let x = p as f32 * 600.;
        let page = doc
            .add_block(layer, [x, 0., 500., 800.], BlockKind::Page(Page::custom()))
            .unwrap();
        doc.insert_node(page, 0, NodeData::plain(Kind::Para, "page"))
            .unwrap();
        ids.push(page);
        inks.push(
            (0..per_page)
                .map(|i| {
                    // Converted ink keeps its packed free-stroke backing; authored ink has a page home.
                    let handle = if backing == "converted" {
                        doc.add_stroke(layer, &line(x, i));
                        let stroke = ElementHandle::Stroke { layer, index: 0 };
                        doc.anchor(&stroke, page, 0, [0.; 2], false)
                    } else {
                        doc.add_anchored_stroke(page, &line(x, i), 0, [0.; 2], false, 0.)
                    };
                    match handle {
                        Some(ElementHandle::Ink { id, .. }) => id,
                        other => panic!("{other:?}"),
                    }
                })
                .collect(),
        );
    }
    assert_eq!(visible(&doc).ink.len(), pages * per_page);
    Fixture {
        snapshot: doc.encode(),
        layer,
        pages: ids,
        inks,
    }
}

fn config(backing: &str, pages: usize, per_page: usize, trials: usize) {
    assert!(pages >= 3 && per_page >= 1);
    let started = Instant::now();
    let f = build(backing, pages, per_page);
    eprintln!(
        "page-heavy {backing} {pages}x{per_page}: built in {:.0} ms",
        super::ms(started)
    );
    let n = pages * per_page;
    let mid = per_page / 2;
    let mut record = Record::default();
    for trial in 0..trials {
        let mut r = Replicas::new(&f.snapshot, trial == 0);
        r.step(&mut record, "reanchor_one", n, |doc| {
            let ink = ElementHandle::Ink {
                page: f.pages[0],
                id: f.inks[0][mid],
            };
            assert!(doc.anchor(&ink, f.pages[1], 0, [0.; 2], false).is_some());
        });
        r.step(&mut record, "release_one", n, |doc| {
            let ink = ElementHandle::Ink {
                page: f.pages[1],
                id: f.inks[0][mid],
            };
            assert!(doc.unanchor(&ink).is_some());
            assert!(
                doc.layers()
                    .iter()
                    .any(|l| l.id == f.layer && l.stroke_index(f.inks[0][mid]).is_some())
            );
        });
        r.step(&mut record, "precise_erase_one", n + 1, |doc| {
            let x = 600. * 2. + (mid % 10) as f32 * 40. + 21.;
            let y = (mid / 10) as f32 * 6. + 10.;
            assert!(doc.cut_registered_ink(f.pages[2], f.inks[2][mid], &[([x, y], 2.)]));
        });
        // Page 2 gained one piece from the erase.
        let after = n + 1 - (per_page + 1);
        r.step(&mut record, "delete_page", after, |doc| {
            doc.remove_block(f.pages[2]);
        });
        r.finish(after);
        // Not asserted equal: undo currently restores the attachment only on the undoing replica.
        r.step(&mut record, "probe_undo_delete_page", n + 1, |doc| {
            assert!(doc.canvas_undo(false));
        });
        if trial == 0 {
            let diverged = r.diverged(n + 1);
            eprintln!(
                "page-heavy {backing} {pages}x{per_page}: UNDO DIVERGENCE {diverged} UUIDs"
            );
        }
    }
    record.print(&format!("{backing},{pages},{per_page},{n}"));
}

pub fn run(args: &[String]) {
    let trials = args.get(2).map_or(3, |v| v.parse().unwrap());
    header("backing,pages,inks_per_page,inks");
    for backing in ["authored", "converted"] {
        for size in list(args, 3, "10x100,100x100,10x1000") {
            let (pages, per_page) = size.split_once('x').unwrap();
            config(
                backing,
                pages.parse().unwrap(),
                per_page.parse().unwrap(),
                trials,
            );
        }
    }
}
