//! Persisted fields after a reload and an incremental sync.

mod common;

use common::*;
use myelin_core::{
    anchor::BlockAnchorTarget,
    block::{
        AudioSource, BlockId, BlockKind, ImageBlock, Layout, LineSpacing, OutputEdit,
        OutputPlacement, OutputSource, Page, Preset, Segment, Sizing,
    },
    code::{Lang, RunItem, RunOutput, RunResult, Stream},
    doc::{
        CanvasColorMode, CanvasPattern, CanvasStyle, CanvasStyleEdit, CanvasTile, Document,
        ElementHandle, PdfPageSource, TextFace,
    },
    node::{Extra, InlineObject, Kind, MarkEdit, Marks, NodeData, Pos},
    shape::Shape,
    stroke::{InputSample, PIPELINE, Style, encode_record, from_pen_points, pack_stroke},
    transform::Transform,
};

/// Applies `edit` to `a`, then checks the reloaded document and a replica fed only the new updates.
fn persisted(a: &mut Document, edit: impl FnOnce(&mut Document), check: impl Fn(&Document)) {
    let mut b = Document::load(&a.encode()).unwrap();
    let seen = b.session(Document::FORMAT).unwrap().state_vector();
    edit(a);
    let update = a.session(Document::FORMAT).unwrap().update_since(&seen);
    b.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    check(&Document::load(&a.encode()).unwrap());
    check(&b);
}

#[test]
fn a_moved_stroke_keeps_its_offset() {
    let mut a = Document::new();
    let layer = a.add_layer();
    a.add_stroke(layer, &pack_stroke(&[[10., 20., 1.], [40., 20., 1.]], 1));
    let stroke = ElementHandle::Stroke { layer, index: 0 };
    let [x, y, w, h] = a.bounds(&stroke).unwrap();
    persisted(
        &mut a,
        |d| assert_eq!(d.translate_strokes(layer, &[0], [5.5, -3.25]), 1),
        |d| assert_eq!(d.bounds(&stroke), Some([x + 5.5, y - 3.25, w, h])),
    );
}

#[test]
fn pen_style_input_and_a_stretch_persist() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let style = Style {
        width: 6.,
        pressure: false,
        dashed: true,
        streamline_px: 4.5,
        zoom: 1.5,
        scale: 1.,
        map: None,
        pipeline: PIPELINE,
    };
    let sample = |x: f32, pressure| InputSample {
        pos: [x, 20.],
        pressure,
    };
    let samples = [sample(10., 0.25), sample(60.25, 0.75), sample(110., 1.)];
    let line = from_pen_points(
        &[[10., 20., 3.], [60.25, 20., 3.], [110., 20., 3.]],
        3,
        None,
    );
    let ink = encode_record(Some(style), &line.unwrap(), &samples);
    let stored = |d: &Document| {
        let (style, samples) = d.stroke_source(layer, 0).unwrap();
        let near = |p: f32| (p * 4.).round() / 4.;
        let input: Vec<_> = samples.iter().map(|s| (s.pos, near(s.pressure))).collect();
        for s in &samples {
            assert!((s.pressure - near(s.pressure)).abs() < 1. / 1023.);
        }
        (style, input)
    };
    persisted(
        &mut a,
        |d| _ = d.add_stroke_geometry(layer, &ink).unwrap(),
        |d| {
            let at = |x, pressure| ([x, 20.], pressure);
            assert_eq!(
                stored(d),
                (style, vec![at(10., 0.25), at(60.25, 0.75), at(110., 1.)])
            );
        },
    );
    // Mirrored and stretched to four times the width about x = 0, then given a new nib and colour.
    let map = Transform::new([0.; 2], [-4., 1.], 0.)
        .unwrap()
        .around([0.; 2])
        .unwrap();
    let e = ElementHandle::Stroke { layer, index: 0 };
    persisted(
        &mut a,
        |d| {
            assert_eq!(d.transform_strokes(layer, &[0], map), 1);
            d.set_ink_thickness(std::slice::from_ref(&e), 9.);
            assert_eq!(d.recolor_strokes(layer, &[0], 7), 1);
        },
        |d| {
            let (style, input) = stored(d);
            assert_eq!((style.map, style.scale), (Some([-4., 0., 0., 1.]), 2.));
            assert_eq!(input[1], ([-241., 20.], 0.75));
            assert_eq!(d.ink_thickness(&e), Some(9.));
            let first = d
                .display_stroke(layer, 0)
                .unwrap()
                .samples()
                .next()
                .unwrap();
            assert_eq!(first.color, 7);
        },
    );
}

