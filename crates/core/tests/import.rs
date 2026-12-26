mod common;

use myelin_core::{
    anchor::{Hang, SharedGap, TextSpot},
    block::{BlockId, BlockKind, Id, LineSpacing, OutputPlacement, OutputSource, Page, Sizing},
    code::RunOutput,
    doc::{
        Document, ElementHandle, Import, ImportBlock, ImportBody, ImportError, ImportPlace,
        LayerId, PaintRun,
    },
    node::{Kind, Marks, NodeData},
    pen::{Pen, StrokeBuilder},
    shape::Shape,
    stroke::Encoded,
    table::Table,
    transform::Transform,
};

fn id(n: u128) -> Id {
    Id::from_u128(0x40008000000000000000 + n)
}

fn line(from: [f32; 2], to: [f32; 2]) -> Encoded {
    let mut pen = StrokeBuilder::new(Pen::default(), 0.5);
    pen.point(from, 0.5, 1., false);
    pen.point(to, 0.5, 1., false);
    pen.finish_record().unwrap().0
}

fn stroke(n: u128, place: ImportPlace, from: [f32; 2], to: [f32; 2]) -> Import {
    let body = ImportBody::Stroke(line(from, to));
    Import {
        id: id(n),
        place,
        body,
    }
}

fn block(n: u128, place: ImportPlace, block: ImportBlock) -> Import {
    let body = ImportBody::Block(Box::new(block));
    Import {
        id: id(n),
        place,
        body,
    }
}

fn square(rect: [f32; 4]) -> ImportBlock {
    ImportBlock::new(
        rect,
        BlockKind::Shape {
            shape: Shape::Rect,
            color: 0,
            size: 2.,
            dashed: false,
            filled: false,
        },
    )
}

fn page(transform: Transform) -> ImportBlock {
    let mut page = ImportBlock::new([100., 50., 400., 600.], BlockKind::Page(Page::custom()));
    page.transform = transform;
    let table = Table {
        columns: vec!["a".into(), "b".into()],
        header: vec!["h".into(), "k".into()],
        rows: vec![vec!["数x".into(), "y".into()]],
        ..Table::default()
    };
    page.nodes = vec![
        (
            id(100),
            NodeData::plain(Kind::Para, "zwölf words"),
            Some(LineSpacing::Double),
        ),
        (id(101), NodeData::new(Kind::Table(Box::new(table))), None),
    ];
    page
}

fn text(at: Hang, from: [f32; 2], offset: [f32; 2]) -> ImportPlace {
    ImportPlace::Text {
        page: id(1),
        at,
        from,
        offset,
        space_before: 0.,
        makes_space: false,
        shared: None,
    }
}

fn spot(node: usize, cell: Option<(usize, usize)>, at: usize) -> Hang {
    let spot = TextSpot { cell, at, drop: 0. };
    Hang {
        node,
        spot: Some(spot),
    }
}

fn with_page(transform: Transform) -> (Document, LayerId) {
    let mut d = Document::new();
    let layer = d.add_layer();
    put(
        &mut d,
        layer,
        vec![block(1, ImportPlace::Canvas, page(transform))],
    );
    (d, layer)
}

#[track_caller]
fn put(d: &mut Document, layer: LayerId, items: Vec<Import>) {
    assert_eq!(d.import(layer, items), Ok(Vec::new()));
}

fn center(d: &Document, e: &ElementHandle) -> [f32; 2] {
    let [x, y, w, h] = d.bounds(e).unwrap();
    [x + w / 2., y + h / 2.]
}

#[track_caller]
fn near(a: [f32; 2], b: [f32; 2]) {
    assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 0.3, "{a:?} {b:?}");
}

