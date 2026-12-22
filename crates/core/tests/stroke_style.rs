mod common;

use std::sync::Arc;

use common::sync;
use myelin_core::{
    block::{BlockKind, Id, Page},
    doc::{Document, ElementHandle, HistoryResult, LayerId},
    stroke::{self, Body, Geometry, InputSample, P3, REFERENCE_WIDTH, Style},
};
use yrs::{Any, Array, Doc, Map, Out, ReadTxn, Transact, Update, updates::decoder::Decode};

fn style(width: f32) -> Style {
    Style {
        width,
        pressure: true,
        dashed: false,
        streamline_px: 3.0,
        zoom: 1.0,
        scale: 1.0,
        map: None,
        pipeline: stroke::PIPELINE,
    }
}

/// A horizontal pen record of constant authored radius `width / 2`.
fn record(style: Style, from: [f32; 2], length: f32) -> stroke::Encoded {
    let r = REFERENCE_WIDTH / 2.0;
    let points: Vec<P3> = (0..=10)
        .map(|i| [from[0] + length * i as f32 / 10.0, from[1], r])
        .collect();
    let samples: Vec<_> = points
        .iter()
        .map(|p| InputSample {
            pos: [p[0], p[1]],
            pressure: 0.5,
        })
        .collect();
    let line = stroke::from_pen_points(&points, 3, None).unwrap();
    stroke::encode_record(Some(style), &line, &samples)
}

fn canvas(style: Style) -> (Document, LayerId, ElementHandle) {
    let mut d = Document::new();
    let layer = d.add_layer();
    d.add_stroke_geometry(layer, &record(style, [0., 0.], 200.))
        .unwrap();
    (d, layer, ElementHandle::Stroke { layer, index: 0 })
}

fn at(layer: LayerId, index: u32) -> ElementHandle {
    ElementHandle::Stroke { layer, index }
}

fn radii(d: &Document, layer: LayerId, index: u32) -> Vec<f32> {
    d.display_stroke(layer, index)
        .unwrap()
        .samples()
        .map(|s| s.point[2])
        .collect()
}

fn thicknesses(d: &Document, layer: LayerId) -> Vec<f32> {
    let n = d.layers().iter().find(|l| l.id == layer).unwrap().strokes();
    (0..n)
        .map(|i| d.ink_thickness(&at(layer, i)).unwrap())
        .collect()
}

fn count(d: &Document) -> u32 {
    d.layers()[0].strokes()
}

#[test]
fn thickness_is_a_register_over_the_stored_centreline() {
    let (mut d, layer, ink) = canvas(style(4.));
    let line = d.stroke_geometry(layer, 0).unwrap();
    let bounds = d.layers()[0].stroke_bounds()[0];
    assert_eq!(radii(&d, layer, 0)[0], 2.);
    d.enable_canvas_history();
    d.set_ink_thickness(std::slice::from_ref(&ink), 12.);
    assert_eq!(d.ink_thickness(&ink), Some(12.));
    assert!(radii(&d, layer, 0).iter().all(|&r| r == 6.));
    assert_eq!(d.layers()[0].stroke_bounds()[0][1], -6.);
    assert_eq!(d.stroke_geometry(layer, 0).unwrap(), line);
    assert_eq!(d.stroke_source(layer, 0).unwrap().0, style(4.));

    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(loaded.ink_thickness(&ink), Some(12.));
    assert_eq!(
        loaded.layers()[0].stroke_bounds(),
        d.layers()[0].stroke_bounds()
    );

    assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(d.ink_thickness(&ink), Some(4.));
    assert_eq!(d.layers()[0].stroke_bounds()[0], bounds);
}

#[test]
fn locked_and_bare_ink_keeps_its_width() {
    let (mut d, layer, ink) = canvas(style(4.));
    d.add_stroke(
        layer,
        &stroke::pack_stroke(&[[0., 50., 2.], [9., 50., 2.]], 0),
    );
    d.set_locked(&ink, true);
    d.set_ink_thickness(&[ink.clone(), at(layer, 1)], 12.);
    assert_eq!(d.ink_thickness(&ink), Some(4.));
    assert_eq!(d.ink_thickness(&at(layer, 1)), None);
    assert_eq!(radii(&d, layer, 1), [2., 2.]);
    d.set_locked(&ink, false);
    d.set_layer_locked(layer, true);
    d.set_ink_thickness(std::slice::from_ref(&ink), 12.);
    assert_eq!(d.ink_thickness(&ink), Some(4.));
}