fn run() -> RunOutput {
    RunOutput {
        language: Lang::Python,
        items: vec![RunItem::Line {
            stream: Stream::Stderr,
            text: "h\u{e9}llo".into(),
        }],
        dropped: 2,
        result: Some(RunResult {
            exit_code: None,
            duration_ms: 1234,
            error: Some("failed".into()),
            cancelled: true,
        }),
    }
}

#[test]
fn every_simple_block_keeps_its_values_rect_lock_and_order() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let shape = |shape, color, size, on| BlockKind::Shape {
        shape,
        color,
        size,
        dashed: on,
        filled: !on,
    };
    let text = |text: &str, size, color| BlockKind::Text {
        text: text.into(),
        size,
        color,
    };
    let latex = |src: &str, color| BlockKind::Latex {
        src: src.into(),
        color,
    };
    let flag = |id: &str, label: &str| BlockKind::Flag {
        type_id: id.into(),
        label: label.into(),
    };
    let blob = a.blobs.insert(b"picture".as_slice().into());
    let image = |crop, url: Option<&str>| {
        BlockKind::Image(ImageBlock {
            blob: blob.clone(),
            source_size: [640, 480],
            crop,
            source_url: url.map(Into::into),
        })
    };
    let line = |y| Shape::Line([[0., 1.], [1., y]]);
    let quad = Shape::Quad([[0., 0.2], [1., 0.], [0.9, 1.], [0.1, 0.8]]);
    let cases = [
        (
            shape(line(0.25), 3, 2.5, true),
            shape(line(0.75), 4, 7., false),
        ),
        (
            shape(
                Shape::Triangle([[0., 1.], [1., 1.], [0.3, 0.]]),
                1,
                1.,
                false,
            ),
            shape(quad, 2, 3., true),
        ),
        (
            shape(Shape::Rect, 1, 2., true),
            shape(Shape::Ellipse, 5, 2., false),
        ),
        (text("h\u{e9}llo", 24., 2), text("h\u{e9}y", 14.5, 5)),
        (latex("x^2", 0), latex("\\frac12", 6)),
        (flag("todo", "read"), flag("done", "")),
        (
            image([4.5, 0., 100., 50.25], Some("https://example.com/p.png")),
            image([0., 0., 640., 480.], None),
        ),
    ];
    let mut ids = Vec::new();
    persisted(
        &mut a,
        |d| {
            for (kind, _) in &cases {
                ids.push(
                    d.add_block(layer, [1., -2.5, 30., 40.], kind.clone())
                        .unwrap(),
                );
            }
        },
        |_| {},
    );
    let ids = ids;
    let check = |d: &Document, kinds: Vec<&BlockKind>, rect| {
        for (id, kind) in ids.iter().zip(kinds) {
            let b = d.find_block(*id).unwrap().1;
            assert_eq!((&b.kind, b.rect), (kind, rect));
        }
    };
    persisted(
        &mut a,
        |_| {},
        |d| {
            check(
                d,
                cases.iter().map(|c| &c.0).collect(),
                [1., -2.5, 30., 40.],
            )
        },
    );
    persisted(
        &mut a,
        |d| {
            for (id, (_, kind)) in ids.iter().zip(&cases) {
                d.set_kind(*id, kind.clone());
                d.set_rect(&ElementHandle::Block(*id), [7., 8., 90., 10.]);
            }
            assert!(d.reorder(layer, &[ElementHandle::Block(ids[0])], true));
            assert!(d.set_locked(&ElementHandle::Block(ids[1]), true));
        },
        |d| {
            check(d, cases.iter().map(|c| &c.1).collect(), [7., 8., 90., 10.]);
            let order: Vec<_> = d.layers()[0]
                .paint_order()
                .into_iter()
                .filter_map(|r| match r {
                    myelin_core::doc::PaintRun::Block(id) => Some(id),
                    _ => None,
                })
                .collect();
            assert_eq!(order[..2], [ids[1], ids[0]]);
            let locked = |i: usize| d.is_locked(&ElementHandle::Block(ids[i]));
            assert_eq!([locked(0), locked(1)], [false, true]);
        },
    );
}

