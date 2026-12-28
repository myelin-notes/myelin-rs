mod common;

use common::{Files, element, id, legacy, uuid};
use migrate::{Class, Converted, Legacy, Report, Verdict, output, verify};
use myelin_core::{
    anchor::{Hang, SharedGap, TextSpot},
    block::{
        AudioSource, BlockKind, Id, ImageBlock, OutputPlacement, OutputSource, Page, Segment,
        Sizing,
    },
    doc::{
        CanvasPattern, CanvasStyleEdit, Document, Import, ImportBlock, ImportBody, ImportPlace,
    },
    node::{Kind, Marks, NodeData},
    pen::{Pen, StrokeBuilder},
    shape::Shape,
    stroke::{Encoded, InputSample, PIPELINE, Style, encode_record, from_pen_points},
    table::Table,
    transform::Transform,
};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Arc};
use yrs::{
    Any, Array, Assoc, IndexedSequence, Map, ReadTxn, Text, Transact, WriteTxn, Xml,
    XmlElementPrelim, XmlFragment, XmlTextPrelim, updates::encoder::Encode,
};

const PAGE: u32 = 1;
const PDF: u32 = 2;
const PICTURE: &[u8] = b"not really a picture";
const SOUND: &[u8] = b"not really a sound";
const PAPER: &[u8] = b"not really a pdf";

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn reference(bytes: &[u8]) -> Any {
    let mut value = b"\0myelin-media:".to_vec();
    value.extend(hex(bytes).bytes());
    Any::Buffer(value.into())
}

fn map(entries: &[(&str, Any)]) -> Any {
    let map: HashMap<String, Any> = entries
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect();
    Any::Map(Arc::new(map))
}

fn list(items: Vec<Any>) -> Any {
    Any::Array(items.into())
}

fn numbers(items: &[f64]) -> Any {
    list(items.iter().map(|v| Any::from(*v)).collect())
}

fn num(v: f64) -> Any {
    Any::from(v)
}

fn text(v: &str) -> Any {
    Any::from(v)
}

/// The legacy document: a page with text and a table, a PDF, and one element of most kinds.
fn source(format: f64) -> Vec<u8> {
    let place = |x: f64, y: f64| [("offsetX", num(x)), ("offsetY", num(y))];
    let stroke = |n, at: [f64; 2], points: &[f64], more: Vec<(&'static str, Any)>| {
        let mut fields = vec![
            ("points", numbers(points)),
            ("size", num(4.)),
            ("color", text("#112233")),
            ("hasPressure", Any::Bool(true)),
        ];
        fields.extend(place(at[0], at[1]));
        fields.extend(more);
        element(0, n, fields)
    };
    let points = [0., 0., 0.4, 20., 5., 0.6, 40., 0., 0.8];
    let bytes = legacy(vec![], |_, _| {});
    // Anchors need positions in the page, so the page is written first.
    let doc = yrs::Doc::with_options(yrs::Options {
        offset_kind: yrs::OffsetKind::Utf16,
        ..Default::default()
    });
    use yrs::updates::decoder::Decode;
    doc.transact_mut()
        .apply_update(yrs::Update::decode_v1(&bytes).unwrap())
        .unwrap();
    let elements = doc.get_or_insert_array("elements");
    let fragment = doc.get_or_insert_xml_fragment(format!("pf-{}", uuid(PAGE)).as_str());
    let style = doc.get_or_insert_map("canvasStyle");
    let mut txn = doc.transact_mut();
    style.insert(&mut txn, "pattern", "dots");

    let para = fragment.insert(&mut txn, 0, XmlElementPrelim::empty("paragraph"));
    let run = para.insert(&mut txn, 0, XmlTextPrelim::new("zwölf 😀 words here"));
    let bold = HashMap::from([(Arc::from("bold"), map(&[]))]);
    run.format(&mut txn, 0, 5, bold);
    let italic = HashMap::from([(Arc::from("italic"), map(&[]))]);
    run.format(&mut txn, 9, 5, italic);
    let markdown = format < 2.;
    let heading = fragment.insert(&mut txn, 1, XmlElementPrelim::empty("heading"));
    heading.insert_attribute(&mut txn, "level", num(2.));
    heading.insert(&mut txn, 0, XmlTextPrelim::new("Title"));
    let table = fragment.insert(&mut txn, 2, XmlElementPrelim::empty("table"));
    for (r, row) in [["h", "k"], ["数x", "y"]].iter().enumerate() {
        let tr = table.insert(&mut txn, r as u32, XmlElementPrelim::empty("table_row"));
        for (c, content) in row.iter().enumerate() {
            let tag = if r == 0 { "table_header" } else { "table_cell" };
            let td = tr.insert(&mut txn, c as u32, XmlElementPrelim::empty(tag));
            let p = td.insert(&mut txn, 0, XmlElementPrelim::empty("paragraph"));
            p.insert(&mut txn, 0, XmlTextPrelim::new(*content));
        }
    }
    // Before the "w" of "words": 9 UTF-16 units, 11 bytes.
    let in_text = run.sticky_index(&txn, 9, Assoc::After).unwrap().encode_v1();
    let block = fragment
        .sticky_index(&txn, 0, Assoc::After)
        .unwrap()
        .encode_v1();
    // Format 1 kept marks as Markdown; the anchor follows its text.
    if markdown {
        run.insert_with_attributes(&mut txn, 0, "**ok** ", Default::default());
    }
    let bytes_of = |v: &[u8]| list(v.iter().map(|b| num(f64::from(*b))).collect());
    let anchor = |x: f64, y: f64, more: &[(&str, Any)]| {
        let mut fields = vec![
            ("frameId", Any::from(uuid(PAGE))),
            ("position", bytes_of(&in_text)),
            ("blockPosition", bytes_of(&block)),
            ("spaceBefore", num(3.)),
            ("x", num(x)),
            ("y", num(y)),
        ];
        fields.extend_from_slice(more);
        map(&fields)
    };

    let mut add = |e| {
        elements.push_back(&mut txn, e);
    };
    let mut page = vec![
        ("pageWidth", num(400.)),
        ("pageHeight", num(600.)),
        ("contentFormat", num(format)),
    ];
    page.extend(place(100., 50.));
    add(element(3, PAGE, page));
    let mut pdf = vec![
        ("pdfData", reference(PAPER)),
        ("fileName", text("paper.pdf")),
        (
            "pageSizes",
            list(vec![
                map(&[("w", num(200.)), ("h", num(100.))]),
                map(&[("w", num(100.)), ("h", num(100.))]),
            ]),
        ),
        ("pdfText", list(vec![text("one"), text("two")])),
        ("scaleX", num(2.)),
        ("scaleY", num(2.)),
    ];
    pdf.extend(place(1000., 0.));
    add(element(4, PDF, pdf));
    add(stroke(10, [7., 9.], &points, vec![]));
    add(stroke(
        11,
        [300., 300.],
        &points,
        vec![
            ("rotation", num(0.5)),
            ("scaleX", num(2.)),
            ("scaleY", num(3.)),
        ],
    ));
    add(stroke(
        12,
        [120., 80.],
        &points,
        vec![("pageAnchor", anchor(5., 6., &[]))],
    ));
    add(stroke(
        13,
        [0., 0.],
        &points,
        vec![(
            "pageAnchor",
            map(&[
                ("kind", text("pdf")),
                ("frameId", Any::from(uuid(PDF))),
                ("page", num(1.)),
                ("x", num(5.)),
                ("y", num(7.)),
                ("scaleX", num(1.)),
                ("scaleY", num(1.)),
            ]),
        )],
    ));
    let mut shape = vec![
        ("shapeType", text("triangle")),
        ("geom", numbers(&[0., 0., 30., 0., 10., 20.])),
        ("color", text("rgb(219, 51, 46)")),
        ("size", num(2.)),
        ("filled", Any::Bool(true)),
        ("locked", Any::Bool(true)),
    ];
    shape.extend(place(50., 700.));
    add(element(5, 20, shape));
    let mut boxed = vec![
        ("text", text("ab\nc")),
        ("color", text("#445566")),
        ("fontSize", num(20.)),
        ("boxWidth", num(150.)),
        ("boxHeight", num(60.)),
        (
            "richText",
            map(&[
                ("type", text("doc")),
                (
                    "content",
                    list(vec![
                        map(&[("type", text("text")), ("text", text("ab"))]),
                        map(&[("type", text("hardBreak"))]),
                        map(&[
                            ("type", text("text")),
                            ("text", text("c")),
                            (
                                "marks",
                                list(vec![map(&[
                                    ("type", text("textStyle")),
                                    ("attrs", map(&[("bold", Any::Bool(true))])),
                                ])]),
                            ),
                        ]),
                    ]),
                ),
            ]),
        ),
    ];
    boxed.extend(place(500., 500.));
    add(element(1, 21, boxed));
    let mut image = vec![
        ("imageData", reference(PICTURE)),
        ("naturalWidth", num(100.)),
        ("naturalHeight", num(80.)),
        ("cropX", num(10.)),
        ("cropY", num(0.)),
        ("cropW", num(50.)),
        ("cropH", num(40.)),
        ("scaleX", num(-2.)),
    ];
    image.extend(place(600., 100.));
    add(element(2, 22, image));
    let mut audio = vec![
        ("audioData", Any::Buffer(SOUND.into())),
        ("mimeType", text("audio/webm")),
        ("fileName", text("memo")),
        ("duration", num(2.5)),
        (
            "transcriptSegments",
            list(vec![map(&[
                ("startSeconds", num(0.)),
                ("endSeconds", num(1.)),
                ("text", text(" spoken ")),
            ])]),
        ),
    ];
    audio.extend(place(0., 900.));
    add(element(7, 23, audio));
    let mut widget = vec![("html", text("<b></b>")), ("state", text("{}"))];
    widget.extend(place(0., 1000.));
    add(element(10, 24, widget));
    let mut flag = vec![("label", text("todo")), ("flagTypeId", text("t1"))];
    flag.extend(place(3., 4.));
    add(element(9, 25, flag));
    let mut output = vec![("frameUuid", Any::from(uuid(PAGE))), ("blockId", text(""))];
    output.extend(place(0., 1500.));
    add(element(8, 26, output));
    let mut held = vec![
        ("shapeType", text("rect")),
        ("geom", numbers(&[0., 0., 40., 10.])),
        ("pageAnchor", anchor(8., 9., &[])),
    ];
    held.extend(place(130., 90.));
    add(element(5, 27, held));
    drop(txn);
    txn = doc.transact_mut();
    txn.encode_state_as_update_v1(&Default::default())
}