#[test]
fn erasing_and_hit_testing_use_the_effective_radius() {
    let (mut d, layer, ink) = canvas(style(4.));
    let near = [100., 8.];
    d.cut_strokes(layer, &[(near, 1.)]);
    assert_eq!(count(&d), 1);
    assert!(!d.stroke_hits(layer, 0, near, 0.));
    d.set_ink_thickness(&[ink], 24.);
    assert!(d.stroke_hits(layer, 0, near, 0.));
    d.cut_strokes(layer, &[(near, 1.)]);
    assert_eq!(count(&d), 2);
    assert_eq!(thicknesses(&d, layer), [24., 24.]);
}

#[test]
fn cuts_and_restyles_commute_in_both_orders() {
    let (mut a, layer, ink) = canvas(style(4.));
    let mut b = Document::load(&a.encode()).unwrap();
    a.set_ink_thickness(std::slice::from_ref(&ink), 10.);
    b.cut_strokes(layer, &[([100., 0.], 5.)]);
    sync(&mut a, &mut b);
    sync(&mut b, &mut a);
    for d in [&a, &b] {
        // The cut survives, and the piece that keeps the UUID keeps the restyle, as colour does.
        assert_eq!(count(d), 2);
        assert_eq!(thicknesses(d, layer), [10., 4.]);
        assert!(!d.stroke_hits(layer, 0, [100., 0.], 0.));
    }

    // Restyle a piece, then cut it again: the new pieces inherit.
    a.set_ink_thickness(&[at(layer, 1)], 16.);
    a.cut_strokes(layer, &[([160., 0.], 5.)]);
    assert_eq!(thicknesses(&a, layer), [10., 16., 16.]);
    sync(&mut a, &mut b);
    assert_eq!(thicknesses(&b, layer), [10., 16., 16.]);
    let loaded = Document::load(&a.encode()).unwrap();
    assert_eq!(thicknesses(&loaded, layer), [10., 16., 16.]);

    // Concurrent restyle of a piece and a nested cut of it, in both delivery orders.
    let mut c = Document::load(&a.encode()).unwrap();
    a.set_ink_thickness(&[at(layer, 1)], 20.);
    c.cut_strokes(layer, &[([130., 0.], 4.)]);
    let mut d = Document::load(&c.encode()).unwrap();
    sync(&mut a, &mut d);
    sync(&mut c, &mut a);
    for doc in [&a, &d] {
        assert_eq!(count(doc), 4);
        assert_eq!(thicknesses(doc, layer), [10., 20., 16., 16.]);
    }

    // One undo step takes back one restyle.
    a.enable_canvas_history();
    a.set_ink_thickness(&[at(layer, 0), at(layer, 2)], 30.);
    assert_eq!(thicknesses(&a, layer), [30., 20., 30., 16.]);
    assert_eq!(a.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(thicknesses(&a, layer), [10., 20., 16., 16.]);
}

#[test]
fn a_resize_and_a_later_thickness_compose() {
    let (mut d, layer, ink) = canvas(style(4.));
    let [x, y, w, h] = d.bounds(&ink).unwrap();
    d.set_rect(&ink, [x, y, 2. * w, 2. * h]).unwrap();
    assert_eq!(d.ink_thickness(&ink), Some(8.));
    assert_eq!(radii(&d, layer, 0)[0], 4.);
    assert_eq!(d.bounds(&ink), Some([x, y, 2. * w, 2. * h]));
    d.set_ink_thickness(std::slice::from_ref(&ink), 6.);
    assert_eq!(d.ink_thickness(&ink), Some(6.));
    assert_eq!(radii(&d, layer, 0)[0], 3.);
}

#[test]
fn dashes_are_drawn_from_the_solid_centreline_and_restart_per_piece() {
    let mut dashed = style(4.);
    dashed.dashed = true;
    let (mut d, layer, ink) = canvas(dashed);
    let runs = |d: &Document, i| {
        let samples: Vec<_> = d.display_stroke(layer, i).unwrap().samples().collect();
        let starts: Vec<f32> = samples
            .iter()
            .filter(|s| !s.connected)
            .map(|s| s.point[0])
            .collect();
        starts
    };
    let (on, off) = stroke::dash_pattern(4.);
    assert_eq!(runs(&d, 0)[..2], [0., on + off]);
    assert!(d.stroke_hits(layer, 0, [on + off / 2., 0.], 0.), "gaps hit");
    d.set_ink_thickness(std::slice::from_ref(&ink), 8.);
    let (on, off) = stroke::dash_pattern(8.);
    assert_eq!(runs(&d, 0)[..2], [0., on + off]);
    d.cut_strokes(layer, &[([101., 0.], 3.)]);
    assert_eq!(count(&d), 2);
    let second = d
        .display_stroke(layer, 1)
        .unwrap()
        .samples()
        .next()
        .unwrap();
    assert_eq!(runs(&d, 1)[0], second.point[0]);
    assert_eq!(runs(&d, 1)[1], second.point[0] + on + off);
}

#[test]
fn ink_on_pdfs_and_pages_restyles_at_its_scale() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let blob = d.blobs.insert(b"pdf".as_slice().into());
    let pdf = d
        .add_block(
            layer,
            [0., 0., 200., 220.],
            BlockKind::Pdf {
                blob,
                pages: vec![[200., 200.]],
            },
        )
        .unwrap();
    let page = d.pdf_pages(pdf).unwrap()[0].id;
    d.add_stroke_geometry(layer, &record(style(4.), [20., 100.], 40.))
        .unwrap();
    let ink = d.anchor_ink_to_pdf(&at(layer, 0), pdf, page).unwrap();
    let [x, y, w, h] = d.bounds(&ElementHandle::Block(pdf)).unwrap();
    d.set_rect(&ElementHandle::Block(pdf), [x, y, w * 2., h * 2.])
        .unwrap();
    let scale = d.ink_thickness(&ink).unwrap() / 4.;
    assert!(scale > 1.5, "{scale}");

    d.set_ink_thickness(std::slice::from_ref(&ink), 6.);
    assert_eq!(d.ink_thickness(&ink), Some(6.));
    let drawn = d.pdf_ink().pop().unwrap();
    assert_eq!(drawn.wide[0].point[2], 3.);
    assert_eq!(
        Document::load(&d.encode()).unwrap().ink_thickness(&ink),
        Some(6.)
    );

    // Released at the page's scale (D65), the free stroke keeps the thickness and restyles again.
    let free = d.unanchor(&ink).unwrap();
    assert!((d.ink_thickness(&free).unwrap() - 6.).abs() < 1e-4);
    d.set_ink_thickness(std::slice::from_ref(&free), 10.);
    assert!((d.ink_thickness(&free).unwrap() - 10.).abs() < 1e-4);
    let ElementHandle::Stroke { index, .. } = free else {
        panic!()
    };
    assert_eq!(radii(&d, layer, index)[0], 5.);

    // Ink drawn straight onto a page of text.
    let text = d
        .add_block(
            layer,
            [300., 0., 200., 200.],
            BlockKind::Page(Page::custom()),
        )
        .unwrap();
    let anchored = d
        .add_anchored_stroke_geometry(text, &record(style(4.), [320., 40.], 40.), 0, [0., 0.])
        .unwrap();
    d.set_ink_thickness(std::slice::from_ref(&anchored), 12.);
    assert_eq!(d.ink_thickness(&anchored), Some(12.));
    let ElementHandle::Ink { id, .. } = anchored else {
        panic!()
    };
    assert_eq!(stroke::unpack(d.ink(text, id).unwrap().points[0]).0[2], 6.);
    let [x, y, w, h] = d.bounds(&anchored).unwrap();
    d.set_rect(&anchored, [x, y, w * 2., h * 2.]).unwrap();
    assert!((d.ink_thickness(&anchored).unwrap() - 24.).abs() < 1e-3);
    d.cut_registered_ink(text, id, &[([x + w, y + h], 10.)]);
    let loaded = Document::load(&d.encode()).unwrap();
    assert!((loaded.ink_thickness(&anchored).unwrap() - 24.).abs() < 1e-3);
}

