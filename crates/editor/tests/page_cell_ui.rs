use editor::{Editor, session::Session};
use gpui::{
    AppContext as _, ClipboardEntry, ClipboardItem, ClipboardString, Image, ImageFormat,
    Modifiers, MouseButton, Pixels, PlatformInput, Point, point, px,
};
use myelin_core::{
    block::{BlockId, BlockKind, Page},
    doc::Document,
    node::{Kind, NodeData, OBJECT},
    table::Table,
};
use ui::testing::{Harness, run};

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

fn send(ui: &mut Harness, event: PlatformInput) {
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.dispatch_event(event, cx);
        })
        .expect("window");
    redraw(ui);
}

fn press(ui: &mut Harness, position: Point<Pixels>) {
    send(
        ui,
        PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }),
    );
}

fn release(ui: &mut Harness, position: Point<Pixels>) {
    send(
        ui,
        PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
        }),
    );
}

fn drag(ui: &mut Harness, from: Point<Pixels>, to: Point<Pixels>) {
    press(ui, from);
    send(
        ui,
        PlatformInput::MouseMove(gpui::MouseMoveEvent {
            position: to,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        }),
    );
    release(ui, to);
}

fn typ(ui: &mut Harness, text: &str) {
    for c in text.chars() {
        ui.press(&c.to_string());
    }
}

/// An editor on a page holding `table`, and the on-screen middle of cell (row, column) of its 2 by 2.
fn open(table: Table) -> (Harness, BlockId, impl Fn(usize, usize) -> Point<Pixels>) {
    let mut ui = Harness::open(1100., 720., editor::bind_text_input_keys, |window, cx| {
        cx.new(|cx| Editor::new(window, cx))
    });
    ui.cx
        .update_window(ui.window, |root, window, cx| {
            root.downcast::<Editor>()
                .expect("root view")
                .update(cx, |ed, cx| ed.use_headless_page_ui(window, cx));
        })
        .expect("window");
    let page = edit(&mut ui, |doc, _| {
        let layer = doc.add_layer();
        let page = doc
            .add_block(
                layer,
                [40.0, 40.0, 600.0, 400.0],
                BlockKind::Page(Page::custom()),
            )
            .expect("page");
        doc.insert_node(page, 0, NodeData::new(Kind::Table(Box::new(table))))
            .expect("table");
        doc.page_undo_boundary(page);
        page
    });
    edit(&mut ui, |doc, session| session.set_editing(doc, Some(page)));
    redraw(&mut ui);
    let handle = ui.get("column-resize-0-0").bounds.expect("bounds");
    let (mid, top, row) = (handle.center().x, handle.top(), handle.size.height / 2.0);
    let at = move |r: usize, c: usize| {
        let x = if c == 0 {
            mid - px(60.0)
        } else {
            mid + px(60.0)
        };
        point(x, top + row * (r as f32 + 0.5))
    };
    (ui, page, at)
}

fn table(ui: &mut Harness, page: BlockId) -> Table {
    edit(ui, |doc, _| match &doc.nodes(page)[0].kind {
        Kind::Table(t) => (**t).clone(),
        k => panic!("{k:?}"),
    })
}

fn words() -> Table {
    let mut t = Table::blank(1, 2);
    t.header = vec!["a".into(), "b".into()];
    t.rows = vec![vec!["c".into(), "d".into()]];
    t
}

fn dragging_across_cells_selects_the_block_that_keys_apply_to() {
    let (mut ui, page, at) = open(words());
    drag(&mut ui, at(0, 0), at(1, 0));
    ui.press("backspace");
    redraw(&mut ui);
    let t = table(&mut ui, page);
    assert_eq!(
        (t.header, t.rows),
        (
            vec![String::new(), "b".into()],
            vec![vec![String::new(), "d".into()]]
        )
    );
}

