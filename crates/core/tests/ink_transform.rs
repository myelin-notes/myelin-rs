//! D94: rotated, stretched and mirrored pen ink.
mod common;

use std::f32::consts::{FRAC_PI_2, PI};

use common::sync;
use myelin_core::{
    block::{BlockKind, Id, Page},
    doc::{Document, ElementHandle, HistoryResult, LayerId},
    stroke::{self, Body, InputSample, P3, REFERENCE_WIDTH, Style},
    transform::{Affine, Transform},
};

fn style() -> Style {
    Style {
        width: 4.0,
        pressure: true,
        dashed: false,
        streamline_px: 3.0,
        zoom: 1.0,
        scale: 1.0,
        map: None,
        pipeline: stroke::PIPELINE,
    }
}

/// A bent pen record, so that no rotation or mirror leaves it looking the same.
fn record(from: [f32; 2]) -> stroke::Encoded {
    let r = REFERENCE_WIDTH / 2.0;
    let points: Vec<P3> = (0..=10)
        .map(|i| {
            let t = i as f32 * 10.0;
            [from[0] + t, from[1] + (t - 60.0).max(0.0), r]
        })
        .collect();
    let samples: Vec<_> = points
        .iter()
        .map(|p| InputSample {
            pos: [p[0], p[1]],
            pressure: 0.5,
        })
        .collect();
    let line = stroke::from_pen_points(&points, 3, None).unwrap();
    stroke::encode_record(Some(style()), &line, &samples)
}

fn turn(radians: f32, pivot: [f32; 2]) -> Affine {
    Transform::new([0.; 2], [1.; 2], radians)
        .unwrap()
        .around(pivot)
        .unwrap()
}

fn canvas() -> (Document, LayerId, ElementHandle) {
    let mut d = Document::new();
    let layer = d.add_layer();
    d.add_stroke_geometry(layer, &record([10., 20.])).unwrap();
    (d, layer, ElementHandle::Stroke { layer, index: 0 })
}

fn points(d: &Document, e: &ElementHandle) -> Vec<P3> {
    let geometry = match *e {
        ElementHandle::Stroke { layer, index } => d.display_stroke(layer, index).unwrap(),
        ElementHandle::Ink { page, id } => match d.ink(page, id) {
            Some(ink) => ink.geometry(),
            None => {
                let ink = d
                    .pdf_ink()
                    .into_iter()
                    .chain(d.fallback_ink())
                    .find(|i| i.id == id)
                    .unwrap();
                return ink.points.iter().map(|w| stroke::unpack(*w).0).collect();
            }
        },
        ElementHandle::Block(_) => unreachable!(),
    };
    geometry.samples().map(|s| s.point).collect()
}

#[track_caller]
fn near(a: &[P3], b: &[P3], tolerance: f32) {
    assert_eq!(a.len(), b.len());
    for (a, b) in a.iter().zip(b) {
        assert!(
            (a[0] - b[0]).hypot(a[1] - b[1]) <= tolerance && (a[2] - b[2]).abs() <= tolerance,
            "{a:?} != {b:?}"
        );
    }
}

fn mapped(points: &[P3], map: Affine) -> Vec<P3> {
    points
        .iter()
        .map(|&[x, y, r]| {
            let [x, y] = map.apply([x, y]);
            [x, y, r]
        })
        .collect()
}

fn header(d: &Document, layer: LayerId) -> (Option<[f32; 4]>, f32) {
    let (style, _) = d.stroke_source(layer, 0).unwrap();
    (style.map, style.scale)
}

/// `record` with its untransformed header rewritten to carry `flags` and `extra`.
fn flagged(flags: u8, extra: &[f32]) -> Vec<u8> {
    let mut bytes = record([0.; 2]).0;
    assert_eq!(bytes[5] & 12, 0);
    bytes[5] |= flags;
    let extra: Vec<u8> = extra.iter().flat_map(|v| v.to_le_bytes()).collect();
    bytes.splice(20..20, extra);
    bytes
}