#[test]
fn wide_ink_and_overflowing_widths_stay_full_precision() {
    let mut d = Document::new();
    let layer = d.add_layer();
    for x in [0., 1_000_000.] {
        d.add_stroke_geometry(layer, &record(style(4.), [x, 0.], 50.))
            .unwrap();
    }
    for index in 0..2 {
        d.set_ink_thickness(&[at(layer, index)], 500.);
        assert!(matches!(
            d.display_stroke(layer, index),
            Some(Geometry::Wide(_))
        ));
        assert_eq!(radii(&d, layer, index)[0], 250.);
    }
    d.cut_strokes(layer, &[([1_000_025., 254.], 5.)]);
    assert_eq!(count(&d), 3);
    assert_eq!(thicknesses(&d, layer), [500., 500., 500.]);
}

/// Reads a record from the documented layout alone.
struct Decoded {
    width: f32,
    flags: u8,
    pipeline: u8,
    centreline: Vec<u8>,
    samples: Vec<[f64; 3]>,
}

fn decode(bytes: &[u8]) -> Decoded {
    assert_eq!(&bytes[..4], b"IKS\x01");
    assert_eq!(bytes[6..8], [0, 0x80]);
    let float = |at: usize| f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let flags = bytes[5];
    let mut pos = if flags & 4 == 0 { 20 } else { 24 };
    let varint = |pos: &mut usize| {
        let (mut v, mut shift) = (0u64, 0);
        loop {
            let byte = bytes[*pos];
            *pos += 1;
            v |= u64::from(byte & 0x7f) << shift;
            shift += 7;
            if byte < 0x80 {
                return v;
            }
        }
    };
    let length = varint(&mut pos) as usize;
    let centreline = bytes[pos..pos + length].to_vec();
    pos += length;
    let count = varint(&mut pos);
    let mut sum = [0i64; 3];
    let samples = (0..count)
        .map(|_| {
            for v in &mut sum {
                let z = varint(&mut pos);
                *v += (z >> 1) as i64 ^ -((z & 1) as i64);
            }
            [
                sum[0] as f64 / 64.,
                sum[1] as f64 / 64.,
                sum[2] as f64 / 1023.,
            ]
        })
        .collect();
    assert_eq!(pos, bytes.len(), "no trailing bytes");
    Decoded {
        width: float(8),
        flags,
        pipeline: bytes[4],
        centreline,
        samples,
    }
}