#[test]
fn page_and_pdf_anchors_keep_their_stored_values() {
    let (mut a, page_id) = new_page(&["one", "two"]);
    let layer = a.layers()[0].id;
    let flag = |d: &mut Document, x: f32| {
        let kind = BlockKind::Flag {
            type_id: "todo".into(),
            label: String::new(),
        };
        d.add_block(layer, [x, 300., 20., 20.], kind).unwrap()
    };
    let blob = a.blobs.insert(b"pdf".as_slice().into());
    let pages = vec![[200., 300.], [200., 200.]];
    let pdf = a
        .add_block(
            layer,
            [900., 0., 400., 1000.],
            BlockKind::Pdf { blob, pages },
        )
        .unwrap();
    let second = a.pdf_pages(pdf).unwrap()[1].id;
    let (on_text, on_pdf) = (flag(&mut a, 100.), flag(&mut a, 950.));
    a.add_stroke(layer, &pack_stroke(&[[60., 310., 1.], [90., 320., 1.]], 1));
    let node = a.nodes(page_id)[1].id;
    let block = |d: &Document, id| d.find_block(id).unwrap().1.clone();
    a.set_origins(&[(node, [40., 250.])]);
    persisted(
        &mut a,
        |d| {
            let e = ElementHandle::Block(on_text);
            d.anchor(&e, page_id, 1, [40., 250.], true).unwrap();
            let ink = ElementHandle::Stroke { layer, index: 0 };
            d.anchor(&ink, page_id, 1, [40., 250.], false).unwrap();
            assert!(d.anchor_block_to_pdf(on_pdf, pdf, second));
        },
        |d| {
            let b = block(d, on_text).anchor.unwrap();
            let place = b.text().unwrap();
            assert_eq!(
                (b.frame, b.d, b.fallback),
                (page_id, [60., 50.], [100., 300.])
            );
            assert_eq!((place.makes_space, place.space_before), (true, 50.));
            let slots = d.page_slots(page_id);
            let at: Vec<_> = slots.iter().map(|s| (s.node, s.gap)).collect();
            assert_eq!(at, [(1, None), (1, Some(70.))]);
            assert!(!page(d, page_id).ink[0].place.makes_space);

            let b = block(d, on_pdf);
            let BlockAnchorTarget::Pdf(p) = b.anchor.unwrap().target else {
                panic!("not on the PDF")
            };
            // The second page starts 340 points down, at two world units a point.
            assert_eq!((p.page, p.point), (second, [25., -190.]));
            assert_eq!(
                (p.reference_scale, p.world),
                ([2.; 2], [950., 300., 20., 20.])
            );
            assert_eq!(b.rect, [950., 300., 20., 20.]);
        },
    );
}

#[test]
fn canvas_style_and_custom_colours_persist() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let tile = CanvasTile {
        blob: a.blobs.insert(b"tile".as_slice().into()),
        world_size: [256., 12.5],
    };
    let style = CanvasStyle {
        pattern: Some(CanvasPattern::Image),
        background_mode: Some(CanvasColorMode::Custom),
        background: Some("#102030".into()),
        pattern_mode: Some(CanvasColorMode::Theme),
        pattern_color: Some("#405060".into()),
        tile: Some(Some(tile.clone())),
    };
    let mut colour = 0;
    persisted(
        &mut a,
        |d| {
            for edit in [
                CanvasStyleEdit::Pattern(style.pattern),
                CanvasStyleEdit::BackgroundMode(style.background_mode),
                CanvasStyleEdit::Background(style.background.clone()),
                CanvasStyleEdit::PatternMode(style.pattern_mode),
                CanvasStyleEdit::PatternColor(style.pattern_color.clone()),
                CanvasStyleEdit::Tile(style.tile.clone()),
            ] {
                assert!(d.edit_canvas_style(edit));
            }
            colour = d.declare_color([1, 2, 3, 200]);
            d.add_stroke(layer, &pack_stroke(&[[0., 0., 1.], [9., 9., 1.]], colour));
        },
        |d| {
            assert_eq!(d.canvas_style(), style);
            assert_eq!(
                d.colors().iter().map(|c| c.1).collect::<Vec<_>>(),
                [[1, 2, 3, 200]]
            );
        },
    );
    persisted(
        &mut a,
        |d| {
            assert!(d.edit_canvas_style(CanvasStyleEdit::Tile(Some(None))));
            assert!(d.edit_canvas_style(CanvasStyleEdit::Pattern(None)));
        },
        |d| {
            let now = d.canvas_style();
            assert_eq!((now.pattern, now.tile), (None, Some(None)));
            assert_eq!(now.background, style.background);
        },
    );
}