#[test]
fn elements_keep_their_ids_order_and_places_in_the_text() {
    let (mut d, layer) = with_page(Transform::IDENTITY);
    let gap = SharedGap {
        id: id(900),
        height: 40.,
    };
    let reserving = ImportPlace::Text {
        page: id(1),
        at: 1.into(),
        from: [0.; 2],
        offset: [5., 6.],
        space_before: 3.,
        makes_space: true,
        shared: Some(gap),
    };
    put(
        &mut d,
        layer,
        vec![
            stroke(2, ImportPlace::Canvas, [0., 0.], [10., 0.]),
            block(
                3,
                text(spot(0, None, 6), [0.; 2], [0.; 2]),
                square([0., 0., 9., 9.]),
            ),
            stroke(
                4,
                text(spot(1, Some((1, 0)), 3), [0.; 2], [0.; 2]),
                [0., 0.],
                [10., 0.],
            ),
            block(5, ImportPlace::Canvas, square([0., 0., 9., 9.])),
            stroke(6, reserving, [0., 0.], [10., 0.]),
        ],
    );
    d.import_locks(layer, &[id(5), id(4)]).unwrap();

    let d = Document::load(&d.encode()).unwrap();
    let ink = |n| PaintRun::Ink(id(1), [id(n)].into());
    assert_eq!(
        d.layers()[0].paint_order(),
        [
            PaintRun::Block(id(1)),
            PaintRun::Strokes(0..1),
            PaintRun::Block(id(3)),
            ink(4),
            PaintRun::Block(id(5)),
            ink(6),
        ]
    );
    let locked = |e| d.is_locked(&e);
    assert!(locked(ElementHandle::Block(id(5))));
    assert!(locked(ElementHandle::Ink {
        page: id(1),
        id: id(4)
    }));
    assert!(!locked(ElementHandle::Ink {
        page: id(1),
        id: id(6)
    }));

    let slots = d.page_slots(id(1));
    let slot = |n| {
        let slot = slots.iter().find(|s| s.id == id(n)).unwrap();
        (slot.node, slot.spot.map(|t| (t.cell, t.at)))
    };
    assert_eq!(slot(3), (0, Some((None, 6))));
    assert_eq!(slot(4), (1, Some((Some((1, 0)), 3))));
    assert_eq!(slot(6), (1, None));
    let nodes = &common::page(&d, id(1)).nodes;
    assert_eq!([nodes[0].id, nodes[1].id], [id(100), id(101)]);
    assert_eq!(nodes[0].line_spacing(), Some(LineSpacing::Double));
}

#[test]
fn an_element_keeps_its_distance_from_the_text_on_a_turned_and_stretched_page() {
    let turned = Transform::new([0.; 2], [2., 3.], 0.6).unwrap();
    let (mut d, layer) = with_page(turned);
    let affine = d.frame_affine(id(1)).unwrap();
    let (from, offset) = ([700., 800.], [15., -20.]);
    put(
        &mut d,
        layer,
        vec![
            stroke(2, text(0.into(), from, offset), [710., 805.], [730., 825.]),
            block(
                3,
                text(0.into(), from, offset),
                square([704., 807., 0., 0.]),
            ),
        ],
    );
    let origin = [30., 70.];
    d.set_origins(&[(id(2), origin), (id(3), origin)]);
    let at = affine.apply([100. + origin[0], 50. + origin[1]]);
    let ink = ElementHandle::Ink {
        page: id(1),
        id: id(2),
    };
    near(center(&d, &ink), [at[0] + 15. + 20., at[1] - 20. + 15.]);
    let rect = d.find_block(id(3)).unwrap().1.rect;
    near([rect[0], rect[1]], [at[0] + 15. + 4., at[1] - 20. + 7.]);
}

#[test]
fn elements_on_a_pdf_page_show_where_they_were_and_stay_on_it() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let kind = BlockKind::Pdf {
        blob: "ab".repeat(32).as_str().into(),
        pages: vec![[200., 100.], [100., 100.]],
    };
    let mut pdf = ImportBlock::new([10., 20., 400., 480.], kind);
    pdf.transform = Transform::new([0.; 2], [1., 1.5], 0.).unwrap();
    put(&mut d, layer, vec![block(1, ImportPlace::Canvas, pdf)]);
    let page = d.pdf_original_pages(id(1)).unwrap()[1].id;
    let on = ImportPlace::Pdf { frame: id(1), page };
    put(
        &mut d,
        layer,
        vec![
            stroke(2, on.clone(), [150., 400.], [170., 420.]),
            block(3, on.clone(), square([140., 380., 30., 10.])),
        ],
    );
    let mut d = Document::load(&d.encode()).unwrap();
    let ink = ElementHandle::Ink {
        page: id(1),
        id: id(2),
    };
    near(center(&d, &ink), [160., 410.]);
    near(center(&d, &ElementHandle::Block(id(3))), [155., 385.]);
    d.set_rect(&ElementHandle::Block(id(1)), [110., 20., 400., 480.]);
    near(center(&d, &ink), [260., 410.]);
    near(center(&d, &ElementHandle::Block(id(3))), [255., 385.]);
}