/// What the hand-written result holds; each mutation changes one of these.
struct Parts {
    free: Vec<([f32; 2], f32)>,
    stroke_color: [u8; 4],
    stroke_width: f32,
    para: String,
    marks: Vec<(usize, Marks)>,
    level: u8,
    cells: [String; 2],
    node: usize,
    at: usize,
    cell: Option<(usize, usize)>,
    ink_offset: [f32; 2],
    block_offset: [f32; 2],
    space_before: f32,
    vertex: f32,
    filled: bool,
    text: String,
    bold_from: usize,
    crop_x: f32,
    mirrored: bool,
    picture: &'static [u8],
    pdf_page: usize,
    pdf_shift: f32,
    pdf_text: &'static str,
    caption: &'static str,
    label: &'static str,
    html: &'static str,
    state: Option<&'static str>,
    pattern_added: bool,
    lock: Vec<u32>,
    skip: Vec<u32>,
    extra: bool,
    swap: bool,
    carry_sound: bool,
    /// Draws stroke 10 as a straight line between these, keeping its samples.
    line: Option<[[f32; 2]; 2]>,
}

fn parts() -> Parts {
    let bold = Marks {
        bold: true,
        ..Marks::default()
    };
    let italic = Marks {
        italic: true,
        ..Marks::default()
    };
    // Bytes: "zwölf" is 6, " 😀 " is 6, "words" is 5.
    let marks = vec![
        (6, bold),
        (6, Marks::default()),
        (5, italic),
        (5, Marks::default()),
    ];
    Parts {
        free: vec![([0., 0.], 0.4), ([20., 5.], 0.6), ([40., 0.], 0.8)],
        stroke_color: [0x11, 0x22, 0x33, 255],
        stroke_width: 4.,
        para: "zwölf 😀 words here".into(),
        marks,
        level: 2,
        cells: ["数x".into(), "y".into()],
        node: 0,
        at: 12,
        cell: None,
        ink_offset: [5., 6.],
        block_offset: [8., 9.],
        space_before: 3.,
        vertex: 10.,
        filled: true,
        text: "ab\nc".into(),
        bold_from: 3,
        crop_x: 10.,
        mirrored: true,
        picture: PICTURE,
        pdf_page: 1,
        pdf_shift: 0.,
        pdf_text: "two",
        caption: "spoken",
        label: "todo",
        html: "<b></b>",
        state: Some("{}"),
        pattern_added: false,
        lock: vec![20],
        skip: vec![],
        extra: false,
        swap: false,
        carry_sound: true,
        line: None,
    }
}

