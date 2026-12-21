//! pdf-scale [trials] [PDFSxPAGESxINKS]
use super::workload::{Record, Replicas, header, list, visible};
use myelin_core::{
    block::{BlockKind, Id},
    doc::{Document, ElementHandle, LayerId},
    stroke::{self, Geometry},
};
use std::time::Instant;

fn line(x: f32, y: f32) -> Vec<[u32; 2]> {
    (0..12)
        .map(|j| stroke::pack([x + j as f32 * 2., y, 1.], 1, j != 0))
        .collect()
}

struct Fixture {
    snapshot: Vec<u8>,
    layer: LayerId,
    frames: Vec<Id>,
    pages: Vec<Vec<Id>>,
    /// PDF, page, UUID and the world position of the first sample.
    inks: Vec<(usize, usize, Id, [f32; 2])>,
    free: Id,
}

fn build(pdfs: usize, page_count: usize, total: usize) -> Fixture {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let blob = doc.blobs.insert(b"pdf-scale".as_slice().into());
    let (mut frames, mut pages) = (Vec::new(), Vec::new());
    for f in 0..pdfs {
        let frame = doc
            .add_block(
                layer,
                [f as f32 * 600., 0., 500., 700.],
                BlockKind::Pdf {
                    blob: blob.clone(),
                    pages: vec![[500., 700.]; page_count],
                },
            )
            .unwrap();
        frames.push(frame);
        pages.push(
            doc.pdf_pages(frame)
                .unwrap()
                .iter()
                .map(|p| p.id)
                .collect::<Vec<_>>(),
        );
    }
    let inks = (0..total)
        .map(|i| {
            let (f, p, k) = (i % pdfs, (i / pdfs) % page_count, i / (pdfs * page_count));
            let ([x, y, _, _], _) = doc.pdf_page_rect(frames[f], pages[f][p]).unwrap();
            let at = [
                x + 10. + (k % 10) as f32 * 40.,
                y + 10. + (k / 10) as f32 * 6.,
            ];
            let world = Geometry::Packed(line(at[0], at[1]));
            match doc.add_pdf_ink(frames[f], pages[f][p], layer, &world) {
                Some(ElementHandle::Ink { id, .. }) => (f, p, id, at),
                other => panic!("{other:?}"),
            }
        })
        .collect();
    doc.add_stroke(layer, &line(-500., 0.));
    let free = doc.stroke_id(layer, 0).unwrap();
    assert_eq!(visible(&doc).ink.len(), total + 1);
    Fixture {
        snapshot: doc.encode(),
        layer,
        frames,
        pages,
        inks,
        free,
    }
}

fn config(pdfs: usize, page_count: usize, total: usize, trials: usize) -> [f64; 2] {
    assert!(page_count >= 3 && total >= 2 * pdfs);
    let started = Instant::now();
    let f = build(pdfs, page_count, total);
    eprintln!(
        "pdf-scale {pdfs}x{page_count}x{total}: built in {:.0} ms",
        super::ms(started)
    );
    let n = total + 1;
    let frame = f.frames[0];
    // The first ink on PDF 0 sits on page 0, the second on page 1.
    let erased = f.inks[0];
    let released = f.inks[pdfs];
    assert_eq!((erased.0, erased.1, released.0), (0, 0, 0));
    let on = |pdf, page| f.inks.iter().filter(|i| i.0 == pdf && i.1 == page).count();
    let mut record = Record::default();
    for trial in 0..trials {
        let mut r = Replicas::new(&f.snapshot, trial == 0);
        r.step(&mut record, "resize_frame", n, |doc| {
            let block = ElementHandle::Block(frame);
            assert!(doc.set_rect(&block, [0., 0., 750., 1050.]).is_some());
        });
        r.step(&mut record, "reorder_page", n, |doc| {
            assert!(doc.move_pdf_page(frame, f.pages[0][2], 0));
        });
        r.step(&mut record, "attach_one", n, |doc| {
            let index = doc
                .layers()
                .iter()
                .find(|l| l.id == f.layer)
                .unwrap()
                .stroke_index(f.free)
                .unwrap();
            let stroke = ElementHandle::Stroke {
                layer: f.layer,
                index,
            };
            assert!(
                doc.anchor_ink_to_pdf(&stroke, frame, f.pages[0][1])
                    .is_some()
            );
        });
        r.step(&mut record, "release_one", n, |doc| {
            let ink = ElementHandle::Ink {
                page: frame,
                id: released.2,
            };
            assert!(doc.unanchor(&ink).is_some());
        });
        r.step(&mut record, "precise_erase_one", n + 1, |doc| {
            // The erased ink's page moved and grew with the two steps above.
            let ([x, y, _, _], scale) = doc.pdf_page_rect(frame, f.pages[0][erased.1]).unwrap();
            // Page 0 of frame 0 started at the origin, so the authored world point is page-local.
            let [ox, oy] = erased.3;
            let at = [x + (ox + 11.) * scale, y + oy * scale];
            assert!(doc.cut_registered_ink(frame, erased.2, &[(at, 2. * scale)]));
        });
        // Ink on a removed page stays visible through the fallback path.
        r.step(&mut record, "remove_page", n + 1, |doc| {
            assert!(doc.remove_pdf_page(frame, f.pages[0][1]));
        });
        // Frame deletion removes resolved annotations only: page 1 ink (and the attached stroke) survives.
        // Of frame 0's ink, one left by release and one arrived by attach, both on page 1; erase added one.
        let on_frame = f.inks.iter().filter(|i| i.0 == 0).count() + 1;
        let survivors = on(0, 1);
        let after = n + 1 - (on_frame - survivors);
        r.step(&mut record, "delete_frame", after, |doc| {
            doc.remove_block(frame);
        });
        r.step(&mut record, "undo_delete_frame", n + 1, |doc| {
            assert!(doc.canvas_undo(false));
        });
        r.finish(n + 1);
    }
    record.print(&format!("{pdfs},{page_count},{total}"));
    ["resize_frame", "reorder_page"].map(|step| record.delta(step))
}

pub fn run(args: &[String]) {
    let trials = args.get(2).map_or(3, |v| v.parse().unwrap());
    header("pdfs,pages_per_pdf,inks");
    let mut deltas: Vec<[f64; 2]> = Vec::new();
    for size in list(args, 3, "4x10x40,4x10x1000,4x100x1000,4x10x4000,4x100x4000") {
        let [pdfs, pages, inks] = size
            .split('x')
            .map(|v| v.parse().unwrap())
            .collect::<Vec<usize>>()[..]
        else {
            panic!("{size}");
        };
        deltas.push(config(pdfs, pages, inks, trials));
    }
    // Clock and client varints differ by a few bytes; an ink record is far larger.
    for delta in &deltas {
        for k in 0..2 {
            assert!((delta[k] - deltas[0][k]).abs() <= 16., "{deltas:?}");
        }
    }
}