#[test]
fn a_text_boxs_face_persists() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let text = BlockKind::Text {
        text: "hi".into(),
        size: 24.,
        color: 0,
    };
    let face = TextFace {
        family: Some("serif".into()),
        bold: false,
        italic: true,
    };
    let id = a
        .add_text_block(layer, [0., 0., 100., 40.], text, &face)
        .unwrap();
    persisted(&mut a, |_| {}, |d| assert_eq!(d.text_face(id), face));
    persisted(
        &mut a,
        |d| {
            assert!(d.style_text_block(id, &MarkEdit::Family(Some("monospace".into()))));
            assert!(d.style_text_block(id, &MarkEdit::Italic(false)));
        },
        |d| {
            let face = d.text_face(id);
            assert_eq!(
                (face.family.as_deref(), face.italic),
                (Some("monospace"), false)
            );
        },
    );
}

#[test]
fn page_frame_settings_persist() {
    let (mut a, id) = new_page(&["kept"]);
    for settings in [
        Page {
            name: "Lab notes".into(),
            layout: Layout::Continuous,
            page_numbers: true,
            line_spacing: LineSpacing::Double,
            margin: 96.,
            ..Page::preset(Preset::Letter)
        },
        Page {
            page_h: 900.,
            ..Page::custom()
        },
    ] {
        persisted(
            &mut a,
            |d| d.set_kind(id, BlockKind::Page(settings.clone())),
            |d| {
                let p = page(d, id);
                assert_eq!(
                    (&p.name, p.preset, p.page_h, p.margin, p.layout),
                    (
                        &settings.name,
                        settings.preset,
                        settings.page_h,
                        settings.margin,
                        settings.layout
                    )
                );
                assert_eq!(
                    (p.page_numbers, p.line_spacing),
                    (settings.page_numbers, settings.line_spacing)
                );
                assert_eq!(texts(d, id), ["kept"]);
            },
        );
    }
}

fn kinds(d: &Document, id: BlockId) -> Vec<Kind> {
    d.nodes(id).iter().map(|n| n.kind.clone()).collect()
}

#[test]
fn page_node_kinds_and_their_attributes_persist() {
    let (mut a, id) = new_page(&[]);
    let quote = |callout: Option<&str>| Kind::Quote {
        callout: callout.map(Into::into),
    };
    let mut expected = vec![
        Kind::Heading(3),
        Kind::Bullet { level: 2 },
        Kind::Ordered { level: 1, start: 7 },
        Kind::Task {
            level: 2,
            checked: true,
        },
        quote(Some("warning")),
        Kind::Code {
            lang: "rust".into(),
            id: None,
        },
        Kind::Math,
        Kind::Rule,
        Kind::Break,
    ];
    persisted(
        &mut a,
        |d| {
            for (i, kind) in expected.iter().enumerate() {
                let text = if kind.is_text() { "x" } else { "" };
                d.insert_node(id, i, NodeData::plain(kind.clone(), text))
                    .unwrap();
            }
        },
        |d| {
            assert_eq!(kinds(d, id), expected);
            assert_eq!(d.nodes(id)[6].text, "x", "math source");
        },
    );
    let changes = [
        (0, Kind::Heading(2)),
        (
            3,
            Kind::Task {
                level: 3,
                checked: false,
            },
        ),
        (4, quote(Some("tip"))),
        (
            5,
            Kind::Code {
                lang: "python".into(),
                id: None,
            },
        ),
    ];
    for (i, kind) in &changes {
        expected[*i] = kind.clone();
    }
    persisted(
        &mut a,
        |d| {
            for (i, kind) in changes {
                d.set_node_kind(id, i, kind).unwrap();
            }
        },
        |d| assert_eq!(kinds(d, id), expected),
    );
}

#[test]
fn figure_source_alt_formula_and_decoration_marks_persist() {
    let (mut a, id) = new_page(&["under strike code"]);
    let figure = Kind::Figure {
        src: "https://example.com/a.png".into(),
        alt: "A plot".into(),
        width: None,
        aspect: None,
        caption: Box::new(NodeData::new(Kind::Para)),
    };
    let at = |node, at| Pos { node, at };
    persisted(
        &mut a,
        |d| {
            for (from, to, edit) in [
                (0, 5, MarkEdit::Underline(true)),
                (6, 12, MarkEdit::Strike(true)),
                (13, 17, MarkEdit::Code(true)),
            ] {
                d.set_marks(id, at(0, from), at(0, to), &edit).unwrap();
            }
            d.insert_object(id, at(0, 17), "x^2").unwrap();
            d.insert_node(id, 1, NodeData::new(figure.clone())).unwrap();
        },
        |d| {
            let node = &d.nodes(id)[0];
            let mut from = 0;
            let marked: Vec<_> = node
                .marks
                .iter()
                .filter_map(|(len, m)| {
                    let run = &node.text[from..from + len];
                    from += len;
                    (*m != Marks::default()).then_some((run, m.underline, m.strike, m.code))
                })
                .collect();
            assert_eq!(
                marked,
                [
                    ("under", true, false, false),
                    ("strike", false, true, false),
                    ("code", false, false, true)
                ]
            );
            assert_eq!(node.objects, [(17, "x^2".to_string())]);
            assert_eq!(kinds(d, id)[1], figure);
        },
    );
    persisted(
        &mut a,
        |d| {
            d.set_figure(id, 1, "https://example.com/b.png", "Another", "")
                .unwrap();
            d.set_object(id, 0, 17, "y_1").unwrap();
        },
        |d| {
            assert!(matches!(&kinds(d, id)[1], Kind::Figure { src, alt, .. }
                if src == "https://example.com/b.png" && alt == "Another"));
            assert_eq!(d.nodes(id)[0].objects, [(17, "y_1".to_string())]);
        },
    );
}

