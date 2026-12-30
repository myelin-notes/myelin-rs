mod common;

use std::{io::Cursor, rc::Rc, sync::Arc};

use common::Mono;
use editor::{
    blocks::{flag, image as media},
    session::{Phase, Session, Tool},
};
use myelin_core::{
    block::{BlockId, BlockKind, ImageBlock, Page},
    camera::Rect,
    doc::{Document, ElementHandle},
    node::{Kind, NodeData},
};

const VIEW: [f32; 2] = [1000.0, 800.0];

fn setup() -> (Document, Session) {
    let mut d = Document::new();
    d.enable_canvas_history();
    d.add_layer();
    let mut s = Session::default();
    (s.camera.zoom, s.camera.offset) = (1.0, [0.0, 0.0]);
    s.tool = Tool::Select;
    s.flag_types = flag::parse(&serde_json::json!([
        {"id": "review", "name": "Review", "color": "#eab308"},
        {"id": "todo", "name": "To-do", "color": "#ef4444"},
    ]));
    (d, s)
}

fn png(w: u32, h: u32) -> Arc<[u8]> {
    let mut out = Cursor::new(Vec::new());
    ::image::RgbaImage::new(w, h)
        .write_to(&mut out, ::image::ImageFormat::Png)
        .unwrap();
    out.into_inner().into()
}

fn gesture(s: &mut Session, d: &mut Document, from: [f32; 2], to: [f32; 2]) {
    d.canvas_undo_boundary();
    s.pointer(d, 1, Phase::Started, from, 0.5, false);
    s.pointer(d, 1, Phase::Moved, to, 0.5, false);
    s.pointer(d, 1, Phase::Ended, to, 0.5, false);
    d.canvas_undo_boundary();
}

fn kind_of(d: &Document, id: BlockId) -> (BlockKind, [f32; 4]) {
    let (_, b) = d.find_block(id).unwrap();
    (b.kind.clone(), b.rect)
}

fn image_of(d: &Document, id: BlockId) -> (ImageBlock, [f32; 4]) {
    match kind_of(d, id) {
        (BlockKind::Image(i), rect) => (i, rect),
        k => panic!("{k:?}"),
    }
}

fn near(a: [f32; 4], b: [f32; 4]) {
    assert!(
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01),
        "{a:?} != {b:?}"
    );
}

#[test]
fn an_inserted_image_is_fitted_keeps_its_bytes_and_reloads() {
    let (mut d, mut s) = setup();
    assert!(
        media::insert(&mut s, &mut d, Arc::from(*b"not an image"), [0.0; 2], VIEW).is_none()
    );
    s.camera.zoom = 2.0;
    let bytes = png(1600, 400);
    let id = media::insert(&mut s, &mut d, bytes.clone(), [500.0, 400.0], VIEW).unwrap();
    let (i, rect) = image_of(&d, id);
    assert_eq!(
        (i.source_size, i.crop),
        ([1600, 400], [0.0, 0.0, 1600.0, 400.0])
    );
    // 80% of the viewport at zoom 2 is 400 world units wide, centred on the drop point.
    near(rect, [50.0, 150.0, 400.0, 100.0]);
    assert_eq!(d.blobs.get(&i.blob).unwrap(), bytes);

    let mut loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(image_of(&loaded, id), (i.clone(), rect));
    loaded.blobs.insert(bytes);
    assert!(loaded.blobs.get(&i.blob).is_some());

    assert!(d.canvas_undo(false));
    assert!(d.find_block(id).is_none());

    // Small images keep their natural size.
    let id = media::insert(&mut s, &mut d, png(10, 20), [0.0; 2], VIEW).unwrap();
    near(image_of(&d, id).1, [-5.0, -10.0, 10.0, 20.0]);
}

#[test]
fn a_rotated_photo_takes_its_displayed_size() {
    let mut out = Cursor::new(Vec::new());
    ::image::RgbImage::new(30, 10)
        .write_to(&mut out, ::image::ImageFormat::Jpeg)
        .unwrap();
    let mut jpeg = out.into_inner();
    // APP1 Exif with a single orientation tag: rotate 90.
    let exif: &[u8] = b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    jpeg.splice(2..2, exif.iter().copied());
    assert_eq!(media::natural_size(&jpeg), Some([10, 30]));
}

