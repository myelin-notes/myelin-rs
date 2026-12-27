use std::sync::Arc;

use editor::{Editor, blocks::pdf, session::Session};
use gpui::AppContext as _;
use myelin_core::{
    block::{Blobs, BlockId},
    doc::{Document, ElementHandle},
};
use ui::testing::{Harness, run};

const VIEW: [f32; 2] = [1100., 720.];
const PAGE: [f32; 2] = [200., 200.];

/// Two pages sharing one content stream on the first only: two words, a second line and an OCR-style invisible one.
fn fixture() -> Arc<[u8]> {
    let content = "BT /F1 12 Tf 20 150 Td (Hello) Tj 40 0 Td (World) Tj -40 -20 Td (second line) Tj 3 Tr 0 -20 Td (hidden ocr) Tj ET";
    let stream = format!(
        "<< /Length {} >>\nstream\n{content}\nendstream",
        content.len()
    );
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
        &stream,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>",
    ];
    let mut out = "%PDF-1.7\n".to_owned();
    for (i, body) in objects.iter().enumerate() {
        out += &format!("{} 0 obj\n{body}\nendobj\n", i + 1);
    }
    out += "trailer\n<< /Root 1 0 R >>\n%%EOF";
    out.into_bytes().into()
}

fn open() -> Harness {
    Harness::open(
        VIEW[0],
        VIEW[1],
        editor::bind_text_input_keys,
        |window, cx| cx.new(|cx| Editor::new(window, cx)),
    )
}

/// The canvas is a cached view, so its controls are in the accessibility tree only on a frame that re-rendered it.
fn redraw(ui: &mut Harness) {
    ui.cx.run_until_parked();
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx)
        })
        .expect("window");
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
    redraw(ui);
    out
}

fn click(ui: &mut Harness, id: &str) {
    ui.click(id);
    redraw(ui);
}

fn imported() -> (Harness, BlockId) {
    let mut ui = open();
    let id = edit(&mut ui, |doc, session| {
        let bytes = fixture();
        pdf::add(
            doc,
            session,
            None,
            VIEW,
            bytes,
            vec![PAGE; 2],
            Some("Paper.pdf".into()),
        )
        .expect("pdf")
    });
    // Keep the header and the buttons on screen.
    edit(&mut ui, |doc, _| {
        doc.set_rect(&ElementHandle::Block(id), [300., 100., 200., 440.])
    });
    (ui, id)
}

/// A second editor opened on the saved document and its files.
fn reopened(ui: &mut Harness) -> Harness {
    let (saved, blobs): (Vec<u8>, Blobs) = edit(ui, |doc, _| (doc.encode(), doc.blobs.clone()));
    let mut next = open();
    edit(&mut next, |doc, _| {
        *doc = Document::load(&saved).expect("load");
        doc.blobs = blobs;
    });
    next
}

fn shown(ui: &mut Harness, id: BlockId) -> [f32; 4] {
    edit(ui, |doc, _| {
        doc.pdf_display_rect(id, doc.find_block(id).unwrap().1.rect)
            .unwrap()
    })
}

fn pages(ui: &mut Harness, id: BlockId) -> usize {
    edit(ui, |doc, _| doc.pdf_pages(id).unwrap().len())
}

fn undo(ui: &mut Harness, redo: bool) {
    assert!(edit(ui, |doc, _| doc.canvas_undo(redo)));
}

fn import_names_the_file_and_stores_each_pages_text() {
    let (mut ui, id) = imported();
    let name = format!("pdf-name-{id}");
    assert_eq!(ui.get(&name).label.as_deref(), Some("Paper.pdf"));
    let texts = |ui: &mut Harness| {
        edit(ui, |doc, _| {
            let originals = doc.pdf_original_pages(id).unwrap();
            originals
                .iter()
                .map(|p| doc.pdf_extracted_text(id, p.id))
                .collect::<Vec<_>>()
        })
    };
    let want = vec![
        Some("Hello World\nsecond line\nhidden ocr".to_owned()),
        Some(String::new()),
    ];
    assert_eq!(texts(&mut ui), want);
    // The move after the import, then the import itself with its name.
    undo(&mut ui, false);
    undo(&mut ui, false);
    assert!(ui.find(&name).is_none());
    undo(&mut ui, true);
    undo(&mut ui, true);
    assert_eq!(texts(&mut ui), want);
    let mut ui = reopened(&mut ui);
    assert_eq!(ui.get(&name).label.as_deref(), Some("Paper.pdf"));
    assert_eq!(texts(&mut ui), want);
}