fn pen(samples: &[([f32; 2], f32)], color: u8, width: f32) -> Encoded {
    let pen = Pen {
        width,
        color,
        pressure: true,
        dashed: false,
        streamline_px: 3.,
    };
    let mut builder = StrokeBuilder::new(pen, samples[0].1);
    for (at, pressure) in samples {
        builder.point(*at, *pressure, 1., false);
    }
    builder.finish_record().unwrap().0
}

fn redrawn(ends: [[f32; 2]; 2], samples: &[([f32; 2], f32)], color: u8) -> Encoded {
    let style = Style {
        width: 4.,
        pressure: true,
        dashed: false,
        streamline_px: 3.,
        zoom: 1.,
        scale: 1.,
        map: None,
        pipeline: PIPELINE,
    };
    let line = from_pen_points(&ends.map(|[x, y]| [x, y, 20.]), color, None).unwrap();
    let samples: Vec<_> = samples
        .iter()
        .map(|&(pos, pressure)| InputSample { pos, pressure })
        .collect();
    encode_record(Some(style), &line, &samples)
}

fn block(n: u32, place: ImportPlace, block: ImportBlock) -> Import {
    Import {
        id: id(n),
        place,
        body: ImportBody::Block(Box::new(block)),
    }
}

fn ink(n: u32, place: ImportPlace, record: Encoded) -> Import {
    Import {
        id: id(n),
        place,
        body: ImportBody::Stroke(record),
    }
}

fn build(p: &Parts) -> (Converted, Files) {
    let mut d = Document::new();
    let layer = d.add_layer();
    let color = d.import_colors(&[p.stroke_color])[0];
    let box_color = d.import_colors(&[[0x44, 0x55, 0x66, 255]])[0];

    let mut page = ImportBlock::new([100., 50., 400., 600.], BlockKind::Page(Page::custom()));
    if let BlockKind::Page(frame) = &mut page.kind {
        (frame.name, frame.page_h) = ("Page Frame".into(), 600.);
    }
    let mut para = NodeData::plain(Kind::Para, &p.para);
    para.marks = p.marks.clone();
    let table = Table {
        columns: vec!["a".into(), "b".into()],
        header: vec!["h".into(), "k".into()],
        rows: vec![p.cells.to_vec()],
        head: vec![0],
        ..Table::default()
    };
    page.nodes = vec![
        (id(100), para, None),
        (
            id(101),
            NodeData::plain(Kind::Heading(p.level), "Title"),
            None,
        ),
        (id(102), NodeData::new(Kind::Table(Box::new(table))), None),
    ];
    let pdf_kind = BlockKind::Pdf {
        blob: hex(PAPER).as_str().into(),
        pages: vec![[200., 100.], [100., 100.]],
    };
    let pdf = ImportBlock::new([1000., 0., 400., 480.], pdf_kind);
    d.import(
        layer,
        vec![
            block(PAGE, ImportPlace::Canvas, page),
            block(PDF, ImportPlace::Canvas, pdf),
        ],
    )
    .unwrap();
    d.set_pdf_file_name(id(PDF), "paper.pdf");
    let pages = d.pdf_original_pages(id(PDF)).unwrap();
    d.set_pdf_extracted_text(id(PDF), &[(pages[0].id, "one".into())]);
    d.set_pdf_extracted_text(id(PDF), &[(pages[1].id, p.pdf_text.into())]);

    let moved = |at: [f32; 2]| -> Vec<([f32; 2], f32)> {
        p.free
            .iter()
            .map(|(q, pressure)| ([q[0] + at[0], q[1] + at[1]], *pressure))
            .collect()
    };
    let original: Vec<([f32; 2], f32)> = parts().free;
    let at = |offset: [f32; 2]| -> Vec<([f32; 2], f32)> {
        original
            .iter()
            .map(|(q, pressure)| ([q[0] + offset[0], q[1] + offset[1]], *pressure))
            .collect()
    };
    let turned = Transform::new([300., 300.], [2., 3.], 0.5)
        .unwrap()
        .around([0.; 2])
        .unwrap();
    let turned = Encoded(turned.record(&pen(&at([0.; 2]), color, 4.).0).unwrap());
    // Page 1 of the PDF shows at [50, 140] in its points, and the PDF is shown twice as large.
    let shown = Transform::new([1000. + 2. * 55. + p.pdf_shift, 2. * 147.], [2., 2.], 0.)
        .unwrap()
        .around([0.; 2])
        .unwrap();
    let on_pdf = Encoded(shown.record(&pen(&at([0.; 2]), color, 4.).0).unwrap());
    let hang = Hang {
        node: p.node,
        spot: Some(TextSpot {
            cell: p.cell,
            at: p.at,
            drop: 0.,
        }),
    };
    let text_place = |from: [f32; 2], offset: [f32; 2]| ImportPlace::Text {
        page: id(PAGE),
        at: hang,
        from,
        offset,
        space_before: p.space_before,
        makes_space: false,
        shared: None::<SharedGap>,
    };
    let mut items = vec![
        ink(
            10,
            ImportPlace::Canvas,
            match p.line {
                Some(ends) => redrawn(ends, &moved([7., 9.]), color),
                None => pen(&moved([7., 9.]), color, p.stroke_width),
            },
        ),
        ink(11, ImportPlace::Canvas, turned),
        ink(
            12,
            text_place([120., 80.], p.ink_offset),
            pen(&at([120., 80.]), color, 4.),
        ),
        ink(
            13,
            ImportPlace::Pdf {
                frame: id(PDF),
                page: pages[p.pdf_page].id,
            },
            on_pdf,
        ),
    ];

    let points = [0f32, 0., 1., 0., p.vertex / 30., 1.];
    let mut pts = [[0.; 2]; 3];
    pts.iter_mut()
        .enumerate()
        .for_each(|(i, q)| *q = [points[2 * i], points[2 * i + 1]]);
    let shape = BlockKind::Shape {
        shape: Shape::Triangle(pts),
        color: 1,
        size: 2.,
        dashed: false,
        filled: p.filled,
    };
    let shape = ImportBlock::new([50., 700., 30., 20.], shape);
    let rich = BlockKind::Text {
        text: p.text.clone(),
        size: 20.,
        color: box_color.into(),
    };
    let mut rich = ImportBlock::new([500., 500., 150., 60.], rich);
    let bold = Marks {
        bold: true,
        ..Marks::default()
    };
    rich.runs = vec![(p.bold_from, Marks::default()), (4 - p.bold_from, bold)];
    let image = BlockKind::Image(ImageBlock {
        blob: hex(p.picture).as_str().into(),
        source_size: [100, 80],
        crop: [p.crop_x, 0., 50., 40.],
        source_url: None,
    });
    let mut image = ImportBlock::new([600., 100., 100., 40.], image);
    if p.mirrored {
        image.transform = Transform::new([0.; 2], [-1., 1.], 0.).unwrap();
    }
    let audio = BlockKind::Audio {
        blob: None,
        transcript: Vec::new(),
    };
    let audio = ImportBlock::new([0., 900., 280., 64.], audio);
    let widget = BlockKind::Widget {
        html: p.html.into(),
        state: p.state.map(Into::into),
        sizing: Sizing::Automatic,
    };
    let widget = ImportBlock::new([0., 1000., 640., 416.], widget);
    let flag = BlockKind::Flag {
        type_id: "t1".into(),
        label: p.label.into(),
    };
    let flag = ImportBlock::new([3., 4., 0., 0.], flag);
    let output = BlockKind::CodeOutput {
        source: OutputSource::Empty {
            placement: OutputPlacement::Attached,
        },
        sizing: Sizing::Automatic,
    };
    let output = ImportBlock::new([0., 1500., 360., 220.], output);
    for (n, b) in [
        (20, shape),
        (21, rich),
        (22, image),
        (23, audio),
        (24, widget),
        (25, flag),
        (26, output),
    ] {
        items.push(block(n, ImportPlace::Canvas, b));
    }
    let held = BlockKind::Shape {
        shape: Shape::Rect,
        color: 0,
        size: 8.,
        dashed: false,
        filled: false,
    };
    let held = ImportBlock::new([130., 90., 40., 10.], held);
    let place = ImportPlace::Text {
        page: id(PAGE),
        at: hang,
        from: [130., 90.],
        offset: p.block_offset,
        space_before: p.space_before,
        makes_space: true,
        shared: None,
    };
    items.push(block(27, place, held));
    if p.extra {
        let flag = BlockKind::Flag {
            type_id: "t1".into(),
            label: "extra".into(),
        };
        let extra = ImportBlock::new([0., 0., 0., 0.], flag);
        items.push(block(99, ImportPlace::Canvas, extra));
    }
    if p.swap {
        items.swap(0, 1);
    }
    items.retain(|i| !p.skip.iter().any(|n| id(*n) == i.id));
    d.import(layer, items).unwrap();
    let source = AudioSource {
        blob: hex(SOUND).as_str().into(),
        codec: "encoded".into(),
        mime_type: "audio/webm".into(),
        file_name: "memo".into(),
        duration: 2.5,
    };
    assert!(d.set_audio_source(id(23), source));
    let segment = Segment {
        start: 0.,
        end: 1.,
        text: p.caption.into(),
    };
    assert!(d.publish_audio_transcript(id(23), &hex(SOUND), &[segment]));
    d.edit_canvas_style(CanvasStyleEdit::Pattern(Some(CanvasPattern::Dots)));
    if p.pattern_added {
        d.edit_canvas_style(CanvasStyleEdit::Background(Some("#000000".into())));
    }
    let locked: Vec<Id> = p.lock.iter().map(|n| id(*n)).collect();
    d.import_locks(layer, &locked).unwrap();

    let converted = Converted {
        bytes: d.encode(),
        media: if p.carry_sound {
            vec![(hex(SOUND), SOUND.to_vec())]
        } else {
            vec![]
        },
        report: Report {
            elements: 14,
            notes: vec![],
            media: vec![],
        },
    };
    let files = Files(
        [PICTURE, PAPER]
            .map(|b| (hex(b), b.to_vec()))
            .into_iter()
            .collect(),
    );
    (converted, files)
}