#[test]
fn a_mapped_header_is_read_exactly_or_not_at_all() {
    let bytes = flagged(8, &[0., 2., -2., 0.]);
    let body = Body::parse(&bytes).unwrap();
    let style = body.style.unwrap();
    assert_eq!(style.map, Some([0., 2., -2., 0.]));
    assert_eq!(style.scale, 2.);
    assert_eq!(
        body.solid(None).unwrap().samples().next().unwrap().point[2],
        4.
    );
    assert_eq!(body.samples().unwrap().len(), 11);
    // The writer puts back the same bytes.
    let line = body.line().unwrap();
    assert_eq!(
        stroke::encode_record(Some(style), &line, &body.samples().unwrap()).0,
        bytes
    );

    assert!(Body::parse(&flagged(12, &[2., 0., 2., -2., 0.])).is_none());
    assert!(Body::parse(&flagged(16, &[])).is_none());
    for bad in [f32::NAN, f32::INFINITY] {
        assert!(Body::parse(&flagged(8, &[1., 0., bad, 1.])).is_none());
    }
    for end in 20..36 {
        assert!(Body::parse(&bytes[..end]).is_none());
    }
    let singular = flagged(8, &[1., 1., 1., 1.]);
    let body = Body::parse(&singular).unwrap();
    assert_eq!(body.style.unwrap().scale, f32::MIN_POSITIVE);
    assert!(body.display(None).is_some());
    let mut d = Document::new();
    let layer = d.add_layer();
    d.add_stroke_geometry(layer, &stroke::Encoded(singular))
        .unwrap();
    assert_eq!(d.transform_strokes(layer, &[0], turn(1., [0.; 2])), 1);
    let mut d = Document::load(&d.encode()).unwrap();
    d.set_ink_thickness(&[ElementHandle::Stroke { layer, index: 0 }], 3.);

    // A uniform positive map is written as the plain scale.
    let uniform = Style {
        map: Some([2., 0., 0., 2.]),
        ..style
    };
    let written = stroke::encode_record(Some(uniform), &line, &[]);
    assert_eq!(written.0[5] & 12, 4);
}

#[test]
fn a_rotation_reloads_replicates_and_undoes_exactly() {
    let (mut d, layer, ink) = canvas();
    d.enable_canvas_history();
    let original = (
        d.stroke_geometry(layer, 0).unwrap(),
        d.stroke_source(layer, 0).unwrap(),
    );
    let before = points(&d, &ink);
    let mut replica = Document::load(&d.encode()).unwrap();
    let vector = replica.session(Document::FORMAT).unwrap().state_vector();
    let map = turn(0.7, [60., 40.]);
    d.canvas_undo_boundary();
    assert_eq!(d.transform_strokes(layer, &[0], map), 1);
    d.canvas_undo_boundary();
    near(&points(&d, &ink), &mapped(&before, map), 0.07);
    let (moved, samples) = d.stroke_source(layer, 0).unwrap();
    let linear = moved.map.unwrap();
    assert!((linear[0] - 0.7f32.cos()).abs() < 1e-6 && (linear[1] - 0.7f32.sin()).abs() < 1e-6);
    for (sample, was) in samples.iter().zip(&original.1.1) {
        let [x, y] = map.apply(was.pos);
        assert!((sample.pos[0] - x).hypot(sample.pos[1] - y) < 0.1);
    }

    let update = d.session(Document::FORMAT).unwrap().update_since(&vector);
    replica
        .session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    for other in [&replica, &Document::load(&d.encode()).unwrap()] {
        assert_eq!(points(other, &ink), points(&d, &ink));
        assert_eq!(other.stroke_source(layer, 0), d.stroke_source(layer, 0));
    }

    assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(d.stroke_geometry(layer, 0).unwrap(), original.0);
    assert_eq!(d.stroke_source(layer, 0).unwrap(), original.1);
}