fn typing_shortcuts_and_the_link_button_work_in_a_cell() {
    let (mut ui, page, at) = open(Table::blank(1, 2));
    press(&mut ui, at(0, 0));
    release(&mut ui, at(0, 0));
    typ(&mut ui, "**ab**");
    redraw(&mut ui);
    let content = table(&mut ui, page).content(0, 0);
    assert_eq!(content.text, "ab");
    assert!(content.runs()[0].1.bold);

    ui.press("shift-left");
    ui.press("shift-left");
    redraw(&mut ui);
    let link = ui.get("Link").bounds.expect("bounds").center();
    ui.mouse_click(link);
    redraw(&mut ui);
    redraw(&mut ui);
    assert!(
        ui.find("popover-field").is_some(),
        "the address field opens"
    );
    typ(&mut ui, "https://a.b");
    redraw(&mut ui);
    ui.press("enter");
    redraw(&mut ui);
    let content = table(&mut ui, page).content(0, 0);
    assert_eq!(content.runs()[0].1.link(), Some("https://a.b"));
    assert!(ui.find("popover-field").is_none());
}

fn a_rebound_formatting_key_marks_text_and_the_old_one_stops() {
    let (mut ui, page, at) = open(Table::blank(1, 2));
    let marks = |ui: &mut Harness| table(ui, page).content(0, 0).runs()[0].1.clone();
    press(&mut ui, at(0, 0));
    release(&mut ui, at(0, 0));
    typ(&mut ui, "ab");
    ui.press("shift-left");
    ui.press("shift-left");
    ui.press("secondary-shift-s");
    assert!(marks(&mut ui).strike);
    ui.press("secondary-b");
    assert!(marks(&mut ui).bold);

    let binds = serde_json::json!({"editor:bold": {"key": "j", "alt": true}});
    ui.cx
        .update(|cx| cx.set_global(editor::Keybinds::from_json(&binds)));
    ui.press("secondary-b");
    assert!(marks(&mut ui).bold, "the old key does nothing");
    ui.press("alt-j");
    assert!(!marks(&mut ui).bold);

    // The page's own key for a link.
    let binds = serde_json::json!({"editor:bold": {"key": "k", "mod": true}});
    ui.cx
        .update(|cx| cx.set_global(editor::Keybinds::from_json(&binds)));
    ui.press("secondary-k");
    redraw(&mut ui);
    assert!(marks(&mut ui).bold);
    assert!(ui.find("popover-field").is_none());

    let binds = serde_json::json!({"canvas:find": {"key": "k", "mod": true}});
    ui.cx
        .update(|cx| cx.set_global(editor::Keybinds::from_json(&binds)));
    ui.press("secondary-k");
    redraw(&mut ui);
    assert!(ui.find("find-close").is_some());
    assert!(ui.find("popover-field").is_none());
    assert_eq!(table(&mut ui, page).content(0, 0).text, "ab");
}

fn a_click_on_a_cell_checkbox_ticks_it_and_a_formula_block_opens_its_source() {
    let mut t = Table::blank(1, 2);
    t.header = vec!["do".into(), "x^2".into()];
    t.data_mut(0, 0).kind = Some(Kind::Task {
        level: 0,
        checked: false,
    });
    t.data_mut(0, 1).kind = Some(Kind::Math);
    let (mut ui, page, at) = open(t);
    let handle = ui.get("column-resize-0-0").bounds.expect("bounds");
    // Sweep the task's left margin, where its box hangs, until it ticks.
    let checked = |ui: &mut Harness| {
        matches!(
            table(ui, page).blocks(0, 0)[0].kind,
            Kind::Task { checked: true, .. }
        )
    };
    let y = at(0, 0).y;
    let mut x = handle.center().x - px(20.0);
    while !checked(&mut ui) && x > px(0.0) {
        x -= px(4.0);
        press(&mut ui, point(x, y));
        release(&mut ui, point(x, y));
    }
    assert!(checked(&mut ui));

    press(&mut ui, at(0, 1));
    release(&mut ui, at(0, 1));
    redraw(&mut ui);
    assert!(ui.find("popover-field").is_some());
    ui.press("escape");
    redraw(&mut ui);
    assert!(ui.find("popover-field").is_none());
}