fn hand_authored() -> Vec<u8> {
    let mut bytes = b"IKS\x01\x01\x01\x00\x80".to_vec();
    for value in [8.0f32, 3.0, 2.0] {
        bytes.extend(value.to_le_bytes());
    }
    // Two packed points (0, 0) and (10, 0) of reference radius 20.
    bytes.push(16);
    for (x, cont) in [(0u32, 0u32), (160, 1)] {
        bytes.extend((x | 320 << 22).to_le_bytes());
        bytes.extend((2u32 << 22 | cont << 30).to_le_bytes());
    }
    // Samples (-1, 0.5) at pressure 1, then (10, 0) at pressure 0.
    bytes.push(2);
    bytes.extend([127, 64, 0xfe, 0x0f]);
    bytes.extend([0x80, 0x0b, 63, 0xfd, 0x0f]);
    bytes
}

fn fresh() -> Id {
    let mut d = Document::new();
    let layer = d.add_layer();
    d.add_stroke(layer, &[[0; 2]; 2]);
    d.stroke_id(layer, 0).unwrap()
}

/// Adds a raw record through the CRDT, as a peer would.
fn push_raw(d: &mut Document, layer: LayerId, id: Id, body: &[u8]) {
    let remote = Doc::new();
    remote
        .transact_mut()
        .apply_update(
            Update::decode_v1(d.encode().strip_prefix(b"MYELIN\x01\x01").unwrap()).unwrap(),
        )
        .unwrap();
    let before = remote.transact().state_vector();
    {
        let buckets = remote.get_or_insert_map("buckets");
        let mut txn = remote.transact_mut();
        let Some(Out::YMap(bucket)) = buckets.get(&txn, &layer.to_string()) else {
            panic!("no bucket")
        };
        let Some(Out::YArray(strokes)) = bucket.get(&txn, "strokes") else {
            panic!("no strokes")
        };
        let mut record = id.as_bytes().to_vec();
        record.extend(body);
        strokes.push_back(&mut txn, Any::Buffer(Arc::from(record)));
    }
    let delta = remote.transact().encode_state_as_update_v1(&before);
    d.session(Document::FORMAT)
        .unwrap()
        .apply_update(&delta)
        .unwrap();
}