#[test]
fn cropping_holds_the_pixel_scale_and_undoes_in_one_step() {
    let (mut d, mut s) = setup();
    let id = media::insert(&mut s, &mut d, png(200, 100), [100.0, 100.0], VIEW).unwrap();
    s.selected = Some(ElementHandle::Block(id));
    // Scale to 2 world units per pixel.
    d.set_rect(&ElementHandle::Block(id), [0.0, 0.0, 400.0, 200.0]);
    s.edit_at(&mut d, [200.0, 100.0]);
    assert_eq!(s.cropping(), Some(id));
    assert_eq!(s.handles(&d).len(), 8);

    // The right handle sits just outside the frame.
    gesture(&mut s, &mut d, [404.0, 100.0], [304.0, 130.0]);
    let (i, rect) = image_of(&d, id);
    assert_eq!(i.crop, [0.0, 0.0, 150.0, 100.0]);
    near(rect, [0.0, 0.0, 300.0, 200.0]);
    assert_eq!(s.cropping(), Some(id));

    assert!(d.canvas_undo(false));
    let (i, rect) = image_of(&d, id);
    assert_eq!(i.crop, [0.0, 0.0, 200.0, 100.0]);
    near(rect, [0.0, 0.0, 400.0, 200.0]);

    // Dragging past the picture stops at its edge; left handles move the frame with the crop.
    gesture(&mut s, &mut d, [-4.0, 100.0], [96.0, 100.0]);
    assert_eq!(image_of(&d, id).0.crop, [50.0, 0.0, 150.0, 100.0]);
    near(image_of(&d, id).1, [100.0, 0.0, 300.0, 200.0]);
    gesture(&mut s, &mut d, [96.0, 100.0], [-500.0, 100.0]);
    assert_eq!(image_of(&d, id).0.crop, [0.0, 0.0, 200.0, 100.0]);
    near(image_of(&d, id).1, [0.0, 0.0, 400.0, 200.0]);

    // A press outside applies a crop entered by double-click.
    gesture(&mut s, &mut d, [404.0, 100.0], [204.0, 100.0]);
    gesture(&mut s, &mut d, [800.0, 700.0], [800.0, 700.0]);
    assert_eq!((s.cropping(), image_of(&d, id).0.crop[2]), (None, 100.0));
}

#[test]
fn leaving_a_toolbar_crop_without_applying_restores_it() {
    let (mut d, mut s) = setup();
    let id = media::insert(&mut s, &mut d, png(200, 100), [100.0, 50.0], VIEW).unwrap();
    s.selected = Some(ElementHandle::Block(id));
    assert_eq!(s.crop_ui(&d), Some(false));
    for leave in [0, 1, 2] {
        s.selected = Some(ElementHandle::Block(id));
        s.toggle_crop(&mut d);
        gesture(&mut s, &mut d, [204.0, 50.0], [104.0, 50.0]);
        assert_eq!(image_of(&d, id).0.crop[2], 100.0);
        match leave {
            0 => s.end_crop(&mut d, false),
            1 => gesture(&mut s, &mut d, [800.0, 700.0], [800.0, 700.0]),
            _ => {
                s.tool = Tool::Pen;
                s.tick(&mut d, web_time::Instant::now());
                s.tool = Tool::Select;
            }
        }
        assert_eq!(s.cropping(), None);
        assert_eq!(image_of(&d, id).0.crop[2], 200.0);
        near(image_of(&d, id).1, [0.0, 0.0, 200.0, 100.0]);
    }
    // The button applies.
    s.selected = Some(ElementHandle::Block(id));
    s.toggle_crop(&mut d);
    gesture(&mut s, &mut d, [204.0, 50.0], [104.0, 50.0]);
    s.toggle_crop(&mut d);
    assert_eq!(image_of(&d, id).0.crop[2], 100.0);

    d.set_locked(&ElementHandle::Block(id), true);
    assert_eq!(s.crop_ui(&d), None);
    s.toggle_crop(&mut d);
    assert_eq!(s.cropping(), None);
}

fn page_with_heading(d: &mut Document, s: &mut Session) -> BlockId {
    s.flow.set_shaper(Rc::new(Mono));
    let layer = d.layers()[0].id;
    let page = Page {
        page_h: 400.0,
        margin: 20.0,
        name: "Plan".into(),
        ..Page::custom()
    };
    let id = d
        .add_block(layer, [0.0, 0.0, 300.0, 400.0], BlockKind::Page(page))
        .unwrap();
    for (i, (kind, text)) in [
        (Kind::Para, "intro"),
        (Kind::Heading(1), " Goals "),
        (Kind::Para, "body"),
    ]
    .into_iter()
    .enumerate()
    {
        d.insert_node(id, i, NodeData::plain(kind, text)).unwrap();
    }
    s.flow.laid_of(d, id);
    s.settle(d);
    id
}

fn place(s: &mut Session, d: &mut Document, at: [f32; 2]) -> BlockId {
    s.tool = Tool::Flag;
    gesture(s, d, at, at);
    s.flags(d)
        .iter()
        .find(|b| b.rect[..2] == s.camera.screen_to_world(at))
        .unwrap()
        .id
}

fn flag_of(d: &Document, id: BlockId) -> (String, String) {
    match kind_of(d, id).0 {
        BlockKind::Flag { type_id, label } => (type_id, label),
        k => panic!("{k:?}"),
    }
}