#[test]
fn turning_back_is_canonical_and_repeated_turns_drift_within_a_unit() {
    let (mut d, layer, ink) = canvas();
    let before = points(&d, &ink);
    let pivot = [60., 40.];
    d.transform_strokes(layer, &[0], turn(1.1, pivot));
    assert!(header(&d, layer).0.is_some());
    d.transform_strokes(layer, &[0], turn(-1.1, pivot));
    assert_eq!(header(&d, layer), (None, 1.));
    near(&points(&d, &ink), &before, 0.09);

    // Four full turns in 15 degree steps: each rounds to a sixteenth of a unit.
    for _ in 0..96 {
        d.transform_strokes(layer, &[0], turn(PI / 12., pivot));
    }
    assert_eq!(header(&d, layer), (None, 1.));
    near(&points(&d, &ink), &before, 1.0);
    let worst = points(&d, &ink)
        .iter()
        .zip(&before)
        .map(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]))
        .fold(0., f32::max);
    println!("drift after 96 turns: {worst}");
    assert_eq!(d.stroke_source(layer, 0).unwrap().1.len(), 11);
}

#[test]
fn a_mirror_and_a_stretch_keep_their_sign_and_samples() {
    let (mut d, layer, ink) = canvas();
    let before = points(&d, &ink);
    let mirror = Transform::new([0.; 2], [-1., 1.], 0.)
        .unwrap()
        .around([60., 40.])
        .unwrap();
    d.transform_strokes(layer, &[0], mirror);
    assert_eq!(header(&d, layer), (Some([-1., 0., 0., 1.]), 1.));
    near(&points(&d, &ink), &mapped(&before, mirror), 0.07);
    assert_eq!(d.stroke_source(layer, 0).unwrap().1[0].pos, [110., 20.]);
    d.transform_strokes(layer, &[0], mirror);
    assert_eq!(header(&d, layer), (None, 1.));

    // A one direction stretch moves the line; the nib grows by the root of the area.
    let stretch = Transform::new([0.; 2], [4., 1.], 0.)
        .unwrap()
        .around([60., 40.])
        .unwrap();
    d.transform_strokes(layer, &[0], stretch);
    assert_eq!(header(&d, layer), (Some([4., 0., 0., 1.]), 2.));
    assert_eq!(points(&d, &ink)[0][2], before[0][2] * 2.);
    let flat = Transform::new([0.; 2], [0., 1.], 0.)
        .unwrap()
        .around([0.; 2])
        .unwrap();
    assert_eq!(d.transform_strokes(layer, &[0], flat), 0);
}

#[test]
fn pieces_of_turned_ink_restyle() {
    let (mut d, layer, ink) = canvas();
    d.transform_strokes(layer, &[0], turn(FRAC_PI_2, [60., 40.]));
    let middle = points(&d, &ink);
    d.cut_strokes(layer, &[([middle[3][0], middle[3][1]], 6.)]);
    assert_eq!(d.layers()[0].strokes(), 2);
    let second = ElementHandle::Stroke { layer, index: 1 };
    let line = points(&d, &second);
    d.set_ink_thickness(std::slice::from_ref(&second), 9.);
    let d = Document::load(&d.encode()).unwrap();
    assert_eq!(d.ink_thickness(&second), Some(9.));
    assert_eq!(d.ink_turn(&second), Some(FRAC_PI_2));
    for (now, was) in points(&d, &second).iter().zip(&line) {
        assert_eq!(&now[..2], &was[..2]);
        assert_eq!(now[2], 4.5);
    }
}

fn page(d: &mut Document, layer: LayerId) -> Id {
    d.add_block(
        layer,
        [300., 0., 200., 200.],
        BlockKind::Page(Page::custom()),
    )
    .unwrap()
}

fn pdf(d: &mut Document, layer: LayerId) -> (Id, Id) {
    let blob = d.blobs.insert(b"turned pdf".as_slice().into());
    let kind = BlockKind::Pdf {
        blob,
        pages: vec![[200., 200.]; 2],
    };
    let id = d.add_block(layer, [0., 0., 200., 400.], kind).unwrap();
    let page = d.pdf_pages(id).unwrap()[0].id;
    (id, page)
}

fn turn_frame(d: &mut Document, frame: Id) {
    assert!(d.edit_block_transform(frame, Some([40., -30.]), Some([1.5, 1.5]), Some(0.6)));
}