#[test]
fn hand_authored_bytes_read_the_same_independently() {
    let bytes = hand_authored();
    let read = decode(&bytes);
    assert_eq!((read.width, read.flags, read.pipeline), (8., 1, 1));
    assert_eq!(read.centreline.len(), 16);
    assert_eq!(read.samples, [[-1., 0.5, 1.], [10., 0., 0.]]);

    let mut d = Document::new();
    let layer = d.add_layer();
    push_raw(&mut d, layer, fresh(), &bytes);
    let (style, samples) = d.stroke_source(layer, 0).unwrap();
    assert_eq!((style.width, style.zoom, style.pressure), (8., 2., true));
    let got: Vec<_> = samples
        .iter()
        .map(|s| [s.pos[0] as f64, s.pos[1] as f64, s.pressure as f64])
        .collect();
    assert_eq!(got, read.samples);
    // Stored radius 20 at width 8 draws at 20 * 8 / 40.
    assert_eq!(radii(&d, layer, 0), [4., 4.]);

    // What the document writes follows the same layout.
    let written = record(style, [0., 0.], 40.);
    assert_eq!(decode(&written.0).samples.len(), 11);
}

#[test]
fn damaged_records_fail_closed_beside_their_neighbours() {
    let good = hand_authored();
    let change = |at: usize, value: u8| {
        let mut bytes = good.clone();
        bytes[at] = value;
        bytes
    };
    let hidden = [
        ("codec version", change(3, 2)),
        ("flags", change(5, 0x09)),
        ("reserved", change(6, 1)),
        ("negative width", change(11, 0xc1)),
        ("centreline length", change(20, 120)),
        ("truncated header", good[..14].to_vec()),
        ("truncated centreline", good[..30].to_vec()),
        ("no sample count", good[..37].to_vec()),
    ];
    let drawn = [
        ("unknown pipeline", change(4, 9), true),
        ("truncated samples", good[..good.len() - 2].to_vec(), false),
        ("trailing bytes", [good.clone(), vec![0]].concat(), false),
        ("huge sample count", change(37, 0x7f), false),
        ("pressure out of range", change(41, 0x1f), false),
    ];
    let mut d = Document::new();
    let layer = d.add_layer();
    push_raw(&mut d, layer, fresh(), &good);
    for (name, bytes) in &hidden {
        assert!(Body::parse(bytes).is_none(), "{name}");
        push_raw(&mut d, layer, fresh(), bytes);
    }
    for (name, bytes, _) in &drawn {
        assert!(Body::parse(bytes).is_some(), "{name}");
        push_raw(&mut d, layer, fresh(), bytes);
    }
    push_raw(&mut d, layer, fresh(), &good);
    let d = Document::load(&d.encode()).unwrap();
    let total = 2 + hidden.len() + drawn.len();
    assert_eq!(count(&d), total as u32);
    for index in [0, total - 1] {
        assert_eq!(radii(&d, layer, index as u32), [4., 4.]);
    }
    for (i, (name, ..)) in hidden.iter().enumerate() {
        assert_eq!(d.display_stroke(layer, 1 + i as u32), None, "{name}");
    }
    for (i, (name, _, retained)) in drawn.iter().enumerate() {
        let index = (1 + hidden.len() + i) as u32;
        assert_eq!(radii(&d, layer, index), [4., 4.], "{name}");
        assert_eq!(d.stroke_source(layer, index).is_some(), *retained, "{name}");
    }

    // No prefix or single-byte change panics.
    for length in 0..good.len() {
        let _ = Body::parse(&good[..length]).map(|body| body.samples());
    }
    for (i, bit) in (0..good.len()).flat_map(|i| (0..8).map(move |bit| (i, bit))) {
        let bytes = change(i, good[i] ^ 1 << bit);
        if let Some(body) = Body::parse(&bytes) {
            let _ = (body.display(Some(1.)), body.bounds(None), body.samples());
        }
    }
}