fn run(change: impl FnOnce(&mut Parts)) -> Verdict {
    run_from(3., change)
}

fn run_from(format: f64, change: impl FnOnce(&mut Parts)) -> Verdict {
    let mut p = parts();
    change(&mut p);
    let (converted, files) = build(&p);
    let legacy = Legacy::open(Some(&source(format)), &[] as &[&[u8]]).unwrap();
    verify(&legacy, &converted, &files)
}

fn unexpected(v: &Verdict) -> Vec<(Option<Id>, &'static str)> {
    v.findings
        .iter()
        .filter(|f| f.class == Class::Unexpected)
        .map(|f| (f.element, f.field))
        .collect()
}

#[test]
fn a_faithful_result_passes() {
    let v = run(|_| {});
    let bad: Vec<_> = v
        .findings
        .iter()
        .filter(|f| f.class != Class::Approved)
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
    assert!(v.passed() && v.exact > 100);
}

#[test]
fn every_single_change_is_unexpected() {
    type Change = fn(&mut Parts);
    let cases: &[(&str, u32, &str, Change)] = &[
        ("drop a stroke", 10, "element missing", |p| {
            p.skip = vec![10]
        }),
        ("drop a block", 24, "element missing", |p| p.skip = vec![24]),
        ("drop page ink", 12, "element missing", |p| {
            p.skip = vec![12]
        }),
        ("add an element", 99, "element added", |p| p.extra = true),
        ("change order", 0, "paint order", |p| p.swap = true),
        ("shift a sample", 10, "sample position", |p| {
            p.free[1].0[0] += 0.1
        }),
        ("change pressure", 10, "sample pressure", |p| {
            p.free[1].1 += 0.01
        }),
        ("drop a sample", 10, "sample count", |p| {
            p.free.remove(1);
        }),
        ("line cut short", 10, "drawn line", |p| {
            p.line = Some([[7., 9.], [20., 14.]])
        }),
        ("line elsewhere", 10, "drawn line", |p| {
            p.line = Some([[7., 60.], [47., 60.]])
        }),
        ("change nib", 10, "width", |p| p.stroke_width = 4.5),
        ("wrong ink colour", 10, "colour", |p| {
            p.stroke_color = [0x11, 0x22, 0x34, 255]
        }),
        ("change a letter", PAGE, "node text", |p| {
            p.para = p.para.replace("here", "hare")
        }),
        ("swap two marks", PAGE, "node marks", |p| {
            let (a, b) = (p.marks[0].1.clone(), p.marks[2].1.clone());
            (p.marks[0].1, p.marks[2].1) = (b, a);
        }),
        ("heading level", PAGE, "node level", |p| p.level = 3),
        ("table cell", PAGE, "cell text", |p| p.cells.swap(0, 1)),
        ("anchor offset", 12, "anchor offset", |p| p.at = 13),
        ("block anchor offset", 27, "anchor offset", |p| p.at = 13),
        ("anchor node", 12, "anchor node", |p| {
            (p.node, p.at) = (1, 0)
        }),
        ("anchor in a cell", 12, "anchor node", |p| {
            (p.node, p.cell, p.at) = (2, Some((1, 0)), 0);
        }),
        ("anchor distance", 12, "sample position", |p| {
            p.ink_offset[0] += 0.5
        }),
        ("space before", 27, "space before", |p| p.space_before = 4.),
        ("block distance", 27, "anchor distance", |p| {
            p.block_offset[1] += 0.5
        }),
        ("drop anchored block", 27, "element missing", |p| {
            p.skip = vec![27]
        }),
        ("shape vertex", 20, "geometry", |p| p.vertex = 11.),
        ("shape fill", 20, "filled", |p| p.filled = false),
        ("box text", 21, "text", |p| p.text = "ab\nd".into()),
        ("box bold", 21, "text marks", |p| p.bold_from = 1),
        ("image crop", 22, "crop", |p| p.crop_x = 11.),
        ("image mirror", 22, "geometry", |p| p.mirrored = false),
        ("other media", 22, "media", |p| p.picture = SOUND),
        ("pdf page", 13, "anchor page", |p| p.pdf_page = 0),
        ("pdf position", 13, "sample position", |p| {
            p.pdf_shift = 0.25
        }),
        ("pdf text", PDF, "pdf text", |p| p.pdf_text = "twc"),
        ("transcript", 23, "transcript", |p| p.caption = "spoke"),
        ("flag label", 25, "flag label", |p| p.label = "toda"),
        ("widget html", 24, "widget html", |p| p.html = "<i></i>"),
        ("widget state", 24, "widget state", |p| p.state = None),
        ("added style", 0, "canvas style added", |p| {
            p.pattern_added = true
        }),
        ("unlock", 20, "locked", |p| p.lock.clear()),
        ("lock ink", 10, "locked", |p| p.lock = vec![20, 10]),
        ("media not carried", 23, "media bytes", |p| {
            p.carry_sound = false
        }),
    ];
    for (name, element, field, change) in cases {
        let found = unexpected(&run(change));
        let named = |f: &(Option<Id>, &str)| {
            f.1 == *field && (*element == 0 || f.0 == Some(id(*element)))
        };
        assert!(found.iter().any(named), "{name}: {found:?}");
    }
}