#[test]
fn attached_ink_turns_where_it_shows() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let text = page(&mut d, layer);
    let (file, _) = pdf(&mut d, layer);
    let on_page = d
        .add_anchored_stroke_geometry(text, &record([320., 40.]), 0, [0., 0.])
        .unwrap();
    let stroke = d.add_stroke_geometry(layer, &record([20., 40.]));
    assert!(stroke.is_some());
    let page_id = d.pdf_pages(file).unwrap()[0].id;
    let on_pdf = d
        .anchor_ink_to_pdf(&ElementHandle::Stroke { layer, index: 0 }, file, page_id)
        .unwrap();
    for turned_frames in [false, true] {
        if turned_frames {
            turn_frame(&mut d, text);
            turn_frame(&mut d, file);
        }
        for e in [&on_page, &on_pdf] {
            let ElementHandle::Ink { page, id } = *e else {
                unreachable!()
            };
            let shown = |d: &Document| match d.ink_affine(page, id) {
                Some(frame) => mapped(&points(d, e), frame),
                None => points(d, e),
            };
            // Text ink points are relative to the page's content; only the shape is compared.
            let relative = |p: Vec<P3>| -> Vec<P3> {
                let o = p[0];
                p.iter().map(|q| [q[0] - o[0], q[1] - o[1], 0.]).collect()
            };
            let before = relative(shown(&d));
            let [x, y, w, h] = d.bounds(e).unwrap();
            let map = turn(1.2, [x + w / 2., y + h / 2.]);
            assert_eq!(d.transform_ink(&[(page, id)], map), 1);
            let origin = mapped(&before, turn(1.2, [0.; 2]));
            near(&relative(shown(&d)), &origin, 0.3);
            let reloaded = Document::load(&d.encode()).unwrap();
            near(&relative(shown(&reloaded)), &origin, 0.3);
        }
    }
}

#[test]
fn attaching_and_detaching_across_a_turned_frame_does_not_move_ink() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let text = page(&mut d, layer);
    let (file, first) = pdf(&mut d, layer);
    turn_frame(&mut d, text);
    turn_frame(&mut d, file);
    let free = ElementHandle::Stroke { layer, index: 0 };
    d.add_stroke_geometry(layer, &record([320., 40.])).unwrap();
    let before = points(&d, &free);
    let world = |d: &Document, e: &ElementHandle| {
        let ElementHandle::Ink { page, id } = *e else {
            return points(d, e);
        };
        let mut p = points(d, e);
        // Page ink is stored relative to its page, at [300, 0].
        if d.pdf_ink_target(page, id).is_none() {
            let o = d.origin(id);
            for q in &mut p {
                (q[0], q[1]) = (q[0] + 300. + o[0], q[1] + o[1]);
            }
        }
        let frame = d.ink_affine(page, id).unwrap();
        mapped(&p, frame)
            .iter()
            .map(|q| [q[0], q[1], q[2] * 1.5])
            .collect()
    };
    // Free to page to PDF to free.
    let on_page = d.anchor(&free, text, 0, [0., 0.], false).unwrap();
    near(&world(&d, &on_page), &before, 0.3);
    let on_pdf = d.anchor_ink_to_pdf(&on_page, file, first).unwrap();
    near(&world(&d, &on_pdf), &before, 0.3);
    let released = d.unanchor(&on_pdf).unwrap();
    near(&points(&d, &released), &before, 0.3);
    assert_eq!(header_of(&d, &released), (None, 1.));
    // And directly back off a page.
    let on_page = d.anchor(&released, text, 0, [0., 0.], false).unwrap();
    let released = d.unanchor(&on_page).unwrap();
    near(&points(&d, &released), &before, 0.3);
}

fn header_of(d: &Document, e: &ElementHandle) -> (Option<[f32; 4]>, f32) {
    let ElementHandle::Stroke { layer, index } = *e else {
        unreachable!()
    };
    let (style, _) = d.stroke_source(layer, index).unwrap();
    (style.map, style.scale)
}