#[test]
fn every_mark_and_a_stored_picture_persist() {
    let (mut a, id) = new_page(&["abcdefgh"]);
    let blob = a.blobs.insert(b"figure".as_slice().into());
    let figure = Kind::Figure {
        src: format!("blob:{blob}"),
        alt: String::new(),
        width: Some(0.5),
        aspect: Some(1.25),
        caption: Box::new(NodeData::plain(Kind::Para, "caption")),
    };
    let run = |bold, italic, extra: Extra| {
        Marks {
            bold,
            italic,
            ..Marks::default()
        }
        .with(|e| *e = extra)
    };
    let runs = vec![
        (2, run(true, false, Extra::default())),
        (
            2,
            run(
                false,
                true,
                Extra {
                    link: Some("https://a.b".into()),
                    title: Some("A".into()),
                    ..Extra::default()
                },
            ),
        ),
        (
            2,
            run(
                false,
                false,
                Extra {
                    color: Some(4),
                    size: Some(18),
                    family: Some("serif".into()),
                    ..Extra::default()
                },
            ),
        ),
        (2, Marks::default()),
    ];
    let mut data = NodeData::plain(Kind::Para, "rich ink");
    data.marks = runs.clone();
    persisted(
        &mut a,
        |d| {
            d.insert_node(id, 1, data).unwrap();
            d.insert_node(id, 2, NodeData::new(figure.clone())).unwrap();
            d.set_node_line_spacing(id, 0, Some(LineSpacing::Relaxed))
                .unwrap();
            let link = MarkEdit::Link(Some("https://c.d".into()));
            let at = |at| Pos { node: 0, at };
            d.set_marks(id, at(0), at(4), &link).unwrap();
        },
        |d| {
            let nodes = d.nodes(id);
            assert_eq!(nodes[0].line_spacing(), Some(LineSpacing::Relaxed));
            assert_eq!(nodes[0].marks[0].1.link(), Some("https://c.d"));
            assert_eq!(nodes[1].marks, runs);
            assert_eq!(nodes[2].kind, figure);
        },
    );
}

#[test]
fn a_pdfs_source_name_text_layout_and_page_order_persist() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let kind = BlockKind::Pdf {
        blob: a.blobs.insert(b"paper".as_slice().into()),
        pages: vec![[200., 300.], [150., 100.], [612., 792.]],
    };
    let id = a
        .add_block(layer, [0., 0., 612., 900.], kind.clone())
        .unwrap();
    let originals = a.pdf_original_pages(id).unwrap();
    let page = |i: usize| originals[i].id;
    persisted(
        &mut a,
        |d| {
            assert!(d.set_pdf_file_name(id, "paper.pdf"));
            let text = [(page(0), "first".into()), (page(2), String::new())];
            assert!(d.set_pdf_extracted_text(id, &text));
            assert!(d.set_pdf_horizontal(id, true));
            d.insert_pdf_blank(id, 1, [612., 700.5]).unwrap();
            assert!(d.move_pdf_page(id, page(2), 0));
            assert!(d.remove_pdf_page(id, page(1)));
        },
        |d| {
            assert_eq!(d.find_block(id).unwrap().1.kind, kind);
            assert_eq!(d.pdf_original_pages(id).unwrap(), originals);
            assert_eq!(d.pdf_file_name(id).as_deref(), Some("paper.pdf"));
            let text = [0, 1, 2].map(|i| d.pdf_extracted_text(id, page(i)));
            assert_eq!(text, [Some("first".into()), None, Some(String::new())]);
            assert!(d.pdf_horizontal(id));
            let shown: Vec<_> = d
                .pdf_pages(id)
                .unwrap()
                .iter()
                .map(|p| (p.source, p.size))
                .collect();
            assert_eq!(
                shown,
                [
                    (PdfPageSource::Original(2), [612., 792.]),
                    (PdfPageSource::Original(0), [200., 300.]),
                    (PdfPageSource::Blank, [612., 700.5]),
                ]
            );
        },
    );
}