#[test]
fn missing_media_is_never_a_success() {
    let (converted, _) = build(&parts());
    let legacy = Legacy::open(Some(&source(3.)), &[] as &[&[u8]]).unwrap();
    let v = verify(&legacy, &converted, &Files::default());
    assert!(!v.passed());
    assert_eq!(unexpected(&v), []);
    let missing = Class::Unavailable("missing media");
    assert_eq!(v.findings.iter().filter(|f| f.class == missing).count(), 2);
}

#[test]
fn a_note_explains_only_the_absence_of_its_element() {
    let mut p = parts();
    p.skip = vec![24];
    p.label = "toda";
    let (mut converted, files) = build(&p);
    let note = |n| migrate::Note {
        element: Some(id(n)),
        what: migrate::What::Undecided("x"),
    };
    converted.report.notes = vec![note(24), note(25)];
    let legacy = Legacy::open(Some(&source(3.)), &[] as &[&[u8]]).unwrap();
    let v = verify(&legacy, &converted, &files);
    assert_eq!(unexpected(&v), [(Some(id(25)), "flag label")]);
    assert!(
        v.findings.iter().any(|f| f.element == Some(id(24))
            && f.class == Class::Unavailable("skipped: unsupported"))
    );
}

#[test]
fn a_result_that_cannot_be_read_does_not_pass() {
    let (mut converted, files) = build(&parts());
    let legacy = Legacy::open(Some(&source(3.)), &[] as &[&[u8]]).unwrap();
    converted.bytes.truncate(converted.bytes.len() / 2);
    assert!(!verify(&legacy, &converted, &files).passed());
}

/// The result of upgrading format 1's "**ok** " prefix, which moves the anchor by three bytes.
fn upgraded(p: &mut Parts) {
    p.para.insert_str(0, "ok ");
    let bold = p.marks[0].1.clone();
    p.marks.splice(0..0, [(2, bold), (1, Marks::default())]);
    p.at += 3;
}

#[test]
fn an_old_page_format_is_compared_after_its_upgrade() {
    for (format, faithful) in [(2., (|_| {}) as fn(&mut Parts)), (1., upgraded)] {
        let v = run_from(format, faithful);
        assert!(v.passed(), "{format}: {:?}", v.findings);
        type Change = fn(&mut Parts);
        let cases: &[(&str, u32, Change)] = &[
            ("node text", PAGE, |p| {
                p.para = p.para.replace("here", "hare")
            }),
            ("page text lost", PAGE, |p| {
                p.para = p.para.replace("here", "her")
            }),
            ("page text added", PAGE, |p| p.cells[1] = "yq".into()),
            ("node level", PAGE, |p| p.level = 3),
            ("anchor offset", 12, |p| p.at += 1),
            ("anchor offset", 27, |p| (p.node, p.at) = (1, 0)),
        ];
        for (field, element, change) in cases {
            let found = unexpected(&run_from(format, |p| {
                faithful(p);
                change(p);
            }));
            assert!(
                found.contains(&(Some(id(*element)), *field)),
                "{format} {field}: {found:?}"
            );
        }
    }
}

/// Converts `elements` for real, to be checked against them or against an altered source.
fn converted(elements: Vec<yrs::MapPrelim>) -> (Legacy, Converted) {
    let legacy = Legacy::open(Some(&legacy(elements, |_, _| {})), &[] as &[&[u8]]).unwrap();
    let done = migrate::convert(&legacy, &Files::default()).unwrap();
    (legacy, done)
}

fn fields(v: &Verdict) -> Vec<&'static str> {
    v.findings
        .iter()
        .filter(|f| f.class != Class::Approved)
        .map(|f| f.field)
        .collect()
}

fn check(source: &Legacy, done: &Converted) -> Vec<&'static str> {
    fields(&verify(source, done, &Files::default()))
}

#[test]
fn a_uuid_that_is_not_canonical_has_one_derived_id() {
    let flag = |uuid: &str| {
        yrs::MapPrelim::from_iter([
            ("type", num(9.)),
            ("uuid", text(uuid)),
            ("label", text("a")),
        ])
    };
    let (source, done) = converted(vec![flag("flag one")]);
    assert_eq!(check(&source, &done), [""; 0]);
    let other = converted(vec![flag("flag two")]).0;
    assert_eq!(check(&other, &done), ["element missing", "element added"]);
}

#[test]
fn a_repair_is_approved_only_with_its_note() {
    let points = list(vec![
        num(0.),
        num(0.),
        num(0.5),
        text("x"),
        num(1.),
        num(0.5),
    ]);
    let stroke = [("points", points), ("hasPressure", Any::Bool(true))];
    let pressure = [
        ("points", numbers(&[0., 0., 7., 9., 9., 0.5])),
        ("hasPressure", Any::Bool(true)),
    ];
    let unknown = yrs::MapPrelim::from_iter([("type", num(99.)), ("uuid", text(&uuid(3)))]);
    let (source, mut done) = converted(vec![
        element(0, 1, stroke),
        element(0, 2, pressure),
        unknown,
    ]);
    assert_eq!(check(&source, &done), [""; 0]);
    done.report.notes.clear();
    let found = check(&source, &done);
    for field in ["element", "sample position", "sample pressure"] {
        assert!(found.contains(&field), "{found:?}");
    }
}