#[test]
fn erased_outline_fragments_get_a_width() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let outline = stroke::pack_stroke(&[[0., 0., 2.5], [40., 0., 2.5]], 1);
    d.replace_strokes(layer, &[], std::slice::from_ref(&outline));
    assert_eq!(d.ink_thickness(&at(layer, 0)), Some(5.));
    assert_eq!(d.stroke(layer, 0).unwrap(), outline);
    d.set_ink_thickness(&[at(layer, 0)], 9.);
    assert_eq!(radii(&d, layer, 0), [4.5, 4.5]);
}

#[test]
fn a_paste_keeps_pen_style_and_the_samples_of_uncut_strokes() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let authored = Style {
        dashed: true,
        ..style(4.)
    };
    let rgb = [200, 30, 90, 255];
    let color = d.declare_color(rgb);
    let points = [[0., 0., 20.], [100., 0., 20.]];
    let samples = [InputSample {
        pos: [0., 0.],
        pressure: 0.5,
    }];
    let line = stroke::from_pen_points(&points, color, None).unwrap();
    let body = stroke::encode_record(Some(authored), &line, &samples);
    d.add_stroke_geometry(layer, &body).unwrap();
    d.set_ink_thickness(&[at(layer, 0)], 12.);
    d.translate_strokes(layer, &[0], [3., 4.]);
    let clip = d.copy_elements(&[at(layer, 0)], &Default::default());

    let mut other = Document::new();
    let target = other.add_layer();
    let pasted = other.paste_elements(&clip, target, [10., 20.]);
    let other = Document::load(&other.encode()).unwrap();
    assert_eq!(other.ink_thickness(&pasted[0]), Some(12.));
    let (kept, moved) = other.stroke_source(target, 0).unwrap();
    assert_eq!(
        kept,
        Style {
            width: 12.,
            ..authored
        }
    );
    assert_eq!(moved[0].pos, [13., 24.]);
    let shown = d.display_stroke(layer, 0).unwrap();
    let expected = shown
        .mapped(|[x, y, r]| [x + 10., y + 20., r], None)
        .unwrap();
    assert_eq!(other.display_stroke(target, 0).unwrap(), expected);
    assert!(other.colors().iter().any(|c| c.1 == rgb));

    // A cut piece has no sample range of its own: it pastes as styled ink without samples.
    let element = at(layer, 0);
    let [x, y, w, h] = d.bounds(&element).unwrap();
    d.set_rect(&element, [x, y, w * 2., h * 2.]).unwrap();
    let resized = d.copy_elements(std::slice::from_ref(&element), &Default::default());
    let copy = d.paste_elements(&resized, layer, [0., 900.]).pop().unwrap();
    assert_eq!(d.ink_thickness(&copy), Some(24.));
    assert!(d.stroke_source(layer, 1).is_some());
    d.remove_stroke(layer, 1);
    d.set_rect(&element, [x, y, w, h]).unwrap();

    d.cut_strokes(layer, &[([53., 4.], 8.)]);
    let clip = d.copy_elements(&[at(layer, 1)], &Default::default());
    let piece = d.paste_elements(&clip, layer, [0., 50.]).pop().unwrap();
    assert_eq!(d.ink_thickness(&piece), Some(12.));
    assert!(d.stroke_source(layer, 2).is_none());
}

#[test]
fn a_paste_of_scaled_page_ink_keeps_its_rendered_width_and_samples() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let text = d
        .add_block(
            layer,
            [300., 0., 200., 200.],
            BlockKind::Page(Page::custom()),
        )
        .unwrap();
    let anchored = d
        .add_anchored_stroke_geometry(text, &record(style(4.), [320., 40.], 40.), 0, [0., 0.])
        .unwrap();
    // A resize writes a geometry override without samples; the copy takes them from the backing.
    let [x, y, w, h] = d.bounds(&anchored).unwrap();
    d.set_rect(&anchored, [x, y, w * 2., h * 2.]).unwrap();
    d.set_ink_thickness(std::slice::from_ref(&anchored), 6.);
    let clip = d.copy_elements(&[anchored], &Default::default());
    let pasted = d.paste_elements(&clip, layer, [0., 300.]);
    let ElementHandle::Stroke { index, .. } = pasted[0] else {
        panic!()
    };
    assert!((d.ink_thickness(&pasted[0]).unwrap() - 6.).abs() < 1e-3);
    let [_, _, pasted_w, _] = d.bounds(&pasted[0]).unwrap();
    assert!((pasted_w - (80. + 6.)).abs() < 0.2, "{pasted_w}");
    let (_, samples) = d.stroke_source(layer, index).unwrap();
    let shown = d.display_stroke(layer, index).unwrap();
    let first = shown.samples().next().unwrap().point;
    let [x, y] = samples[0].pos;
    assert!(
        (x - first[0]).hypot(y - first[1]) < 0.2,
        "{x} {y} {first:?}"
    );
    assert!((samples[10].pos[0] - x - 80.).abs() < 0.2);
}