#[test]
fn a_refused_element_is_named_and_the_others_are_written() {
    let free = |n| stroke(n, ImportPlace::Canvas, [0., 0.], [10., 0.]);
    let refused = |bad: Import| {
        let (mut d, layer) = with_page(Transform::IDENTITY);
        let refused = d.import(layer, vec![free(2), bad, free(4)]).unwrap();
        assert_eq!(
            Document::load(&d.encode()).unwrap().layers()[0].strokes(),
            2
        );
        refused[0]
    };
    assert_eq!(refused(free(2)), ImportError::Repeated(id(2)));
    assert_eq!(
        refused(stroke(
            3,
            text(spot(1, Some((7, 7)), 0), [0.; 2], [0.; 2]),
            [0., 0.],
            [9., 0.]
        )),
        ImportError::Anchor(id(3))
    );
    assert_eq!(
        refused(block(
            3,
            ImportPlace::Canvas,
            square([0., f32::NAN, 1., 1.])
        )),
        ImportError::Geometry(id(3))
    );
    let image_page = ImportPlace::Pdf {
        frame: id(1),
        page: id(9),
    };
    assert_eq!(
        refused(stroke(3, image_page, [0., 0.], [9., 0.])),
        ImportError::Frame(id(3))
    );
}

#[test]
fn values_no_writer_makes_are_kept() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let html = "x".repeat(300 * 1024);
    let widget = BlockKind::Widget {
        html: html.as_str().into(),
        state: Some("{broken".into()),
        sizing: Sizing::Manual,
    };
    let output = BlockKind::CodeOutput {
        source: OutputSource::Empty {
            placement: OutputPlacement::Pinned,
        },
        sizing: Sizing::Automatic,
    };
    let mut output = ImportBlock::new([0., 0., 9., 9.], output);
    output.saved = Some(r#"{"language":"cobol"}"#.into());
    let rich = BlockKind::Text {
        text: "ab\nc".into(),
        size: 24.,
        color: 0,
    };
    let mut rich = ImportBlock::new([0., 0., 9., 9.], rich);
    rich.face.bold = true;
    let unbold = Marks {
        unbold: true,
        ..Marks::default()
    };
    rich.runs = vec![(1, Marks::default()), (3, unbold.clone())];
    let at = |n, b| block(n, ImportPlace::Canvas, b);
    let slot = BlockKind::Audio {
        blob: None,
        transcript: Vec::new(),
    };
    let mut slot = ImportBlock::new([0., 0., 280., 64.], slot);
    slot.creator = Some("their device".into());
    let items = vec![
        at(1, ImportBlock::new([0., 0., 9., 9.], widget.clone())),
        at(2, output),
        at(3, rich),
        at(4, slot),
    ];
    put(&mut d, layer, items);
    let mut d = Document::load(&d.encode()).unwrap();
    d.set_peer_id("their device");
    assert!(d.is_local_audio(id(4)));
    assert_eq!(kind(&d, id(1)), &widget);
    assert!(
        d.encode()
            .windows(20)
            .any(|w| w == br#"{"language":"cobol"}"#)
    );
    assert!(serde_json::from_str::<RunOutput>(r#"{"language":"cobol"}"#).is_err());
    let BlockKind::Text { text, .. } = kind(&d, id(3)) else {
        panic!()
    };
    assert_eq!(text, "ab\nc");
    assert_eq!(
        d.text_block_runs(id(3)).unwrap(),
        [("a".into(), Marks::default()), ("b\nc".into(), unbold)]
    );
}

fn kind(d: &Document, id: BlockId) -> &BlockKind {
    &d.find_block(id).unwrap().1.kind
}
