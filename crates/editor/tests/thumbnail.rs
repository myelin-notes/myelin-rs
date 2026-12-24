use std::{cell::RefCell, rc::Rc, time::Duration};

use editor::{
    Editor,
    session::{Phase, Session, Tool},
    textures::Raster,
    thumbnail::{framing, padded_row, unpad},
};
use gpui::AppContext as _;
use myelin_core::{
    block::{BlockKind, OutputSource, Sizing},
    code::{Lang, RunOutput},
    doc::{Document, ElementHandle},
    stroke::{Geometry, pack_stroke},
};
use ui::testing::{Harness, run};
use web_time::Instant;

fn a_thumbnail_covers_the_view_grown_to_16_by_10_about_its_centre() {
    // Wide: taller region, centred vertically.
    let wide = framing([0.0, 0.0], 1.0, [1600.0, 500.0]).unwrap();
    assert_eq!(wide.size, [600, 375]);
    assert_eq!((wide.zoom, wide.offset), (0.375, [0.0, 250.0]));
    // Tall: wider region, centred horizontally, and the pan carries over.
    let tall = framing([10.0, 20.0], 0.5, [400.0, 500.0]).unwrap();
    assert_eq!(tall.size, [600, 375]);
    assert_eq!((tall.zoom, tall.offset), (0.375, [410.0, 20.0]));
    // Tiny, or zoomed far in: one pixel per world unit at most.
    let tiny = framing([0.0, 0.0], 10.0, [320.0, 240.0]).unwrap();
    assert_eq!((tiny.zoom, tiny.size), (1.0, [38, 24]));
    assert_eq!(framing([0.0; 2], 1.0, [0.0, 700.0]), None);
}

fn copied_rows_lose_their_padding_and_come_out_rgba() {
    let row = padded_row(3) as usize;
    assert_eq!(row, 256);
    let mut data = vec![0; row * 2];
    data[..4].copy_from_slice(&[1, 2, 3, 4]);
    data[row + 8..row + 12].copy_from_slice(&[5, 6, 7, 8]);
    let rgba = unpad(&data, 3, true);
    assert_eq!(rgba.len(), 3 * 2 * 4);
    assert_eq!(
        (&rgba[..4], &rgba[20..]),
        (&[3, 2, 1, 4][..], &[7, 6, 5, 8][..])
    );
}

fn edit<R>(ui: &mut Harness, f: impl FnOnce(&mut Document, &mut Session) -> R) -> R {
    let out = ui
        .cx
        .update_window(ui.window, |root, _, cx| {
            root.downcast::<Editor>()
                .expect("root view")
                .update(cx, |ed, cx| ed.edit_canvas(cx, f))
        })
        .expect("window");
    ui.frame();
    out
}