#[test]
fn ink_pasted_with_its_page_or_pdf_keeps_width_dashes_and_samples() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let authored = Style {
        dashed: true,
        ..style(4.)
    };
    let page = d
        .add_block(
            layer,
            [300., 0., 200., 200.],
            BlockKind::Page(Page::custom()),
        )
        .unwrap();
    let on_page = d
        .add_anchored_stroke_geometry(page, &record(authored, [320., 40.], 100.), 0, [0., 0.])
        .unwrap();
    let blob = d.blobs.insert(b"pdf".as_slice().into());
    let kind = BlockKind::Pdf {
        blob,
        pages: vec![[200., 200.]],
    };
    let pdf = d.add_block(layer, [0., 0., 200., 220.], kind).unwrap();
    let sheet = d.pdf_pages(pdf).unwrap()[0].id;
    let on_pdf = d
        .add_pdf_ink(pdf, sheet, layer, &record(authored, [20., 100.], 100.))
        .unwrap();

    for (frame, ink) in [(page, on_page), (pdf, on_pdf)] {
        d.set_ink_thickness(std::slice::from_ref(&ink), 12.);
        let shown = d.bounds(&ink).unwrap();
        let clip = d.copy_elements(&[ElementHandle::Block(frame)], &Default::default());
        let pasted = d.paste_elements(&clip, layer, [0., 600.]);
        let [ElementHandle::Block(copy)] = pasted[..] else {
            panic!("{pasted:?}")
        };
        let loaded = Document::load(&d.encode()).unwrap();
        let id = match &loaded.find_block(copy).unwrap().1.kind {
            BlockKind::Page(content) => content.ink[0].id,
            _ => loaded.pdf_ink().iter().find(|i| i.page == copy).unwrap().id,
        };
        let new = ElementHandle::Ink { page: copy, id };
        assert_eq!(loaded.ink_thickness(&new), Some(12.));

        // Copying the pasted ink on its own shows the record it was written with.
        let alone = d.copy_elements(&[new], &Default::default());
        let free = d.paste_elements(&alone, layer, [0., 300.]).pop().unwrap();
        let ElementHandle::Stroke { index, .. } = free else {
            panic!()
        };
        let (kept, samples) = d.stroke_source(layer, index).unwrap();
        assert!(kept.dashed);
        assert_eq!((kept.width, samples.len()), (12., 11));
        let drawn = d.bounds(&free).unwrap();
        assert!((drawn[2] - shown[2]).abs() < 0.2, "{drawn:?} {shown:?}");
    }
}

#[test]
fn a_thickness_edit_grows_the_gap_a_later_cut_reserves() {
    let gap = |width: f32| {
        let mut d = Document::new();
        let layer = d.add_layer();
        let page = d
            .add_block(layer, [0., 0., 300., 300.], BlockKind::Page(Page::custom()))
            .unwrap();
        let [x, y, _, _] = d.bounds(&ElementHandle::Block(page)).unwrap();
        let line = record(style(4.), [x + 20., y + 40.], 100.);
        d.add_stroke_geometry(layer, &line).unwrap();
        let ink = d.anchor(&at(layer, 0), page, 0, [0., 0.], true).unwrap();
        d.set_ink_thickness(std::slice::from_ref(&ink), width);
        let ElementHandle::Ink { id, .. } = ink else {
            panic!()
        };
        d.cut_registered_ink(page, id, &[([x + 70., y + 40.], 5.)]);
        d.page_slots(page)
            .iter()
            .filter_map(|s| s.gap)
            .fold(0., f32::max)
    };
    assert_eq!(gap(24.) - gap(4.), 20.);
}