#[test]
fn removing_a_page_of_a_turned_pdf_leaves_its_ink_where_it_shows() {
    let mut d = Document::new();
    d.enable_canvas_history();
    let layer = d.add_layer();
    let (file, first) = pdf(&mut d, layer);
    turn_frame(&mut d, file);
    let free = ElementHandle::Stroke { layer, index: 0 };
    d.add_stroke_geometry(layer, &record([60., 40.])).unwrap();
    let before = points(&d, &free);
    let ink = d.anchor_ink_to_pdf(&free, file, first).unwrap();
    d.canvas_undo_boundary();
    assert!(d.remove_pdf_page(file, first));
    d.canvas_undo_boundary();
    let reloaded = Document::load(&d.encode()).unwrap();
    for doc in [&d, &reloaded] {
        assert_eq!(doc.fallback_ink().len(), 1);
        near(&points(doc, &ink), &before, 0.3);
        let [x, y, w, h] = doc.bounds(&ink).unwrap();
        assert!(x < before[0][0] && y < before[0][1] && w > 90. && h > 30.);
    }
    assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
    let ElementHandle::Ink { page, id } = ink else {
        unreachable!()
    };
    near(
        &mapped(&points(&d, &ink), d.ink_affine(page, id).unwrap())
            .iter()
            .map(|p| [p[0], p[1], 0.])
            .collect::<Vec<_>>(),
        &before.iter().map(|p| [p[0], p[1], 0.]).collect::<Vec<_>>(),
        0.3,
    );
}

#[test]
fn concurrent_turns_merge_with_colour_and_converge() {
    let (mut a, layer, ink) = canvas();
    let mut b = Document::load(&a.encode()).unwrap();
    let before = points(&a, &ink);
    let map = turn(0.8, [60., 40.]);
    a.transform_strokes(layer, &[0], map);
    b.recolor_strokes(layer, &[0], 5);
    sync(&mut a, &mut b);
    for d in [&a, &b] {
        near(&points(d, &ink), &mapped(&before, map), 0.07);
        assert_eq!(
            d.display_stroke(layer, 0)
                .unwrap()
                .samples()
                .next()
                .unwrap()
                .color,
            5
        );
    }

    a.transform_strokes(layer, &[0], turn(0.3, [60., 40.]));
    b.transform_strokes(layer, &[0], turn(-1.4, [60., 40.]));
    sync(&mut a, &mut b);
    assert_eq!(points(&a, &ink), points(&b, &ink));
    assert_eq!(a.stroke_source(layer, 0), b.stroke_source(layer, 0));
    let angle = a.ink_turn(&ink).unwrap();
    assert!(
        (angle - 1.1).abs() < 1e-4 || (angle + 0.6).abs() < 1e-4,
        "{angle}"
    );
}

#[test]
fn pasted_turned_ink_keeps_its_map_and_samples() {
    let (mut d, layer, ink) = canvas();
    d.transform_strokes(layer, &[0], turn(0.7, [60., 40.]));
    let clip = d.copy_elements(std::slice::from_ref(&ink), &Default::default());
    let pasted = d.paste_elements(&clip, layer, [25., -10.]);
    let [ElementHandle::Stroke { layer: to, index }] = pasted[..] else {
        panic!("{pasted:?}")
    };
    let shift = |p: [f32; 2]| [p[0] + 25., p[1] - 10.];
    let moved: Vec<P3> = points(&d, &ink)
        .iter()
        .map(|&[x, y, r]| [x + 25., y - 10., r])
        .collect();
    near(&points(&d, &pasted[0]), &moved, 0.07);
    let (was, from) = d.stroke_source(layer, 0).unwrap();
    let (now, samples) = d.stroke_source(to, index).unwrap();
    assert_eq!(now.map, was.map);
    for (a, b) in samples.iter().zip(&from) {
        let [x, y] = shift(b.pos);
        assert!((a.pos[0] - x).hypot(a.pos[1] - y) < 0.1);
    }
    assert_eq!(samples.len(), 11);
}

#[test]
fn moving_and_resizing_ink_on_a_turned_page_follows_the_world() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let text = page(&mut d, layer);
    let ink = d
        .add_anchored_stroke_geometry(text, &record([320., 40.]), 0, [0., 0.])
        .unwrap();
    turn_frame(&mut d, text);
    let [x, y, w, h] = d.bounds(&ink).unwrap();
    for to in [[x + 30., y - 12., w, h], [x + 30., y - 12., w * 2., h * 2.]] {
        d.set_rect(&ink, to).unwrap();
        let shown = Document::load(&d.encode()).unwrap().bounds(&ink).unwrap();
        // The box around a turned box is loose, so its centre is what must land.
        let centre = |r: [f32; 4]| [r[0] + r[2] / 2., r[1] + r[3] / 2.];
        let (a, b) = (centre(shown), centre(to));
        assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 1., "{shown:?} != {to:?}");
        assert!((shown[2] / to[2] - 1.).abs() < 0.02);
    }
}