#[test]
fn every_smoothing_the_pen_offers_passes() {
    let line = [0., 0., 0.5, 30., 4., 0.5];
    let strokes = (0..=100).map(|n| {
        let smooth = num(f64::from(n) / 100.);
        element(
            0,
            n + 1,
            [("points", numbers(&line)), ("stabilization", smooth)],
        )
    });
    let (source, done) = converted(strokes.collect());
    assert_eq!(check(&source, &done), [""; 0]);
}

#[test]
fn only_a_stroke_without_points_can_be_left_out() {
    let held = |fields: Vec<(&'static str, Any)>| {
        let (source, done) = converted(vec![element(0, 1, fields)]);
        let validation = output::validate(&source, &done, &Files::default());
        !output::publishable(validation, &done.report)
    };
    let line = numbers(&[0., 0., 0.5, 30., 4., 0.5]);
    assert!(!held(vec![("points", numbers(&[]))]));
    assert!(held(vec![("points", numbers(&[1., 2.]))]));
    assert!(held(vec![("points", text("nope"))]));
    assert!(held(vec![]));
    assert!(held(vec![("points", line), ("size", num(0.))]));

    let (source, mut done) = converted(vec![element(0, 1, [("points", numbers(&[]))])]);
    done.report.notes.clear();
    assert_eq!(check(&source, &done), ["element missing"]);
}

#[test]
fn an_unmeasured_text_box_is_as_tall_as_its_lines() {
    let boxed = |size: f64| {
        let fields = [("text", text("a\nb")), ("fontSize", num(size))];
        element(1, 1, fields.into_iter().chain([("boxHeight", num(0.))]))
    };
    let (source, done) = converted(vec![boxed(24.)]);
    assert_eq!(check(&source, &done), [""; 0]);
    let larger = converted(vec![boxed(90.)]).0;
    assert!(check(&larger, &done).contains(&"text height"));
}

#[test]
fn a_table_is_compared_as_the_editor_repairs_it() {
    // A page whose table has these rows of one-letter cells.
    let table = |rows: &[&str]| {
        let bytes = legacy(
            vec![element(3, PAGE, [("contentFormat", num(3.))])],
            |_, txn| {
                let name = format!("pf-{}", uuid(PAGE));
                let fragment = txn.get_or_insert_xml_fragment(name.as_str());
                let table = fragment.insert(txn, 0, XmlElementPrelim::empty("table"));
                for (r, row) in rows.iter().enumerate() {
                    let tr = table.insert(txn, r as u32, XmlElementPrelim::empty("table_row"));
                    for (c, letter) in row.chars().enumerate() {
                        let cell = XmlElementPrelim::empty("table_cell");
                        let td = tr.insert(txn, c as u32, cell);
                        let p = td.insert(txn, 0, XmlElementPrelim::empty("paragraph"));
                        if letter != ' ' {
                            p.insert(txn, 0, XmlTextPrelim::new(letter.to_string()));
                        }
                    }
                }
            },
        );
        Legacy::open(Some(&bytes), &[] as &[&[u8]]).unwrap()
    };
    // A short first row is padded in front, a later one at its end.
    for (short, padded, wrong) in [
        (["a", "bc"], [" a", "bc"], ["a ", "bc"]),
        (["ab", "c"], ["ab", "c "], ["ab", " c"]),
    ] {
        let done = migrate::convert(&table(&short), &Files::default()).unwrap();
        assert_eq!(check(&table(&short), &done), [""; 0]);
        assert_eq!(check(&table(&padded), &done), [""; 0]);
        assert!(check(&table(&wrong), &done).contains(&"cell text"));
    }
}

#[test]
fn far_stale_coordinates_widen_the_tolerance_by_their_rounding_only() {
    // A stroke left 9,000 units from where its anchor now puts it.
    let elements = |nudge: f64| {
        let points: Vec<f64> = (0..200)
            .flat_map(|i| {
                let x = f64::from(i) * 0.3137 + if i == 7 { nudge } else { 0. };
                [x, f64::from(i) * 0.0719, 0.5]
            })
            .collect();
        let anchor = map(&[
            ("frameId", Any::from(uuid(PAGE))),
            ("x", num(5.3)),
            ("y", num(6.7)),
        ]);
        let stroke = [
            ("points", numbers(&points)),
            ("hasPressure", Any::Bool(true)),
            ("offsetX", num(9000.123)),
            ("offsetY", num(8999.457)),
            ("pageAnchor", anchor),
        ];
        vec![
            element(3, PAGE, [("contentFormat", num(3.))]),
            element(0, 2, stroke),
        ]
    };
    let (source, done) = converted(elements(0.));
    assert_eq!(check(&source, &done), [""; 0]);
    let nudged = converted(elements(0.05)).0;
    assert!(check(&nudged, &done).contains(&"sample position"));
}

#[test]
fn handwriting_attached_to_a_page_converts_wherever_the_page_lies() {
    // The second pair is a page at a third of its size, with ink enlarged on it.
    for [page_scale, ink_scale] in [[1., 1.], [0.31, 3.9]] {
        for i in 0..60 {
            let at = f64::from(i) * 97.313 - 2911.77;
            let points: Vec<f64> = (0..400)
                .flat_map(|k| {
                    let k = f64::from(k);
                    [(k * 0.071).sin() * 41.3, k * 0.1937, 0.5]
                })
                .collect();
            let anchor = map(&[
                ("frameId", Any::from(uuid(PAGE))),
                ("x", num(5.3 + f64::from(i) * 1.7)),
                ("y", num(6.7)),
            ]);
            let page = [
                ("contentFormat", num(3.)),
                ("offsetX", num(at)),
                ("offsetY", num(-at)),
                ("scaleX", num(page_scale)),
                ("scaleY", num(page_scale)),
            ];
            let stroke = [
                ("points", numbers(&points)),
                ("offsetX", num(at + 101.37)),
                ("offsetY", num(102.91 - at)),
                ("scaleX", num(ink_scale)),
                ("scaleY", num(ink_scale)),
                ("pageAnchor", anchor),
            ];
            let (source, done) = converted(vec![element(3, PAGE, page), element(0, 2, stroke)]);
            assert_eq!(check(&source, &done), [""; 0], "{page_scale} {i}");
        }
    }
}