#[test]
fn a_code_cards_link_sizing_and_saved_run_persist() {
    let (mut a, frame) = new_page(&[]);
    let layer = a.layers()[0].id;
    let lang = "python".into();
    a.insert_node(
        frame,
        0,
        NodeData::plain(Kind::Code { lang, id: None }, "1/0"),
    )
    .unwrap();
    let node = a.nodes(frame)[0].id;
    let live = |placement| OutputSource::Live {
        frame,
        node,
        placement,
    };
    let source = live(OutputPlacement::Attached);
    let sizing = Sizing::Automatic;
    let card = |d: &Document, id| {
        let b = d.find_block(id).unwrap().1;
        let BlockKind::CodeOutput { source, sizing } = &b.kind else {
            panic!("{:?}", b.kind)
        };
        let from = d.output_provenance(id).map(|p| (p.frame, p.node));
        assert_eq!(from, Some((frame, node)));
        (source.clone(), *sizing, b.rect)
    };
    let id = a
        .add_block(
            layer,
            [900., 0., 360., 220.],
            BlockKind::CodeOutput { source, sizing },
        )
        .unwrap();
    persisted(
        &mut a,
        |_| {},
        |d| {
            assert_eq!(
                card(d, id),
                (
                    live(OutputPlacement::Attached),
                    sizing,
                    [900., 0., 360., 220.]
                )
            )
        },
    );
    persisted(
        &mut a,
        |d| {
            d.set_output_rect(id, [950., 5., 360., 220.], OutputEdit::Pin);
            d.set_output_rect(id, [950., 5., 400., 300.], OutputEdit::Resize);
        },
        |d| {
            assert_eq!(
                card(d, id),
                (
                    live(OutputPlacement::Pinned),
                    Sizing::Manual,
                    [950., 5., 400., 300.]
                )
            )
        },
    );
    persisted(
        &mut a,
        |d| assert!(d.snapshot_output(id, [950., 5., 400., 300.], run())),
        |d| {
            assert_eq!(card(d, id).0, OutputSource::Snapshot(run()));
        },
    );
}

#[test]
fn an_audio_blocks_source_and_creator_persist() {
    let mut a = Document::new();
    a.set_peer_id("laptop");
    let id = audio_block(&mut a);
    let source = AudioSource {
        blob: a.blobs.insert(b"speech".as_slice().into()),
        codec: "encoded".into(),
        mime_type: "audio/mpeg".into(),
        file_name: "a.mp3".into(),
        duration: 3.75,
    };
    persisted(
        &mut a,
        |d| assert!(d.set_audio_source(id, source.clone())),
        |d| {
            assert_eq!(d.audio_source(id).as_ref(), Some(&source));
            let mut d = Document::load(&d.encode()).unwrap();
            let mut made_by = |peer| {
                d.set_peer_id(peer);
                d.is_local_audio(id)
            };
            assert_eq!([made_by("laptop"), made_by("phone")], [true, false]);
        },
    );
}

fn audio_block(d: &mut Document) -> BlockId {
    let layer = d.add_layer();
    d.add_block(
        layer,
        [0., 0., 280., 64.],
        BlockKind::Audio {
            blob: None,
            transcript: Vec::new(),
        },
    )
    .unwrap()
}