#[test]
fn a_flag_names_itself_after_the_page_and_anchors_without_room() {
    let (mut d, mut s) = setup();
    let page = page_with_heading(&mut d, &mut s);
    let gaps = d.page_slots(page);
    let top = place(&mut s, &mut d, [250.0, 22.0]);
    let under = place(&mut s, &mut d, [250.0, 300.0]);
    let loose = place(&mut s, &mut d, [700.0, 300.0]);
    assert_eq!(flag_of(&d, top), ("review".into(), "Plan".into()));
    assert_eq!(flag_of(&d, under).1, "Goals");
    assert_eq!(flag_of(&d, loose).1, "");
    assert_eq!(
        d.anchored(&ElementHandle::Block(under)),
        Some((page, false))
    );
    assert_eq!(d.anchored(&ElementHandle::Block(loose)), None);
    assert!(d.page_slots(page).iter().all(|s| s.gap.is_none()) && gaps.is_empty());
    assert_eq!(kind_of(&d, loose).1, [700.0, 300.0, 0.0, 0.0]);

    // A drag places nothing.
    gesture(&mut s, &mut d, [600.0, 500.0], [606.0, 500.0]);
    assert_eq!(s.flags(&d).len(), 3);

    s.tool = Tool::Select;
    s.selected = Some(ElementHandle::Block(under));
    let ui = s.anchor_ui(&d).unwrap();
    assert!(ui.anchored && !ui.spaceable);
    s.toggle_space(&mut d);
    s.toggle_anchor(&mut d);
    assert_eq!(d.anchored(&ElementHandle::Block(under)), None);
    s.toggle_anchor(&mut d);
    assert_eq!(
        d.anchored(&ElementHandle::Block(under)),
        Some((page, false))
    );
    assert!(s.handles(&d).is_empty());

    assert!(d.canvas_undo(false));
}

#[test]
fn a_flag_keeps_its_screen_size_and_is_picked_and_moved_by_its_icon() {
    let (mut d, mut s) = setup();
    s.flag_type = "todo".into();
    let id = place(&mut s, &mut d, [100.0, 100.0]);
    assert_eq!(flag_of(&d, id).0, "todo");
    s.tool = Tool::Select;
    s.camera.zoom = 0.5;
    near(
        s.rect(&d, &ElementHandle::Block(id)).unwrap(),
        [97.0, 49.0, 45.0, 54.0],
    );
    // A point near the top of the icon, 20 screen px above the foot.
    gesture(&mut s, &mut d, [55.0, 30.0], [65.0, 30.0]);
    assert_eq!(s.selected, Some(ElementHandle::Block(id)));
    assert_eq!(kind_of(&d, id).1, [120.0, 100.0, 0.0, 0.0]);
    assert!(d.canvas_undo(false));
    assert_eq!(kind_of(&d, id).1, [100.0, 100.0, 0.0, 0.0]);
}

#[test]
fn flags_are_edited_by_id_after_reload_and_stepped_in_reading_order() {
    let (mut d, mut s) = setup();
    let low = place(&mut s, &mut d, [10.0, 200.0]);
    let high = place(&mut s, &mut d, [300.0, 50.0]);
    s.set_flag(&mut d, low, Some("todo"), Some("  Ship it "));
    assert!(d.canvas_undo(false));
    assert_eq!(flag_of(&d, low), ("review".into(), String::new()));
    assert!(d.canvas_undo(true));

    let mut loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(flag_of(&loaded, low), ("todo".into(), "Ship it".into()));
    s.set_flag(&mut loaded, high, Some("gone"), Some("Later"));
    assert_eq!(flag_of(&loaded, high), ("gone".into(), "Later".into()));
    assert_eq!(flag::color(&s.flag_types, "gone"), [0xea, 0xb3, 0x08]);

    let order: Vec<_> = s.flags(&loaded).iter().map(|b| b.id).collect();
    assert_eq!(order, [high, low]);
    s.camera.zoom = 0.5;
    s.view = Rect::sized(VIEW);
    s.step_flag(&loaded, true);
    assert_eq!((s.camera.zoom, s.camera.offset), (1.0, [200.0, 350.0]));
    s.step_flag(&loaded, false);
    assert_eq!(s.camera.offset, [490.0, 200.0]);
    loaded.remove_block(high);
    assert_eq!(s.flags(&loaded).len(), 1);
}

#[test]
fn a_figure_never_reaches_for_the_network() {
    for src in [
        "https://example.com/a.png",
        "data:image/png;base64,AA==",
        "a.png",
    ] {
        assert!(editor::blocks::page::widget::source(src).is_none(), "{src}");
    }
}

#[test]
fn a_flag_on_a_pdf_names_the_file_page_and_follows_the_document() {
    let (mut d, mut s) = setup();
    s.flag_pdf_label = "{file} · p.{page}".into();
    let layer = d.layers()[0].id;
    let blob = d.blobs.insert(Arc::from(*b"pdf"));
    let pdf = d
        .add_block(
            layer,
            [0.0, 0.0, 200.0, 600.0],
            BlockKind::Pdf {
                blob,
                pages: vec![[200.0, 200.0]; 3],
            },
        )
        .unwrap();
    let flag = place(&mut s, &mut d, [50.0, 300.0]);
    assert!(
        flag_of(&d, flag).1.ends_with(" · p.2"),
        "{:?}",
        flag_of(&d, flag)
    );
    d.set_rect(&ElementHandle::Block(pdf), [100.0, 0.0, 200.0, 600.0]);
    near(
        d.bounds(&ElementHandle::Block(flag)).unwrap(),
        [150.0, 300.0, 0.0, 0.0],
    );
}