fn shot(ui: &mut Harness) -> Raster {
    let out = Rc::new(RefCell::new(None));
    ui.cx
        .update_window(ui.window, |root, _, cx| {
            let view = root
                .downcast::<Editor>()
                .expect("root view")
                .read(cx)
                .view();
            let shot = view.thumbnail(false, cx).expect("a shot");
            let out = out.clone();
            cx.spawn(async move |_| *out.borrow_mut() = Some(shot.pixels.await))
                .detach();
        })
        .expect("window");
    for _ in 0..1000 {
        ui.cx.advance_clock(Duration::from_millis(5));
        ui.cx.run_until_parked();
        if let Some(raster) = out.borrow_mut().take() {
            return raster.expect("read back");
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("the GPU never answered");
}

fn drag(doc: &mut Document, s: &mut Session, id: u64, y: f32, lift: bool) {
    let at = Instant::now();
    let mut send = |phase, x| s.mouse_input(doc, id, phase, false, [x, y], at);
    send(Phase::Started, 100.0);
    for x in 1..=40 {
        send(Phase::Moved, 100.0 + 10.0 * x as f32);
    }
    if lift {
        send(Phase::Ended, 500.0);
    }
}

/// `None` without a GPU adapter.
fn open() -> Option<Harness> {
    let mut ui = Harness::open(
        900.,
        700.,
        |_| {},
        |window, cx| cx.new(|cx| Editor::new(window, cx)),
    );
    let gpu = ui
        .cx
        .update_window(ui.window, |root, window, cx| {
            root.downcast::<Editor>()
                .expect("root view")
                .update(cx, |e, cx| e.use_test_gpu(window, cx))
        })
        .expect("window");
    if !gpu {
        eprintln!("GPU test skipped: no adapter");
        return None;
    }
    ui.frame();
    Some(ui)
}

// The 900x700 view grows to 1120x700 world units, 110 past each side.
fn px(r: &Raster, [x, y]: [f32; 2]) -> Vec<u8> {
    let [x, y] = [(x + 110.0) * 600.0 / 1120.0, y * 600.0 / 1120.0];
    let at = (y as u32 * r.width + x as u32) as usize * 4;
    r.rgba[at..at + 4].to_vec()
}

fn attached_ink_does_not_join_up_with_ink_that_is_gone() {
    let Some(mut ui) = open() else { return };
    // Longest first, so the short stroke's records end where the long one's middle was.
    let (pdf, long) = edit(&mut ui, |doc, _| {
        let layer = doc.add_layer();
        let kind = BlockKind::Pdf {
            blob: doc.blobs.insert(b"pdf".as_slice().into()),
            pages: vec![[600.0, 500.0]],
        };
        let pdf = (doc.add_block(layer, [100.0, 50.0, 600.0, 500.0], kind)).unwrap();
        let sheet = doc.pdf_pages(pdf).unwrap()[0].id;
        let mut draw = |n: u32, y: f32| {
            let line: Vec<_> = (0..n).map(|i| [200.0 + 10.0 * i as f32, y, 4.0]).collect();
            let line = Geometry::Packed(pack_stroke(&line, 1));
            match doc.add_pdf_ink(pdf, sheet, layer, &line) {
                Some(ElementHandle::Ink { id, .. }) => id,
                other => panic!("{other:?}"),
            }
        };
        let long = draw(40, 120.0);
        draw(4, 400.0);
        (pdf, long)
    });
    let paper = |r: &Raster| px(r, [600.0, 450.0]);
    let both = shot(&mut ui);
    assert_ne!(px(&both, [400.0, 120.0]), paper(&both), "the long stroke");
    edit(&mut ui, |doc, _| doc.remove_ink(pdf, long));
    let one = shot(&mut ui);
    assert_ne!(px(&one, [215.0, 400.0]), paper(&one), "the short stroke");
    for x in (150..650).step_by(2) {
        for y in [120.0, 200.0, 300.0] {
            assert_eq!(px(&one, [x as f32, y]), paper(&one), "at {x}, {y}");
        }
    }
}

fn attached_ink_follows_its_pdf_while_it_is_dragged() {
    let Some(mut ui) = open() else { return };
    let at = Instant::now();
    edit(&mut ui, |doc, s| {
        let layer = doc.add_layer();
        let kind = BlockKind::Pdf {
            blob: doc.blobs.insert(b"pdf".as_slice().into()),
            pages: vec![[300.0, 300.0]],
        };
        let pdf = (doc.add_block(layer, [100.0, 50.0, 300.0, 300.0], kind)).unwrap();
        let sheet = doc.pdf_pages(pdf).unwrap()[0].id;
        let line =
            Geometry::Packed(pack_stroke(&[[150.0, 100.0, 4.0], [250.0, 100.0, 4.0]], 1));
        doc.add_pdf_ink(pdf, sheet, layer, &line).unwrap();
        s.set_tool(Tool::Select);
        s.selected = Some(ElementHandle::Block(pdf));
    });
    let before = shot(&mut ui);
    let ink = px(&before, [200.0, 100.0]);
    assert_ne!(ink, px(&before, [200.0, 200.0]));
    let mut send = |phase, to| {
        edit(&mut ui, |doc, s| {
            s.mouse_input(doc, 7, phase, false, to, at)
        });
        shot(&mut ui)
    };
    send(Phase::Started, [200.0, 250.0]);
    let held = send(Phase::Moved, [400.0, 350.0]);
    let dropped = send(Phase::Ended, [400.0, 350.0]);
    for r in [held, dropped] {
        assert_eq!(px(&r, [400.0, 200.0]), ink, "where it went");
        assert_ne!(px(&r, [200.0, 100.0]), ink, "where it was");
    }
}

fn a_shot_holds_the_document_and_none_of_the_editing_overlays() {
    let Some(mut ui) = open() else { return };
    let shape = edit(&mut ui, |doc, s| {
        s.set_tool(Tool::Pen);
        drag(doc, s, 1, 100.0, true);
        let layer = doc.layers()[0].id;
        let kind = BlockKind::CodeOutput {
            source: OutputSource::Snapshot(RunOutput {
                language: Lang::Python,
                items: Vec::new(),
                dropped: 0,
                result: None,
            }),
            sizing: Sizing::Manual,
        };
        doc.add_block(layer, [100.0, 400.0, 300.0, 100.0], kind)
    });
    let drawn = shot(&mut ui);
    assert_eq!([drawn.width, drawn.height], [600, 375]);
    let page = px(&drawn, [700.0, 200.0]);
    assert_eq!(page[3], 255);
    assert_ne!(px(&drawn, [300.0, 100.0]), page, "ink");
    assert_eq!(px(&drawn, [300.0, 250.0]), page);
    assert!(shape.is_some());
    {
        assert_ne!(px(&drawn, [250.0, 450.0]), page, "a box for the web view");
    }

    // A selection, and a stroke still being drawn, leave no trace.
    edit(&mut ui, |doc, s| {
        s.set_tool(Tool::Select);
        // A click on the stroke.
        let at = Instant::now();
        s.mouse_input(doc, 3, Phase::Started, false, [300.0, 100.0], at);
        s.mouse_input(doc, 3, Phase::Ended, false, [300.0, 100.0], at);
        assert!(s.selected.is_some(), "selected");
    });
    assert!(shot(&mut ui).rgba == drawn.rgba, "a selection outline");
    edit(&mut ui, |doc, s| {
        s.set_tool(Tool::Pen);
        drag(doc, s, 2, 250.0, false);
    });
    assert!(shot(&mut ui).rgba == drawn.rgba, "the live stroke");
}

fn main() {
    macro_rules! cases {
        ($($name:ident),+) => { run(&[$((stringify!($name), $name)),+]) };
    }
    cases!(
        a_thumbnail_covers_the_view_grown_to_16_by_10_about_its_centre,
        copied_rows_lose_their_padding_and_come_out_rgba,
        attached_ink_does_not_join_up_with_ink_that_is_gone,
        attached_ink_follows_its_pdf_while_it_is_dragged,
        a_shot_holds_the_document_and_none_of_the_editing_overlays
    );
}