#[test]
fn a_transcription_claim_persists_until_a_transcript_and_stays_outside_undo() {
    let mut a = Document::new();
    a.set_peer_id("laptop");
    let id = audio_block(&mut a);
    a.enable_canvas_history();
    let claim = |d: &Document| d.audio_claim(id).map(|c| c.to_string());
    persisted(
        &mut a,
        |d| {
            assert!(d.claim_audio_transcription(id));
            assert!(!d.canvas_undo(false), "a claim is not an undo step");
        },
        |d| assert_eq!(claim(d).as_deref(), Some("laptop")),
    );

    let blob = a.blobs.insert(std::sync::Arc::from(&b"speech"[..]));
    assert!(a.set_audio_source(
        id,
        AudioSource {
            blob: blob.clone(),
            codec: "encoded".into(),
            mime_type: "audio/mpeg".into(),
            file_name: "a.mp3".into(),
            duration: 1.,
        }
    ));
    // Only the claiming device may give it up.
    let mut other = Document::load(&a.encode()).unwrap();
    other.set_peer_id("phone");
    assert!(!other.release_audio_transcription(id));

    persisted(
        &mut a,
        |d| assert!(d.release_audio_transcription(id)),
        |d| assert_eq!(claim(d), None),
    );
    assert!(a.claim_audio_transcription(id));
    let said = Segment {
        start: 0.,
        end: 1.,
        text: "hello".into(),
    };
    persisted(
        &mut a,
        |d| assert!(d.publish_audio_transcript(id, &blob, std::slice::from_ref(&said))),
        |d| {
            assert_eq!(claim(d), None);
            assert_eq!(d.audio_transcript(id)[0].segment, said);
        },
    );
    assert!(
        !a.claim_audio_transcription(id),
        "nothing left to transcribe"
    );
    // Undo reaches the import, never the transcript that landed after it.
    assert!(a.canvas_undo(false));
    assert!(a.canvas_undo(true));
    assert_eq!(a.audio_transcript(id)[0].segment, said);
    assert_eq!(claim(&a), None);
}

#[test]
fn a_malformed_claim_is_no_claim_and_a_paste_drops_it() {
    use yrs::{Any, Map, Out, ReadTxn, Transact};

    let mut a = Document::new();
    a.set_peer_id("laptop");
    let id = audio_block(&mut a);
    let block = ElementHandle::Block(id);
    assert!(a.claim_audio_transcription(id));

    let copied = a.copy_elements(std::slice::from_ref(&block), &Default::default());
    let layer = a.layers()[0].id;
    let pasted = a.paste_elements(&copied, layer, [10., 10.]);
    let [ElementHandle::Block(copy)] = pasted[..] else {
        panic!("{pasted:?}")
    };
    assert_eq!(
        (a.audio_claim(copy), a.audio_claim(id).is_some()),
        (None, true)
    );

    for bad in [Any::from(""), Any::from(7.0), Any::Null] {
        let raw = yrs::Doc::new();
        let buckets = raw.get_or_insert_map("buckets");
        raw.transact_mut()
            .apply_update(
                yrs::updates::decoder::Decode::decode_v1(&a.encode()[Document::FORMAT.len()..])
                    .unwrap(),
            )
            .unwrap();
        let before = raw.transact().state_vector();
        {
            let mut txn = raw.transact_mut();
            let Some(Out::YMap(bucket)) = buckets
                .iter(&txn)
                .map(|(_, v)| v)
                .find(|v| matches!(v, Out::YMap(m) if m.get(&txn, "blocks").is_some()))
            else {
                panic!("no bucket")
            };
            let Some(Out::YMap(blocks)) = bucket.get(&txn, "blocks") else {
                panic!("no blocks")
            };
            let Some(Out::YMap(map)) = blocks.get(&txn, &id.to_string()) else {
                panic!("no block")
            };
            map.insert(&mut txn, "transcribingPeerId", bad.clone());
        }
        let update = yrs::ReadTxn::encode_state_as_update_v1(&raw.transact(), &before);
        let mut read = Document::load(&a.encode()).unwrap();
        read.session(Document::FORMAT)
            .unwrap()
            .apply_update(&update)
            .unwrap();
        assert_eq!(read.audio_claim(id), None, "{bad:?}");
    }
}

#[test]
fn hard_breaks_mentions_and_note_links_persist() {
    let (mut a, id) = new_page(&["\u{e9}z"]);
    let mention = InlineObject::Mention {
        id: "peer-id".into(),
        label: "M\u{e9}l".into(),
    };
    let link = |note_id: Option<&str>, frame: Option<&str>| InlineObject::NoteLink {
        title: "Notes/A".into(),
        note_id: note_id.map(Into::into),
        page_frame_id: frame.map(Into::into),
    };
    let objects = [
        InlineObject::HardBreak,
        mention,
        link(None, Some("frame")),
        link(Some("note"), None),
    ];
    let mut read = Vec::new();
    let mut at = 2;
    for object in &objects {
        read.push((at, object.clone()));
        at += myelin_core::node::OBJECT.len_utf8();
    }
    persisted(
        &mut a,
        |d| {
            for (at, object) in &read {
                d.insert_inline_object(id, Pos { node: 0, at: *at }, object.clone())
                    .unwrap();
            }
        },
        |d| assert_eq!(d.nodes(id)[0].inline, read),
    );
}