fn a_pdf_saved_without_text_is_extracted_when_opened() {
    let mut ui = open();
    let id = edit(&mut ui, |doc, _| {
        let layer = doc.add_layer();
        let blob = doc.blobs.insert(fixture());
        let kind = myelin_core::block::BlockKind::Pdf {
            blob,
            pages: vec![PAGE; 2],
        };
        doc.add_block(layer, [0., 0., 200., 440.], kind).unwrap()
    });
    let text = edit(&mut ui, |doc, _| {
        doc.pdf_extracted_text(id, doc.pdf_original_pages(id).unwrap()[0].id)
    });
    assert!(text.unwrap().starts_with("Hello World"));
}

fn the_frame_menu_switches_between_pages_and_columns() {
    let (mut ui, id) = imported();
    assert_eq!(shown(&mut ui, id), [300., 100., 200., 440.]);
    click(&mut ui, &format!("pdf-menu-{id}"));
    assert_eq!(ui.get("pdf-layout-vertical").selected, Some(true));
    assert_eq!(
        ui.get("pdf-layout-vertical").label.as_deref(),
        Some("Pages")
    );
    click(&mut ui, "pdf-layout-horizontal");
    assert!(ui.find("pdf-layout-horizontal").is_none());
    assert_eq!(shown(&mut ui, id), [300., 100., 440., 200.]);
    // The gap button between the pages sits between the columns, half way down.
    let gap = ui.get(&format!("pdf-add-{id}-1")).bounds.unwrap().center();
    assert_eq!([f32::from(gap.x), f32::from(gap.y)], [520., 200.]);

    let mut again = reopened(&mut ui);
    assert!(edit(&mut again, |doc, _| doc.pdf_horizontal(id)));
    assert_eq!(shown(&mut again, id), [300., 100., 440., 200.]);
    click(&mut again, &format!("pdf-menu-{id}"));
    assert_eq!(again.get("pdf-layout-horizontal").selected, Some(true));
    click(&mut again, "pdf-layout-vertical");
    assert_eq!(shown(&mut again, id), [300., 100., 200., 440.]);

    undo(&mut ui, false);
    assert_eq!(shown(&mut ui, id), [300., 100., 200., 440.]);
    undo(&mut ui, true);
    assert_eq!(shown(&mut ui, id), [300., 100., 440., 200.]);
}

fn page_buttons_insert_and_delete_pages_in_single_undo_steps() {
    let (mut ui, id) = imported();
    let add = format!("pdf-add-{id}-1");
    assert_eq!(ui.get(&add).label.as_deref(), Some("Add blank page"));
    assert_eq!(
        ui.get(&format!("pdf-delete-{id}-0")).label.as_deref(),
        Some("Delete page")
    );
    click(&mut ui, &add);
    assert_eq!(pages(&mut ui, id), 3);
    assert_eq!(shown(&mut ui, id), [300., 100., 200., 680.]);
    let mut again = reopened(&mut ui);
    assert_eq!(pages(&mut again, id), 3);
    assert!(again.find(&format!("pdf-delete-{id}-2")).is_some());

    // Deleting every original but the last never rescales what is left.
    click(&mut ui, &format!("pdf-delete-{id}-2"));
    click(&mut ui, &format!("pdf-delete-{id}-0"));
    assert_eq!(shown(&mut ui, id), [300., 100., 200., 200.]);
    assert!(
        ui.find(&format!("pdf-delete-{id}-0")).is_none(),
        "one page stays"
    );
    undo(&mut ui, false);
    assert_eq!(pages(&mut ui, id), 2);
    undo(&mut ui, false);
    assert_eq!(pages(&mut ui, id), 3);
    undo(&mut ui, false);
    assert_eq!(pages(&mut ui, id), 2);
    undo(&mut ui, true);
    assert_eq!(pages(&mut ui, id), 3);
}