#[test]
fn ink_already_shown_follows_every_later_edit() {
    let mut canvas = Document::new();
    let owner = canvas.add_layer();
    let blob = canvas.blobs.insert(b"source".as_slice().into());
    let kind = BlockKind::Pdf {
        blob,
        pages: vec![[200., 200.]; 2],
    };
    let pdf = canvas.add_block(owner, [0., 0., 200., 440.], kind).unwrap();
    let page = canvas.pdf_pages(pdf).unwrap()[1].id;
    for y in [260., 320.] {
        canvas
            .add_stroke_geometry(owner, &record([20., y]))
            .unwrap();
    }
    let ids = [0, 1].map(|index| canvas.stroke_id(owner, index).unwrap());
    for _ in ids {
        let free = ElementHandle::Stroke {
            layer: owner,
            index: 0,
        };
        canvas.anchor_ink_to_pdf(&free, pdf, page).unwrap();
    }
    let ink = ElementHandle::Ink {
        page: pdf,
        id: ids[0],
    };
    let mut peer = Document::load(&canvas.encode()).unwrap();
    canvas.enable_canvas_history();

    let shown = |canvas: &Document| -> Vec<_> {
        let (pdf, fallback) = (canvas.pdf_ink(), canvas.fallback_ink());
        let read = |ink: &std::sync::Arc<myelin_core::doc::FallbackInk>| {
            (ink.id, ink.layer, ink.points.clone(), ink.bounds)
        };
        [pdf, fallback]
            .map(|inks| inks.iter().map(read).collect::<Vec<_>>())
            .into()
    };
    let mut before = shown(&canvas);
    let mut check = |name: &str, canvas: &Document| {
        let now = shown(canvas);
        assert_ne!(now, before, "{name} changed nothing");
        let fresh = shown(&Document::load(&canvas.encode()).unwrap());
        assert_eq!(now, fresh, "{name} left old ink");
        before = now;
    };

    canvas.recolor_ink(pdf, ids[0], 9);
    check("recolour", &canvas);
    canvas.set_ink_thickness(std::slice::from_ref(&ink), 7.);
    check("thickness", &canvas);
    let [x, y, w, h] = canvas.bounds(&ink).unwrap();
    canvas.set_rect(&ink, [x + 5., y + 3., w, h]).unwrap();
    check("move", &canvas);
    canvas
        .set_rect(&ElementHandle::Block(pdf), [5., 7., 400., 880.])
        .unwrap();
    check("PDF resize", &canvas);
    assert!(canvas.move_pdf_page(pdf, page, 0));
    check("page order", &canvas);
    canvas.insert_pdf_blank(pdf, 0, [200., 200.]).unwrap();
    check("blank page", &canvas);
    assert!(canvas.set_pdf_horizontal(pdf, true));
    check("page layout", &canvas);
    assert!(canvas.remove_pdf_page(pdf, page));
    check("page removal", &canvas);
    assert_eq!(canvas.replay_canvas_history(false), HistoryResult::Applied);
    check("undo", &canvas);
    sync(&mut canvas, &mut peer);
    assert_eq!(shown(&peer), shown(&canvas));
    peer.recolor_ink(pdf, ids[1], 12);
    sync(&mut peer, &mut canvas);
    check("remote recolour", &canvas);
    canvas.remove_ink(pdf, ids[0]);
    check("removal", &canvas);
    let rest = ElementHandle::Ink {
        page: pdf,
        id: ids[1],
    };
    let [x, y, _] = points(&canvas, &rest)[1];
    canvas.cut_registered_ink(pdf, ids[1], &[([x, y], 5.)]);
    assert_eq!(canvas.pdf_ink().len(), 2);
    check("cut", &canvas);
}