#[test]
fn a_strokes_uuid_persists_free_and_on_a_page() {
    let (mut a, page_id) = new_page(&["one"]);
    let layer = a.layers()[0].id;
    let ids = std::cell::OnceCell::new();
    persisted(
        &mut a,
        |d| {
            for x in [900., 950.] {
                d.add_stroke(layer, &pack_stroke(&[[x, 0., 1.], [x + 9., 9., 1.]], 1));
            }
            ids.set([0, 1].map(|i| d.stroke_id(layer, i).unwrap()))
                .unwrap();
            let ink = ElementHandle::Stroke { layer, index: 1 };
            d.anchor(&ink, page_id, 0, [0.; 2], false).unwrap();
        },
        |d| {
            let [free, attached] = *ids.get().unwrap();
            assert_eq!(d.layers()[0].stroke_index(free), Some(0));
            assert_eq!(page(d, page_id).ink[0].id, attached);
        },
    );
}

/// Tauri's `blockPosition` places an element whose node is gone; here the position does.
#[test]
fn what_hangs_at_a_removed_node_stays_at_its_place() {
    let (mut a, page_id) = new_page(&["one", "two", "three"]);
    let layer = a.layers()[0].id;
    let kind = BlockKind::Flag {
        type_id: "todo".into(),
        label: String::new(),
    };
    let flag = a.add_block(layer, [60., 60., 20., 20.], kind).unwrap();
    a.add_stroke(layer, &pack_stroke(&[[60., 60., 1.], [90., 70., 1.]], 1));
    for e in [
        ElementHandle::Block(flag),
        ElementHandle::Stroke { layer, index: 0 },
    ] {
        a.anchor(&e, page_id, 1, [0.; 2], false).unwrap();
    }
    let slots =
        |d: &Document| -> Vec<_> { d.page_slots(page_id).iter().map(|s| s.node).collect() };
    let removed = a.nodes(page_id)[1].id;
    persisted(
        &mut a,
        |d| d.remove_node(page_id, 1).unwrap(),
        |d| {
            assert!(d.nodes(page_id).iter().all(|n| n.id != removed));
            assert_eq!(slots(d), [1, 1]);
        },
    );
    // Its marker is still counted when the nodes around it change.
    persisted(
        &mut a,
        |d| {
            d.insert_node(page_id, 0, NodeData::plain(Kind::Para, "new"))
                .unwrap();
        },
        |d| assert_eq!(slots(d), [2, 2]),
    );
}

#[test]
fn a_locked_block_takes_one_recording_and_its_transcript() {
    let mut a = Document::new();
    a.set_peer_id("laptop");
    let id = audio_block(&mut a);
    let record = |a: &mut Document, bytes: &[u8]| {
        let blob = a.blobs.insert(std::sync::Arc::from(bytes));
        let source = AudioSource {
            blob: blob.clone(),
            codec: "encoded".into(),
            mime_type: "audio/webm".into(),
            file_name: "a.webm".into(),
            duration: 1.,
        };
        (a.set_audio_source(id, source), blob)
    };
    assert!(a.claim_audio_transcription(id));
    // Its layer, which locks everything in it.
    let layer = a.layers()[0].id;
    assert!(a.set_layer_locked(layer, true));
    let (kept, first) = record(&mut a, b"first");
    assert!(kept);
    let said = Segment {
        start: 0.,
        end: 1.,
        text: "hello".into(),
    };
    assert!(a.publish_audio_transcript(id, &first, std::slice::from_ref(&said)));
    assert!(!record(&mut a, b"second").0);

    let stored = Document::load(&a.encode()).unwrap();
    assert_eq!(stored.audio_source(id).unwrap().blob, first);
    assert_eq!(stored.audio_transcript(id)[0].segment, said);
    assert!(stored.audio_claim(id).is_none());
}

#[test]
fn a_recording_kept_in_a_locked_block_does_not_stop_undo() {
    let mut a = Document::new();
    let (id, other) = (audio_block(&mut a), audio_block(&mut a));
    a.enable_canvas_history();
    a.set_rect(&ElementHandle::Block(other), [90., 0., 280., 64.]);
    a.canvas_undo_boundary();
    assert!(a.set_locked(&ElementHandle::Block(id), true));
    let source = AudioSource {
        blob: a.blobs.insert(std::sync::Arc::from(&b"talk"[..])),
        codec: "encoded".into(),
        mime_type: "audio/webm".into(),
        file_name: "a.webm".into(),
        duration: 1.,
    };
    assert!(a.set_audio_source(id, source));
    while a.canvas_undo(false) {}
    assert_eq!(a.find_block(other).unwrap().1.rect[0], 0.);
    assert!(a.audio_source(id).is_some());
}