#[test]
fn what_the_app_never_showed_does_not_refuse_a_note() {
    // Resizing a selection scaled its flags, which are drawn at one size.
    let flag = [
        ("label", text("a")),
        ("scaleX", num(2.)),
        ("scaleY", num(2.)),
    ];
    // An image was added before its file was decoded, and stayed when that failed.
    let image = [("naturalWidth", num(0.)), ("naturalHeight", num(0.))];
    let (source, done) = converted(vec![element(9, 1, flag), element(2, 2, image)]);
    assert_eq!(check(&source, &done), [""; 0]);
    let validation = output::validate(&source, &done, &Files::default());
    assert!(output::publishable(validation, &done.report));
}

type Body = fn(&yrs::XmlFragmentRef, &mut yrs::TransactionMut) -> Option<yrs::StickyIndex>;

/// A page written by `body`, with a stroke anchored at the position it returns.
fn paged(format: f64, body: Body) -> (Legacy, Converted) {
    let page = element(3, PAGE, [("contentFormat", num(format))]);
    let bytes = legacy(vec![page], |_, txn| {
        let name = format!("pf-{}", uuid(PAGE));
        let fragment = txn.get_or_insert_xml_fragment(name.as_str());
        let Some(at) = body(&fragment, txn) else {
            return;
        };
        let at = list(at.encode_v1().iter().map(|b| num(f64::from(*b))).collect());
        let anchor = map(&[
            ("frameId", Any::from(uuid(PAGE))),
            ("position", at),
            ("x", num(1.)),
            ("y", num(2.)),
        ]);
        let stroke = [
            ("points", numbers(&[0., 0., 0.5, 9., 9., 0.5])),
            ("pageAnchor", anchor),
        ];
        let elements = txn.get_or_insert_array("elements");
        elements.push_back(txn, element(0, 2, stroke));
    });
    let legacy = Legacy::open(Some(&bytes), &[] as &[&[u8]]).unwrap();
    let done = migrate::convert(&legacy, &Files::default()).unwrap();
    (legacy, done)
}

fn child(
    parent: &impl XmlFragment,
    txn: &mut yrs::TransactionMut,
    tag: &str,
) -> yrs::XmlElementRef {
    let end = parent.len(txn);
    parent.insert(txn, end, XmlElementPrelim::empty(tag))
}

fn words(parent: &impl XmlFragment, txn: &mut yrs::TransactionMut, s: &str) -> yrs::XmlTextRef {
    let end = parent.len(txn);
    parent.insert(txn, end, XmlTextPrelim::new(s))
}

/// Passes as converted, and is Unexpected in `field` once its notes are gone.
fn needs_its_note(source: &Legacy, done: &mut Converted, field: &str) {
    assert_eq!(check(source, done), [""; 0]);
    done.report.notes.clear();
    let found = check(source, done);
    assert!(found.contains(&field), "{found:?}");
}

#[test]
fn a_changed_text_colour_is_approved_only_with_its_note() {
    // An opaque colour without its note is a plain difference.
    for (colour, in_run, in_box) in [
        ("rgba(255,0,0,0.5)", "colour", "colour"),
        ("oklch(0.6 0.2 20)", "text colour", "text colour"),
        ("windowtext", "text colour", "text colour"),
    ] {
        let style = map(&[("color", text(colour))]);
        let mark = map(&[("type", text("textStyle")), ("attrs", style)]);
        let run = map(&[
            ("type", text("text")),
            ("text", text("a")),
            ("marks", list(vec![mark])),
        ]);
        let rich = map(&[("type", text("doc")), ("content", list(vec![run]))]);
        let fields = [("text", text("a")), ("richText", rich)];
        let (source, mut done) = converted(vec![element(1, 1, fields)]);
        needs_its_note(&source, &mut done, in_run);
        let (source, mut done) = converted(vec![element(
            1,
            1,
            [("text", text("a")), ("color", text(colour))],
        )]);
        needs_its_note(&source, &mut done, in_box);
    }
    let (source, mut done) = paged(3., |fragment, txn| {
        let p = child(fragment, txn, "paragraph");
        let run = words(&p, txn, "ab");
        let colour = map(&[("color", text("oklch(0.6 0.2 20)"))]);
        run.format(txn, 0, 1, HashMap::from([(Arc::from("textColor"), colour)]));
        None
    });
    needs_its_note(&source, &mut done, "text colour");
}

#[test]
fn code_keeps_its_other_marks() {
    let marked = |marks: &'static [&str]| -> (Legacy, Converted) {
        let bytes = legacy(
            vec![element(3, PAGE, [("contentFormat", num(3.))])],
            |_, txn| {
                let fragment =
                    txn.get_or_insert_xml_fragment(format!("pf-{}", uuid(PAGE)).as_str());
                let p = child(&fragment, txn, "paragraph");
                let run = words(&p, txn, "ab");
                let marks = marks.iter().map(|m| (Arc::from(*m), map(&[])));
                run.format(txn, 0, 2, marks.collect());
            },
        );
        let legacy = Legacy::open(Some(&bytes), &[] as &[&[u8]]).unwrap();
        let done = migrate::convert(&legacy, &Files::default()).unwrap();
        (legacy, done)
    };
    let (source, done) = marked(&["code", "bold"]);
    assert_eq!(check(&source, &done), [""; 0]);
    assert_eq!(check(&source, &marked(&["code"]).1), ["node marks"]);
}

#[test]
fn an_old_page_may_move_images_recase_fences_and_snap_into_links() {
    let body: Body = |fragment, txn| {
        let p = child(fragment, txn, "paragraph");
        words(&p, txn, "![cat](https://e.org/c.png) after");
        let code = child(fragment, txn, "codeBlock");
        words(&code, txn, "```Python\nx\n```");
        let p = child(fragment, txn, "paragraph");
        let run = words(&p, txn, "see [[Lecture 1]] now");
        run.sticky_index(txn, 9, Assoc::After)
    };
    let (source, done) = paged(2., body);
    assert_eq!(check(&source, &done), [""; 0]);
    let other = paged(2., |fragment, txn| {
        let p = child(fragment, txn, "paragraph");
        words(&p, txn, "![cow](https://e.org/c.png) after");
        None
    });
    assert!(check(&other.0, &done).contains(&"page text lost"));
}

#[test]
fn a_position_between_the_parts_of_a_table_is_what_follows() {
    fn table(
        fragment: &yrs::XmlFragmentRef,
        txn: &mut yrs::TransactionMut,
    ) -> [yrs::XmlElementRef; 2] {
        let table = child(fragment, txn, "table");
        let row = child(&table, txn, "table_row");
        for letters in ["ab", "cd"] {
            let cell = child(&row, txn, "table_cell");
            let p = child(&cell, txn, "paragraph");
            words(&p, txn, letters);
        }
        [table, row]
    }
    // Between the two cells, and after the last row.
    let between: Body = |f, txn| table(f, txn)[1].sticky_index(txn, 1, Assoc::After);
    let after: Body = |f, txn| table(f, txn)[0].sticky_index(txn, 1, Assoc::Before);
    for body in [between, after] {
        let (source, done) = paged(3., body);
        assert_eq!(check(&source, &done), [""; 0]);
    }
    assert!(check(&paged(3., between).0, &paged(3., after).1).contains(&"anchor offset"));
}