fn png() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(100, 50)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn a_pasted_image_wins_over_the_text_beside_it() {
    let (mut ui, page, at) = open(words());
    press(&mut ui, at(0, 0));
    release(&mut ui, at(0, 0));
    let blocks = |ui: &mut Harness| {
        edit(ui, |doc, _| {
            let layer = doc.layers()[0].id;
            doc.blocks(layer)
                .iter()
                .filter(|b| matches!(b.kind, BlockKind::Image(_)))
                .count()
        })
    };
    ui.cx.update(|cx| {
        let text = ClipboardString::new("alt text".into());
        let image = Image::from_bytes(ImageFormat::Png, png());
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::String(text), ClipboardEntry::Image(image)],
        })
    });
    ui.press("secondary-v");
    redraw(&mut ui);
    assert_eq!(blocks(&mut ui), 1);
    assert_eq!(table(&mut ui, page).cell(0, 0), Some("a"));

    // Bytes that are no image leave the text to be pasted.
    ui.cx.update(|cx| {
        let text = ClipboardString::new("!".into());
        let image = Image::from_bytes(ImageFormat::Png, b"no".to_vec());
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::String(text), ClipboardEntry::Image(image)],
        })
    });
    ui.press("secondary-v");
    redraw(&mut ui);
    assert_eq!(blocks(&mut ui), 1);
    assert!(table(&mut ui, page).cell(0, 0).unwrap().contains('!'));

    // The same in the page's own text, under the table.
    press(&mut ui, at(1, 0));
    release(&mut ui, at(1, 0));
    ui.press("down");
    ui.cx.update(|cx| {
        let text = ClipboardString::new("alt text".into());
        let image = Image::from_bytes(ImageFormat::Png, png());
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::String(text), ClipboardEntry::Image(image)],
        })
    });
    ui.press("secondary-v");
    redraw(&mut ui);
    assert_eq!(blocks(&mut ui), 2);
    let after = edit(&mut ui, |doc, _| doc.nodes(page)[1].text.clone());
    assert_eq!(after, "");
}

fn a_click_on_a_formula_in_a_cell_opens_its_field_and_typing_changes_it() {
    let mut t = words();
    t.header[0] = OBJECT.into();
    let data = t.data_mut(0, 0);
    data.objects = vec![(0, "x^2".into())];
    data.runs = vec![(OBJECT.len_utf8(), Default::default())];
    let (mut ui, page, at) = open(t);
    let handle = ui.get("column-resize-0-0").bounds.expect("bounds");
    let y = at(0, 0).y;
    // Sweep the cell leftwards until the formula is under the pointer.
    let mut x = handle.center().x - px(20.0);
    while ui.find("popover-field").is_none() && x > px(0.0) {
        x -= px(4.0);
        press(&mut ui, point(x, y));
        release(&mut ui, point(x, y));
        redraw(&mut ui);
    }
    assert!(ui.find("popover-field").is_some());
    typ(&mut ui, "+1");
    ui.press("enter");
    redraw(&mut ui);
    assert!(ui.find("popover-field").is_none());
    let content = table(&mut ui, page).content(0, 0);
    assert_eq!(content.objects, [(0, "x^2+1".to_string())]);
}

fn main() {
    run(&[
        (
            "a_pasted_image_wins_over_the_text_beside_it",
            a_pasted_image_wins_over_the_text_beside_it,
        ),
        (
            "a_click_on_a_formula_in_a_cell_opens_its_field_and_typing_changes_it",
            a_click_on_a_formula_in_a_cell_opens_its_field_and_typing_changes_it,
        ),
        (
            "dragging_across_cells_selects_the_block_that_keys_apply_to",
            dragging_across_cells_selects_the_block_that_keys_apply_to,
        ),
        (
            "typing_shortcuts_and_the_link_button_work_in_a_cell",
            typing_shortcuts_and_the_link_button_work_in_a_cell,
        ),
        (
            "a_rebound_formatting_key_marks_text_and_the_old_one_stops",
            a_rebound_formatting_key_marks_text_and_the_old_one_stops,
        ),
        (
            "a_click_on_a_cell_checkbox_ticks_it_and_a_formula_block_opens_its_source",
            a_click_on_a_cell_checkbox_ticks_it_and_a_formula_block_opens_its_source,
        ),
    ]);
}
