mod common;

use common::*;
use migrate::What;
use myelin_core::{block::BlockKind, doc::Document};
use std::{sync::Arc, time::Instant};
use yrs::{Any, MapPrelim};

const PDF: u8 = 4;
const FLAG: u8 = 9;

/// A PDF with one empty page per size.
fn pdf(sizes: &[[u32; 2]]) -> Vec<u8> {
    pdf_with(sizes, "")
}

fn pdf_with(sizes: &[[u32; 2]], extra: &str) -> Vec<u8> {
    let kids: String = (0..sizes.len())
        .map(|i| format!("{} 0 R ", i + 3))
        .collect();
    let mut objects = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        format!("<</Type/Pages/Count {}/Kids[{kids}]>>", sizes.len()),
    ];
    objects.extend(
        (sizes.iter())
            .map(|[w, h]| format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 {w} {h}]{extra}>>")),
    );
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    let count = objects.len() + 1;
    out.extend(format!("xref\n0 {count}\n0000000000 65535 f \n").bytes());
    for offset in offsets {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    out.extend(
        format!("trailer\n<</Size {count}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").bytes(),
    );
    out
}

fn json(text: &str) -> Any {
    Any::from_json(text).unwrap()
}

fn frame(bytes: Vec<u8>, fields: Vec<(&'static str, Any)>) -> MapPrelim {
    let own = [("pdfData", Any::Buffer(Arc::from(bytes)))];
    element(PDF, 1, own.into_iter().chain(fields))
}

/// A flag at (3, 7) of a page, in page units.
fn pinned(n: u32, page: &str) -> MapPrelim {
    let anchor = format!(
        r#"{{"kind":"pdf","frameId":"{}","page":{page},"x":3,"y":7,"scaleX":1,"scaleY":1}}"#,
        uuid(1)
    );
    element(FLAG, n, [("pageAnchor", json(&anchor))])
}

/// Where Tauri's `buildPdfLayout` puts pages of these sizes, in layout units.
fn tauri_layout(sizes: &[[f64; 2]], horizontal: bool) -> Vec<[f64; 4]> {
    let across = sizes
        .iter()
        .map(|s| s[usize::from(horizontal)])
        .fold(0., f64::max);
    let mut along = 0.;
    sizes
        .iter()
        .map(|&[w, h]| {
            let at = if horizontal {
                [along, (across - h) / 2.]
            } else {
                [(across - w) / 2., along]
            };
            along += if horizontal { w } else { h } + 40.;
            [at[0], at[1], w, h]
        })
        .collect()
}

/// Each shown page's world rect, through the block's transform.
fn shown(doc: &Document) -> Vec<[f32; 4]> {
    let pdf = block(doc, 1);
    let affine = pdf.affine();
    (doc.pdf_pages(pdf.id).unwrap().iter())
        .map(|page| {
            let (rect, _) = doc.pdf_page_rect(pdf.id, page.id).unwrap();
            affine.map_or(rect, |a| a.bounds(rect))
        })
        .collect()
}

#[track_caller]
fn close(got: &[f32], want: &[f64]) {
    let near = |(g, w): (&f32, &f64)| (f64::from(*g) - w).abs() < 0.05;
    assert!(got.iter().zip(want).all(near), "{got:?} {want:?}");
}

#[test]
fn pages_and_anchors_show_where_tauri_had_them() {
    let order = r#"[{"kind":"pdf","originalIndex":2},{"kind":"blank","id":"b","size":{"w":900,"h":200}},
        {"kind":"pdf","originalIndex":0},{"kind":"blank","size":{"w":100,"h":1200}}]"#;
    // Display order above; original 1 (the widest) is removed.
    let sizes = [[500., 300.], [900., 200.], [600., 800.], [100., 1200.]];
    for horizontal in [false, true] {
        for (sx, sy) in [(1., 1.), (0.5, 2.), (-1.5, -0.75), (0., 1.)] {
            let layout = if horizontal { "horizontal" } else { "vertical" };
            let elements = vec![
                frame(
                    pdf(&[[600, 800], [1000, 400], [500, 300]]),
                    vec![
                        ("offsetX", Any::from(11.)),
                        ("offsetY", Any::from(-13.)),
                        ("scaleX", Any::from(sx)),
                        ("scaleY", Any::from(sy)),
                        ("pageOrder", json(order)),
                        ("pageOrderCustom", Any::from(true)),
                        ("pageLayout", Any::from(layout)),
                    ],
                ),
                pinned(2, "2"),
                pinned(3, r#""b""#),
                pinned(4, "0"),
                pinned(5, "1"),
            ];
            let (doc, report) = convert(elements);
            let scale = [f64::max(f64::abs(sx), 0.001), f64::max(f64::abs(sy), 0.001)];
            let want: Vec<[f64; 4]> = tauri_layout(&sizes, horizontal)
                .iter()
                .map(|[x, y, w, h]| {
                    [
                        11. + x * scale[0],
                        -13. + y * scale[1],
                        w * scale[0],
                        h * scale[1],
                    ]
                })
                .collect();
            let got = shown(&doc);
            assert_eq!(got.len(), want.len());
            got.iter().zip(&want).for_each(|(g, w)| close(g, w));
            for (flag, page) in [(2, 0), (3, 1), (4, 2)] {
                let rect = block(&doc, flag).rect;
                let [x, y, ..] = want[page];
                close(&rect[..2], &[x + 3. * scale[0], y + 7. * scale[1]]);
                assert!(block(&doc, flag).anchor.is_some());
            }
            assert!(block(&doc, 5).anchor.is_none());
            let gone = report
                .notes
                .iter()
                .filter(|n| n.what == What::AnchorTargetGone);
            assert_eq!(gone.map(|n| n.element).collect::<Vec<_>>(), [Some(id(5))]);
        }
    }
}

fn page_count(order: &str, custom: bool) -> usize {
    let (doc, _) = convert(vec![frame(
        pdf(&[[600, 800]; 3]),
        vec![
            ("pageOrder", json(order)),
            ("pageOrderCustom", Any::from(custom)),
        ],
    )]);
    shown(&doc).len()
}

#[test]
fn a_broken_order_is_reset_as_tauri_resets_it() {
    let blank = r#"{"kind":"blank","size":{"w":1,"h":1}}"#;
    let page = |i| format!(r#"{{"kind":"pdf","originalIndex":{i}}}"#);
    let missing = format!("[{blank},{},{}]", page(0), page(1));
    assert_eq!(page_count(&missing, false), 3);
    assert_eq!(page_count(&missing, true), 3);
    let twice = format!("[{blank},{blank},{},{}]", page(1), page(1));
    assert_eq!(page_count(&twice, true), 3);
    assert_eq!(page_count("[]", true), 3);
    assert_eq!(page_count(&format!("[{blank}]"), true), 1);
    assert_eq!(
        page_count(&format!(r#"[{blank},{blank},{{"kind":"x"}}]"#), true),
        2
    );
}

#[test]
fn a_blank_without_a_usable_size_takes_the_default_page() {
    let order = r#"[{"kind":"pdf","originalIndex":0},{"kind":"blank","size":{"w":-1,"h":2}}]"#;
    let (doc, _) = convert(vec![frame(
        pdf(&[[680, 100]]),
        vec![
            ("pageOrder", json(order)),
            ("pageOrderCustom", Any::from(true)),
        ],
    )]);
    close(&shown(&doc)[1], &[0., 140., 680., 880.]);
}

#[test]
fn page_sizes_come_from_the_file_when_the_stored_ones_do_not_fit_it() {
    let placeholder = json(r#"[{"w":680,"h":880}]"#);
    let (doc, _) = convert(vec![frame(
        pdf(&[[600, 800], [300, 400]]),
        vec![("pageSizes", placeholder)],
    )]);
    let BlockKind::Pdf { pages, .. } = &block(&doc, 1).kind else {
        panic!()
    };
    assert_eq!(pages, &[[600., 800.], [300., 400.]]);
}

#[test]
fn a_pdf_in_larger_units_keeps_its_size() {
    let bytes = pdf_with(&[[300, 400]], "/UserUnit 2");
    let (doc, _) = verified(vec![frame(bytes, Vec::new())], &Files::default());
    let BlockKind::Pdf { pages, .. } = &block(&doc, 1).kind else {
        panic!()
    };
    assert_eq!(pages, &[[600., 800.]]);
}

#[test]
fn a_missing_file_keeps_the_pdf_only_with_stored_sizes() {
    let reference = [b"\0myelin-media:".as_slice(), &[b'a'; 64]].concat();
    let sizes = json(r#"[{"w":600,"h":800},{"w":600,"h":800}]"#);
    let (doc, report) = convert(vec![frame(reference.clone(), vec![("pageSizes", sizes)])]);
    assert_eq!(shown(&doc).len(), 2);
    assert!(report.notes.iter().any(|n| n.what == What::MissingMedia));

    let (doc, report) = convert(vec![frame(reference, Vec::new())]);
    assert!(doc.find_block(id(1)).is_none());
    let skipped = What::Unreadable("size of missing media");
    assert!(report.notes.iter().any(|n| n.what == skipped));
}

#[test]
fn a_long_pdf_arranges_quickly() {
    let bytes = pdf(&[[612, 792]; 500]);
    let started = Instant::now();
    let (doc, report) = convert(vec![frame(bytes.clone(), Vec::new()), pinned(2, "499")]);
    let plain = started.elapsed();
    assert_eq!(shown(&doc).len(), 500);
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    let reversed: Vec<_> = (0..500)
        .rev()
        .map(|i| format!(r#"{{"kind":"pdf","originalIndex":{i}}}"#))
        .collect();
    let order = json(&format!("[{}]", reversed.join(",")));
    let started = Instant::now();
    convert(vec![frame(bytes, vec![("pageOrder", order)])]);
    println!("500 pages: {plain:?}, reversed {:?}", started.elapsed());
    assert!(plain.as_secs_f64() < 1., "{plain:?}");
}