#[test]
fn a_position_in_an_empty_or_cell_formula_is_at_its_start() {
    let empty: Body = |fragment, txn| {
        let p = child(fragment, txn, "paragraph");
        words(&p, txn, "ab");
        let math = child(&p, txn, "mathInline");
        words(&p, txn, "cd");
        math.sticky_index(txn, 0, Assoc::Before)
    };
    let in_cell: Body = |fragment, txn| {
        let table = child(fragment, txn, "table");
        let row = child(&table, txn, "table_row");
        let cell = child(&row, txn, "table_cell");
        let math = child(&cell, txn, "mathBlock");
        words(&math, txn, "x^2").sticky_index(txn, 1, Assoc::After)
    };
    for body in [empty, in_cell] {
        let (source, done) = paged(3., body);
        assert_eq!(check(&source, &done), [""; 0]);
    }
}

#[test]
fn a_reference_that_is_not_canonical_is_derived() {
    let output = |block: &str| {
        let fields = [("frameUuid", text("PAGE-A")), ("blockId", text(block))];
        element(8, 1, fields)
    };
    let (source, done) = converted(vec![output("one")]);
    assert_eq!(check(&source, &done), [""; 0]);
    let other = converted(vec![output("two")]).0;
    assert!(check(&other, &done).contains(&"code link"));
}

#[test]
fn what_the_editor_deletes_is_approved_only_with_its_note() {
    let (source, mut done) = paged(3., |fragment, txn| {
        let p = child(fragment, txn, "paragraph");
        let run = words(&p, txn, "gone");
        run.format(
            txn,
            0,
            4,
            HashMap::from([(Arc::from("highlight"), map(&[]))]),
        );
        words(&child(fragment, txn, "paragraph"), txn, "kept");
        child(fragment, txn, "figure").insert_attribute(txn, "width", num(5.));
        None
    });
    needs_its_note(&source, &mut done, "page content");
}

#[test]
fn an_old_page_keeps_every_character_and_mark() {
    let page = |text: &'static str, marks: &'static [&str]| {
        let bytes = legacy(
            vec![element(3, PAGE, [("contentFormat", num(1.))])],
            |_, txn| {
                let fragment =
                    txn.get_or_insert_xml_fragment(format!("pf-{}", uuid(PAGE)).as_str());
                let p = child(&fragment, txn, "paragraph");
                let run = words(&p, txn, text);
                let marks = marks.iter().map(|m| (Arc::from(*m), map(&[])));
                run.format(txn, 0, 2, marks.collect());
                words(
                    &child(&fragment, txn, "codeBlock"),
                    txn,
                    "```Python\n[!A-Z]*\n```",
                );
                words(&child(&fragment, txn, "blockquote"), txn, "[!note] Title");
                words(
                    &child(&fragment, txn, "paragraph"),
                    txn,
                    "glob [!A-Z] ```Python *it*",
                );
            },
        );
        let legacy = Legacy::open(Some(&bytes), &[] as &[&[u8]]).unwrap();
        let done = migrate::convert(&legacy, &Files::default()).unwrap();
        (legacy, done)
    };
    let (source, done) = page("hi! 😀 x", &["underline"]);
    assert_eq!(check(&source, &done), [""; 0]);
    // What a damaged upgrade would leave, checked against the intact source.
    for (text, marks, field) in [
        ("hi 😀 x", &["underline"] as &[&str], "page text lost"),
        ("hi! x", &["underline"], "page text lost"),
        ("hi! 😀 x", &[], "page marks lost"),
    ] {
        let found = check(&source, &page(text, marks).1);
        assert!(found.contains(&field), "{field}: {found:?}");
    }
}

#[test]
fn a_full_palette_lets_text_take_the_nearest_colour() {
    let shapes = (0..121).map(|i| {
        let colour = format!("#{:02x}40{:02x}", 100 + i, i);
        let fields = [("shapeType", text("rect")), ("color", text(&colour))];
        element(
            5,
            100 + i,
            fields
                .into_iter()
                .chain([("geom", numbers(&[0., 0., 9., 9.]))]),
        )
    });
    let boxed = element(1, 5, [("text", text("red")), ("color", text("#e03131"))]);
    let (source, done) = converted(shapes.chain([boxed]).collect());
    assert_eq!(check(&source, &done), [""; 0]);
}

#[test]
fn a_dropped_key_and_a_repair_need_their_notes() {
    let shape = [
        ("geom", numbers(&[0., 0., 9., 9.])),
        ("comment", text("words")),
    ];
    let boxed = [
        ("text", text("a")),
        ("boxWidth", num(-1.)),
        ("richText", num(3.)),
    ];
    let audio = [
        ("audioData", Any::Buffer(SOUND.into())),
        ("transcript", text("said")),
    ];
    let (source, mut done) = converted(vec![
        element(5, 1, shape),
        element(1, 2, boxed),
        element(7, 3, audio),
    ]);
    assert_eq!(check(&source, &done), [""; 0]);
    done.report.notes.clear();
    let found = check(&source, &done);
    for field in ["unknown field", "old transcript", "text", "geometry"] {
        assert!(found.contains(&field), "{field}: {found:?}");
    }
}

#[test]
fn an_unknown_background_mode_needs_its_note() {
    let bytes = legacy(vec![], |_, txn| {
        let style = txn.get_or_insert_map("canvasStyle");
        style.insert(txn, "backgroundColorMode", "auto");
    });
    let source = Legacy::open(Some(&bytes), &[] as &[&[u8]]).unwrap();
    let mut done = migrate::convert(&source, &Files::default()).unwrap();
    needs_its_note(&source, &mut done, "canvas style");
}

#[test]
fn a_gap_of_negative_height_needs_its_note() {
    let gap = map(&[("id", text("abc")), ("height", num(-3.))]);
    let anchor = map(&[
        ("frameId", Any::from(uuid(PAGE))),
        ("x", num(1.)),
        ("y", num(2.)),
        ("sharedGap", gap),
    ]);
    let (source, mut done) = converted(vec![
        element(3, PAGE, [("contentFormat", num(3.))]),
        element(1, 2, [("text", text("a")), ("pageAnchor", anchor)]),
    ]);
    needs_its_note(&source, &mut done, "shared gap");
}