fn deleting_a_pdf_page_takes_what_is_attached_unless_it_is_locked() {
    let (mut ui, id) = imported();
    let [first, second] = edit(&mut ui, |doc, _| {
        let layer = doc.layers()[0].id;
        let sheets = doc.pdf_pages(id).unwrap();
        [0, 1].map(|i| {
            let kind = myelin_core::block::BlockKind::Text {
                text: "t".into(),
                size: 16.,
                color: 0,
            };
            // Clear of the delete button at the top right.
            let rect = [320., 200. + 240. * i as f32, 20., 20.];
            let block = doc.add_block(layer, rect, kind).unwrap();
            assert!(doc.anchor_block_to_pdf(block, id, sheets[i].id));
            ElementHandle::Block(block)
        })
    });
    let delete = format!("pdf-delete-{id}-0");
    let lock = |ui: &mut Harness, on| {
        assert!(edit(ui, |doc, _| doc.set_locked(&first, on)));
    };
    let there = |ui: &mut Harness| {
        edit(ui, |doc, _| {
            [&first, &second].map(|e| doc.bounds(e).is_some())
        })
    };
    lock(&mut ui, true);
    click(&mut ui, &delete);
    assert_eq!((pages(&mut ui, id), there(&mut ui)), (2, [true, true]));
    lock(&mut ui, false);
    click(&mut ui, &delete);
    assert_eq!((pages(&mut ui, id), there(&mut ui)), (1, [false, true]));
    undo(&mut ui, false);
    assert_eq!((pages(&mut ui, id), there(&mut ui)), (2, [true, true]));
}

fn a_pointer_press_on_a_page_button_stays_off_the_canvas() {
    let (mut ui, id) = imported();
    edit(&mut ui, |_, session| session.selected = None);
    let at = ui.get(&format!("pdf-add-{id}-2")).bounds.unwrap().center();
    ui.mouse_click(at);
    redraw(&mut ui);
    assert_eq!(pages(&mut ui, id), 3);
    assert!(edit(&mut ui, |doc, session| {
        session.selected.is_none() && doc.pdf_ink().is_empty()
    }));
}

fn a_locked_pdf_keeps_its_name_and_offers_no_page_controls() {
    let (mut ui, id) = imported();
    edit(&mut ui, |doc, _| {
        doc.set_locked(&ElementHandle::Block(id), true)
    });
    assert!(ui.find(&format!("pdf-name-{id}")).is_some());
    for prefix in ["pdf-menu-", "pdf-add-", "pdf-delete-"] {
        assert!(ui.ids(prefix).is_empty(), "{prefix}");
    }
    assert!(!edit(&mut ui, |doc, _| doc.set_pdf_horizontal(id, true)));
}

fn content_over_a_page_hides_the_button_beneath_it() {
    let (mut ui, id) = imported();
    let delete = format!("pdf-delete-{id}-0");
    assert!(ui.find(&delete).is_some());
    edit(&mut ui, |doc, _| {
        let layer = doc.layers()[0].id;
        let kind = myelin_core::block::BlockKind::Flag {
            type_id: "flag".into(),
            label: "over".into(),
        };
        doc.add_block(layer, [470., 100., 40., 40.], kind).unwrap()
    });
    assert!(ui.find(&delete).is_none());
    assert!(ui.find(&format!("pdf-delete-{id}-1")).is_some());
}

fn main() {
    run(&[
        (
            "import_names_the_file_and_stores_each_pages_text",
            import_names_the_file_and_stores_each_pages_text,
        ),
        (
            "a_pdf_saved_without_text_is_extracted_when_opened",
            a_pdf_saved_without_text_is_extracted_when_opened,
        ),
        (
            "the_frame_menu_switches_between_pages_and_columns",
            the_frame_menu_switches_between_pages_and_columns,
        ),
        (
            "page_buttons_insert_and_delete_pages_in_single_undo_steps",
            page_buttons_insert_and_delete_pages_in_single_undo_steps,
        ),
        (
            "deleting_a_pdf_page_takes_what_is_attached_unless_it_is_locked",
            deleting_a_pdf_page_takes_what_is_attached_unless_it_is_locked,
        ),
        (
            "a_pointer_press_on_a_page_button_stays_off_the_canvas",
            a_pointer_press_on_a_page_button_stays_off_the_canvas,
        ),
        (
            "a_locked_pdf_keeps_its_name_and_offers_no_page_controls",
            a_locked_pdf_keeps_its_name_and_offers_no_page_controls,
        ),
        (
            "content_over_a_page_hides_the_button_beneath_it",
            content_over_a_page_hides_the_button_beneath_it,
        ),
    ]);
}
