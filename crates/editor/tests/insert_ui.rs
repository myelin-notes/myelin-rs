use std::{io::Cursor, path::PathBuf};

use editor::{
    Editor,
    session::{Session, Tool},
};
use gpui::{
    AppContext as _, ClipboardItem, ExternalPaths, FileDropEvent, Focusable as _, Image,
    ImageFormat, Keystroke, MouseButton, PlatformInput, point, px,
};
use myelin_core::{
    block::{BlockKind, Page, Preset},
    doc::{Document, ElementHandle},
    node::{Kind, MarkEdit, NodeData, Pos},
};
use ui::testing::{Harness, run};

fn open() -> Harness {
    Harness::open(1000., 800., editor::bind_text_input_keys, |window, cx| {
        cx.new(|cx| Editor::new(window, cx))
    })
}

fn state<R>(ui: &mut Harness, f: impl FnOnce(&mut Document, &mut Session) -> R) -> R {
    let out = ui
        .cx
        .update_window(ui.window, |root, _, cx| {
            let editor = root.downcast::<Editor>().unwrap();
            editor.update(cx, |e, cx| e.edit_canvas(cx, f))
        })
        .unwrap();
    ui.frame();
    out
}

fn kinds(d: &Document) -> Vec<(BlockKind, [f32; 4])> {
    d.layers()
        .iter()
        .flat_map(|l| d.blocks(l.id))
        .map(|b| (b.kind.clone(), b.rect))
        .collect()
}

fn png() -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image::RgbaImage::new(100, 50)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn click_at(ui: &mut Harness, x: f32, y: f32) {
    ui.mouse_click(point(px(x), px(y)));
}

fn pasting_and_dropping_add_images_at_their_points() {
    let mut ui = open();
    let bytes = png();
    ui.cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
            ImageFormat::Png,
            bytes.clone(),
        )))
    });
    ui.press("secondary-v");
    ui.frame();
    let got = state(&mut ui, |d, _| kinds(d));
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1, [450., 375., 100., 50.]);
    let BlockKind::Image(i) = &got[0].0 else {
        panic!("{:?}", got[0].0)
    };
    assert_eq!(i.source_size, [100, 50]);
    assert_eq!(
        state(&mut ui, |d, _| d.blobs.get(&i.blob)).as_deref(),
        Some(&bytes[..])
    );

    let dir = std::env::temp_dir().join(format!("myelin-drop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut paths = ExternalPaths(Default::default());
    for (name, data) in [
        ("a.png", &bytes[..]),
        ("broken.png", b"no"),
        ("a.txt", b"no"),
    ] {
        let path: PathBuf = dir.join(name);
        std::fs::write(&path, data).unwrap();
        paths.0.push(path);
    }
    let at = point(px(300.), px(200.));
    for event in [
        FileDropEvent::Entered {
            position: at,
            paths,
        },
        FileDropEvent::Submit { position: at },
    ] {
        ui.cx
            .update_window(ui.window, |_, window, cx| {
                window.dispatch_event(PlatformInput::FileDrop(event), cx);
            })
            .unwrap();
        ui.frame();
    }
    ui.frame();
    let got = state(&mut ui, |d, _| kinds(d));
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(got.len(), 2, "only the readable image is added");
    assert_eq!(got[1].1, [250., 175., 100., 50.]);
}

fn a_dropped_audio_file_keeps_its_bytes_name_and_decoded_length() {
    let mut ui = open();
    let bytes = include_bytes!("../../platform-adapter/tests/fixtures/tone.mp3");
    let path = std::env::temp_dir().join(format!("myelin-memo-{}.MP3", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    ui.cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![gpui::ClipboardEntry::ExternalPaths(ExternalPaths(
                [path.clone()].into_iter().collect(),
            ))],
        })
    });
    ui.press("secondary-v");
    ui.frame();
    std::fs::remove_file(&path).unwrap();
    let (source, blob) = state(&mut ui, |d, _| {
        let (BlockKind::Audio { .. }, _) = kinds(d).remove(0) else {
            panic!("no audio card")
        };
        let layer = d.layers()[0].id;
        let id = d.blocks(layer)[0].id;
        let source = d.audio_source(id).unwrap();
        let blob = d.blobs.get(&source.blob);
        (source, blob)
    });
    assert_eq!(blob.as_deref(), Some(&bytes[..]));
    assert_eq!(source.mime_type, "audio/mpeg");
    assert!(source.file_name.ends_with(".MP3"), "{}", source.file_name);
    if cfg!(target_os = "macos") {
        assert!(
            (0.28..0.4).contains(&source.duration),
            "{}",
            source.duration
        );
    }
}

fn the_insert_menu_offers_images() {
    let mut ui = open();
    ui.click("insert");
    assert_eq!(
        ui.get("insert-image").label.as_deref(),
        Some("Import image")
    );
    ui.get("insert-paste");
}

fn double_click_at(ui: &mut Harness, x: f32, y: f32) {
    click_at(ui, x, y);
    let (button, position) = (MouseButton::Left, point(px(x), px(y)));
    for event in [
        PlatformInput::MouseDown(gpui::MouseDownEvent {
            button,
            position,
            modifiers: Default::default(),
            click_count: 2,
            first_mouse: false,
        }),
        PlatformInput::MouseUp(gpui::MouseUpEvent {
            button,
            position,
            modifiers: Default::default(),
            click_count: 2,
        }),
    ] {
        ui.cx
            .update_window(ui.window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
        ui.frame();
    }
}

fn a_double_click_on_empty_canvas_opens_the_insert_menu_there() {
    let mut ui = open();
    ui.click("tool-1");
    double_click_at(&mut ui, 400., 300.);
    ui.advance(std::time::Duration::from_secs(1));
    let item = ui.get("insert-audio").bounds.unwrap();
    assert!(
        item.left() >= px(400.) && item.left() < px(420.),
        "{item:?}"
    );
    assert!(item.top() > px(300.), "{item:?}");
    ui.press("escape");
    assert!(ui.find("insert-audio").is_none());

    double_click_at(&mut ui, 400., 300.);
    ui.click("insert-audio");
    assert!(ui.find("insert-audio").is_none());
    let placed = state(&mut ui, |d, _| kinds(d));
    assert_eq!(placed.len(), 1);
    assert_eq!(placed[0].1[..2], [400., 300.]);

    double_click_at(&mut ui, 410., 310.);
    assert!(
        ui.find("insert-audio").is_none(),
        "the card is not empty canvas"
    );

    // The corner has no room for the menu, which stays on screen.
    double_click_at(&mut ui, 700., 780.);
    ui.advance(std::time::Duration::from_secs(1));
    let item = ui.get("insert-audio").bounds.unwrap();
    assert!(item.bottom() < px(800.), "{item:?}");

    // From the button, things still go to the middle of the view.
    click_at(&mut ui, 700., 700.);
    ui.click("insert");
    ui.click("insert-audio");
    let placed = state(&mut ui, |d, _| kinds(d));
    let [x, y, w, h] = placed[1].1;
    assert_eq!([x + w / 2., y + h / 2.], [500., 400.]);
}

fn pages_and_formulas_come_from_the_insert_menu() {
    let mut ui = open();
    // Without a GPU, the formula gets its text input only this way.
    ui.cx
        .update_window(ui.window, |root, window, cx| {
            let editor = root.downcast::<Editor>().unwrap();
            editor.update(cx, |e, cx| e.use_headless_page_ui(window, cx));
        })
        .unwrap();
    let tool = |ui: &mut Harness| state(ui, |_, s| s.tool);
    for (item, placing) in [("insert-page", Tool::Page), ("insert-latex", Tool::Latex)] {
        state(&mut ui, |_, s| s.set_tool(Tool::Highlighter));
        ui.click("insert");
        ui.click(item);
        assert_eq!(tool(&mut ui), placing);
        assert_eq!(ui.get("insert").selected, Some(true));
        // Without a keyboard, the button is the way out.
        ui.click("insert");
        assert_eq!(tool(&mut ui), Tool::Highlighter);
        ui.press("escape");
    }
    assert!(state(&mut ui, |d, _| kinds(d)).is_empty());

    ui.click("tool-1");
    double_click_at(&mut ui, 400., 300.);
    ui.click("insert-latex");
    assert_eq!(tool(&mut ui), Tool::Select);
    let focused = ui
        .cx
        .update_window(ui.window, |root, window, cx| {
            let input = root.downcast::<Editor>().unwrap().read(cx).text_input(cx);
            input.is_some_and(|i| i.read(cx).focus_handle(cx).is_focused(window))
        })
        .unwrap();
    assert!(focused, "the formula is ready to type into");
    let placed = state(&mut ui, |d, _| kinds(d));
    assert!(matches!(placed[0].0, BlockKind::Latex { .. }));
    assert_eq!(placed[0].1[..2], [400., 300.]);
    ui.press("escape");

    double_click_at(&mut ui, 300., 500.);
    ui.click("insert-page");
    let placed = state(&mut ui, |d, _| kinds(d));
    let page = placed
        .iter()
        .find(|p| matches!(p.0, BlockKind::Page(_)))
        .unwrap();
    assert_eq!(page.1[..2], [300., 500.]);
}

fn a_double_click_or_the_button_crops() {
    let mut ui = open();
    let bytes = png();
    ui.cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
            ImageFormat::Png,
            bytes,
        )))
    });
    ui.press("secondary-v");
    ui.click("tool-1");
    click_at(&mut ui, 500., 400.);
    assert_eq!(ui.get("crop").label.as_deref(), Some("Crop"));
    ui.click("crop");
    assert_eq!(ui.get("crop").label.as_deref(), Some("Apply crop"));
    ui.press("escape");
    assert_eq!(state(&mut ui, |_, s| s.cropping()), None);
}

fn a_flag_is_placed_typed_labelled_and_follows_its_definitions() {
    let mut ui = open();
    ui.click("tool-7");
    ui.click("tool-7");
    assert_eq!(ui.get("flag-type-0").label.as_deref(), Some("Review"));
    ui.click("flag-type-1");
    click_at(&mut ui, 500., 400.);
    let placed = state(&mut ui, |d, _| kinds(d));
    assert_eq!(
        placed,
        [(
            BlockKind::Flag {
                type_id: "todo".into(),
                label: String::new()
            },
            [500., 400., 0., 0.]
        )]
    );

    // Pick it with the select tool, by its icon rather than its foot.
    ui.click("tool-1");
    click_at(&mut ui, 505., 380.);
    ui.click("flag-label");
    ui.press("o");
    ui.press("k");
    ui.press("enter");
    ui.frame();
    let label = |ui: &mut Harness| match state(ui, |d, _| kinds(d)).remove(0).0 {
        BlockKind::Flag { label, .. } => label,
        k => panic!("{k:?}"),
    };
    assert_eq!(label(&mut ui), "ok");

    let saved = state(&mut ui, |d, _| d.encode());
    ui.cx.update(|cx| {
        editor::set_flag_types(
            serde_json::json!([{"id": "mine", "name": "Mine", "color": "#112233"}]),
            cx,
        )
    });
    ui.frame();
    let (types, after) = state(&mut ui, |d, s| (s.flag_types.clone(), d.encode()));
    assert_eq!(types.len(), 1);
    assert_eq!(saved, after, "definitions change the look, not the canvas");

    ui.click("flags-chip");
    assert_eq!(ui.get("flag-row-0").label.as_deref(), Some("ok"));
    ui.click("flag-change-0");
    ui.click("flag-pick-0");
    let got = state(&mut ui, |d, _| kinds(d));
    assert!(matches!(&got[0].0, BlockKind::Flag { type_id, .. } if type_id == "mine"));
    ui.click("flag-remove-0");
    assert!(state(&mut ui, |d, _| kinds(d)).is_empty());
    assert!(ui.find("flags-chip").is_none());
}

fn a_typed_formula_size_commits_to_the_formula_it_was_opened_on() {
    let mut ui = open();
    let id = state(&mut ui, |d, s| {
        let layer = d.add_layer();
        let kind = BlockKind::Latex {
            src: "x^2".into(),
            color: 0,
        };
        let id = d.add_block(layer, [400., 400., 40., 20.], kind).unwrap();
        editor::session::set_latex_size(d, id, 16.0);
        s.set_tool(Tool::Select);
        s.selected = Some(ElementHandle::Block(id));
        id
    });
    let size = |ui: &mut Harness| {
        state(ui, |d, s| {
            s.selected = Some(ElementHandle::Block(id));
            s.latex_size(d).unwrap()
        })
    };
    let typing = |ui: &mut Harness, keys: &[&str]| {
        // The bar is placed from its measured size, a frame behind.
        ui.frame();
        ui.frame();
        let at = ui.get("latex-size").bounds.unwrap().center();
        ui.mouse_click(at);
        ui.frame();
        keys.iter().for_each(|k| ui.press(k));
        ui.frame();
    };

    typing(&mut ui, &["3", "2", "enter"]);
    assert_eq!(size(&mut ui), 32.0);
    typing(&mut ui, &["4", "0", "escape"]);
    assert_eq!(size(&mut ui), 32.0);
    typing(&mut ui, &["backspace", "enter"]);
    assert_eq!(size(&mut ui), 32.0);
    typing(&mut ui, &["4", "0"]);
    ui.click("latex-larger");
    ui.frame();
    assert_eq!(size(&mut ui), 34.0);

    // Pressing empty canvas deselects the formula before the field settles.
    typing(&mut ui, &["2", "0"]);
    click_at(&mut ui, 700., 650.);
    ui.frame();
    assert!(state(&mut ui, |_, s| s.selected.is_none()));
    assert_eq!(size(&mut ui), 20.0);
}

fn keys_pick_tools_and_leave_typing_alone() {
    let mut ui = open();
    let tool = |ui: &mut Harness| state(ui, |_, s| s.tool);
    ui.press("h");
    assert_eq!(tool(&mut ui), Tool::Highlighter);
    ui.press("f");
    assert_eq!(tool(&mut ui), Tool::Page);
    ui.press("escape");
    assert_eq!(tool(&mut ui), Tool::Highlighter);
    ui.press("f");
    click_at(&mut ui, 300., 200.);
    let (tool_now, page) = state(&mut ui, |_, s| (s.tool, s.selected.clone()));
    assert_eq!(tool_now, Tool::Select);
    assert!(page.is_some());

    ui.press("t");
    click_at(&mut ui, 100., 100.);
    ui.frame();
    ui.press("p");
    let (tool_now, editing) = state(&mut ui, |_, s| (s.tool, s.editing()));
    assert_eq!(tool_now, Tool::Select, "a letter typed into the box");
    assert!(editing.is_some());
}

fn a_left_drag_pans_while_space_is_held() {
    let mut ui = open();
    // Focus changes are only told to an active window.
    ui.cx
        .update_window(ui.window, |_, window, _| window.activate())
        .unwrap();
    ui.frame();
    ui.press("v");
    let offset = |ui: &mut Harness| state(ui, |_, s| s.camera.offset);
    let from = offset(&mut ui);
    let send = |ui: &mut Harness, event: PlatformInput| {
        ui.cx
            .update_window(ui.window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
        ui.frame();
    };
    let drag = |ui: &mut Harness| {
        let (a, b) = (point(px(400.), px(300.)), point(px(450.), px(320.)));
        send(
            ui,
            PlatformInput::MouseDown(gpui::MouseDownEvent {
                position: a,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
        );
        send(
            ui,
            PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: b,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
        );
        send(
            ui,
            PlatformInput::MouseUp(gpui::MouseUpEvent {
                position: b,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
        );
    };
    let space = Keystroke::parse("space").unwrap();
    let down = PlatformInput::KeyDown(gpui::KeyDownEvent {
        keystroke: space.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    send(&mut ui, down.clone());
    drag(&mut ui);
    let panned = offset(&mut ui);
    assert_eq!([panned[0] - from[0], panned[1] - from[1]], [50., 20.]);
    send(
        &mut ui,
        PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke: space }),
    );
    drag(&mut ui);
    assert_eq!(offset(&mut ui), panned);

    // Something else takes the keys before the release, which then never reaches the canvas.
    send(&mut ui, down);
    let canvas = ui
        .cx
        .update_window(ui.window, |_, window, cx| {
            let canvas = window.focused(cx).unwrap();
            window.focus(&cx.focus_handle(), cx);
            canvas
        })
        .unwrap();
    ui.frame();
    ui.cx
        .update_window(ui.window, |_, window, cx| window.focus(&canvas, cx))
        .unwrap();
    ui.frame();
    drag(&mut ui);
    assert_eq!(offset(&mut ui), panned);
}

fn rebound_keys_and_buttons_run_canvas_actions() {
    let mut ui = open();
    let send = |ui: &mut Harness, event: PlatformInput| {
        ui.cx
            .update_window(ui.window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
        ui.frame();
    };
    let bind = |ui: &mut Harness, binds: serde_json::Value| {
        ui.cx
            .update(|cx| cx.set_global(editor::Keybinds::from_json(&binds)));
    };
    let mouse = |button, position, down| {
        if down {
            PlatformInput::MouseDown(gpui::MouseDownEvent {
                button,
                position,
                click_count: 1,
                ..Default::default()
            })
        } else {
            PlatformInput::MouseUp(gpui::MouseUpEvent {
                button,
                position,
                click_count: 1,
                ..Default::default()
            })
        }
    };
    let (a, b) = (point(px(400.), px(300.)), point(px(450.), px(320.)));
    // How far a left drag pans.
    let drag = |ui: &mut Harness| {
        let from = state(ui, |_, s| s.camera.offset);
        send(ui, mouse(MouseButton::Left, a, true));
        send(
            ui,
            PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: b,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
        );
        send(ui, mouse(MouseButton::Left, b, false));
        let to = state(ui, |_, s| s.camera.offset);
        [to[0] - from[0], to[1] - from[1]]
    };

    bind(
        &mut ui,
        serde_json::json!({
            "canvas:pan": {"key": "Mouse3"},
            "canvas:tool-highlighter": {"key": "Mouse2"},
            "canvas:tool-pen": {"key": "ArrowUp", "shift": true},
        }),
    );
    ui.press("v");
    let back = MouseButton::Navigate(gpui::NavigationDirection::Back);
    send(&mut ui, mouse(back, a, true));
    assert_eq!(drag(&mut ui), [50., 20.]);
    send(&mut ui, mouse(back, a, false));
    assert_eq!(drag(&mut ui), [0., 0.]);

    let tool = |ui: &mut Harness| state(ui, |_, s| s.tool);
    send(&mut ui, mouse(MouseButton::Right, a, true));
    send(&mut ui, mouse(MouseButton::Right, a, false));
    assert_eq!(tool(&mut ui), Tool::Highlighter);
    ui.press("p");
    assert_eq!(tool(&mut ui), Tool::Highlighter);
    ui.press("shift-up");
    assert_eq!(tool(&mut ui), Tool::Pen);

    // The key-up of a Command combo never comes; Command's own release has to do.
    bind(
        &mut ui,
        serde_json::json!({"canvas:pan": {"key": "g", "mod": true}}),
    );
    ui.press("v");
    let modifiers = gpui::Modifiers::secondary_key();
    send(
        &mut ui,
        PlatformInput::ModifiersChanged(gpui::ModifiersChangedEvent {
            modifiers,
            ..Default::default()
        }),
    );
    send(
        &mut ui,
        PlatformInput::KeyDown(gpui::KeyDownEvent {
            keystroke: Keystroke::parse("secondary-g").unwrap(),
            is_held: false,
            prefer_character_input: false,
        }),
    );
    assert_eq!(drag(&mut ui), [50., 20.]);
    send(&mut ui, PlatformInput::ModifiersChanged(Default::default()));
    assert_eq!(drag(&mut ui), [0., 0.]);
}

fn the_text_tool_gives_a_box_the_stored_style_and_the_bar_restyles_it() {
    let mut ui = open();
    state(&mut ui, |_, s| {
        s.tool = Tool::Text;
        s.text_style.color = Some([1, 2, 3]);
    });
    click_at(&mut ui, 500., 400.);
    ui.frame();
    let face = |ui: &mut Harness| {
        state(ui, |d, _| {
            let id = d.blocks(d.layers()[0].id)[0].id;
            let BlockKind::Text { size, color, .. } = d.find_block(id).unwrap().1.kind else {
                panic!("no text box")
            };
            (
                d.text_face(id),
                size,
                d.colors().iter().any(|c| u32::from(c.0) == color),
            )
        })
    };
    let (made, size, custom) = face(&mut ui);
    assert_eq!(made.family.as_deref(), Some("Inter"));
    assert_eq!((size, made.bold, custom), (24.0, false, true));
    // A cached canvas drops its accessibility nodes until it is drawn again.
    let press = |ui: &mut Harness, id: &str| {
        ui.frame();
        ui.cx
            .update_window(ui.window, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })
            .unwrap();
        ui.click(id);
    };
    press(&mut ui, "text-bold");
    press(&mut ui, "text-larger");
    let (styled, size, _) = face(&mut ui);
    assert_eq!((styled.bold, size), (true, 26.0));
    ui.press("secondary-i");
    assert!(face(&mut ui).0.italic);
}

fn an_image_pasted_while_editing_a_page_hangs_at_the_caret_and_mixed_sizes_draw() {
    let mut ui = open();
    ui.cx
        .update_window(ui.window, |root, window, cx| {
            root.downcast::<Editor>()
                .unwrap()
                .update(cx, |e, cx| e.use_headless_page_ui(window, cx))
        })
        .unwrap();
    let page = state(&mut ui, |d, s| {
        let layer = d.add_layer();
        let page = Page::preset(Preset::A4);
        let kind = BlockKind::Page(page);
        let id = d.add_block(layer, [100., 50., 600., 700.], kind).unwrap();
        d.insert_node(id, 0, NodeData::plain(Kind::Para, "small big"))
            .unwrap();
        let (a, b) = (Pos { node: 0, at: 6 }, Pos { node: 0, at: 9 });
        d.set_marks(id, a, b, &MarkEdit::Size(Some(48)));
        s.set_editing(d, Some(id));
        id
    });
    ui.frame();
    // Into the text, so the keys go to the page.
    click_at(&mut ui, 200., 130.);
    ui.frame();
    ui.press("secondary-a");
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .unwrap();
    ui.click("U");
    ui.frame();
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .unwrap();
    ui.click("text-larger");
    let marks = state(&mut ui, |d, _| d.nodes(page)[0].marks.clone());
    assert!(marks.iter().all(|m| m.1.underline), "{marks:?}");
    assert!(
        marks.iter().all(|m| m.1.extra().size == Some(13)),
        "{marks:?}"
    );
    ui.cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
            ImageFormat::Png,
            png(),
        )))
    });
    ui.press("secondary-v");
    ui.frame();
    let (images, anchored) = state(&mut ui, |d, _| {
        let layer = d.layers()[0].id;
        let images: Vec<_> = d
            .blocks(layer)
            .iter()
            .filter(|b| matches!(b.kind, BlockKind::Image(_)))
            .map(|b| (b.id, b.rect))
            .collect();
        let anchored = images
            .first()
            .and_then(|i| d.anchored(&ElementHandle::Block(i.0)));
        (images, anchored)
    });
    assert_eq!(images.len(), 1);
    assert_eq!(anchored, Some((page, true)), "it takes room in the text");
}

fn a_picture_in_a_page_is_resized_from_its_handle_and_toolbar_controls_are_named() {
    use gpui::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent};
    let mut ui = open();
    ui.cx
        .update_window(ui.window, |root, window, cx| {
            root.downcast::<Editor>()
                .unwrap()
                .update(cx, |e, cx| e.use_headless_page_ui(window, cx))
        })
        .unwrap();
    let file = std::env::temp_dir().join(format!("myelin-figure-{}.png", std::process::id()));
    std::fs::write(&file, png()).unwrap();
    let src = file.to_string_lossy().into_owned();
    let page = state(&mut ui, |d, s| {
        let layer = d.add_layer();
        let kind = BlockKind::Page(Page::preset(Preset::A4));
        let id = d.add_block(layer, [100., 50., 600., 700.], kind).unwrap();
        let figure = Kind::Figure {
            src,
            alt: String::new(),
            width: None,
            aspect: Some(2.0),
            caption: String::new().into(),
        };
        d.insert_node(id, 0, NodeData::plain(figure, "")).unwrap();
        d.insert_node(id, 1, NodeData::plain(Kind::Para, "text"))
            .unwrap();
        s.set_editing(d, Some(id));
        id
    });
    // The picture loads off the frame.
    for _ in 0..3 {
        ui.advance(std::time::Duration::from_millis(100));
    }
    let refresh = |ui: &mut Harness| {
        ui.cx.run_until_parked();
        ui.cx
            .update_window(ui.window, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })
            .unwrap();
    };
    refresh(&mut ui);
    let handle = ui.get("figure-resize-0");
    assert_eq!(handle.label.as_deref(), Some("Resize image"));
    let from = handle.bounds.unwrap().center();
    let to = point(from.x - px(20.), from.y);
    let modifiers = Default::default();
    let events = [
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            modifiers,
            click_count: 1,
            first_mouse: false,
        }),
        PlatformInput::MouseMove(MouseMoveEvent {
            position: to,
            pressed_button: Some(MouseButton::Left),
            modifiers,
        }),
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: to,
            modifiers,
            click_count: 1,
        }),
    ];
    for event in events {
        ui.cx
            .update_window(ui.window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
        refresh(&mut ui);
    }
    std::fs::remove_file(&file).unwrap();
    let kind = state(&mut ui, |d, _| d.nodes(page)[0].kind.clone());
    let Kind::Figure { width, aspect, .. } = kind else {
        panic!("{kind:?}")
    };
    assert!(width.is_some_and(|w| w < 1.0), "{width:?}");
    assert_eq!(aspect, Some(2.0));
}

fn main() {
    run(&[
        (
            "a_typed_formula_size_commits_to_the_formula_it_was_opened_on",
            a_typed_formula_size_commits_to_the_formula_it_was_opened_on,
        ),
        (
            "a_picture_in_a_page_is_resized_from_its_handle_and_toolbar_controls_are_named",
            a_picture_in_a_page_is_resized_from_its_handle_and_toolbar_controls_are_named,
        ),
        (
            "the_text_tool_gives_a_box_the_stored_style_and_the_bar_restyles_it",
            the_text_tool_gives_a_box_the_stored_style_and_the_bar_restyles_it,
        ),
        (
            "an_image_pasted_while_editing_a_page_hangs_at_the_caret_and_mixed_sizes_draw",
            an_image_pasted_while_editing_a_page_hangs_at_the_caret_and_mixed_sizes_draw,
        ),
        (
            "pasting_and_dropping_add_images_at_their_points",
            pasting_and_dropping_add_images_at_their_points,
        ),
        (
            "a_dropped_audio_file_keeps_its_bytes_name_and_decoded_length",
            a_dropped_audio_file_keeps_its_bytes_name_and_decoded_length,
        ),
        (
            "the_insert_menu_offers_images",
            the_insert_menu_offers_images,
        ),
        (
            "keys_pick_tools_and_leave_typing_alone",
            keys_pick_tools_and_leave_typing_alone,
        ),
        (
            "rebound_keys_and_buttons_run_canvas_actions",
            rebound_keys_and_buttons_run_canvas_actions,
        ),
        (
            "a_left_drag_pans_while_space_is_held",
            a_left_drag_pans_while_space_is_held,
        ),
        (
            "a_double_click_on_empty_canvas_opens_the_insert_menu_there",
            a_double_click_on_empty_canvas_opens_the_insert_menu_there,
        ),
        (
            "pages_and_formulas_come_from_the_insert_menu",
            pages_and_formulas_come_from_the_insert_menu,
        ),
        (
            "a_double_click_or_the_button_crops",
            a_double_click_or_the_button_crops,
        ),
        (
            "a_flag_is_placed_typed_labelled_and_follows_its_definitions",
            a_flag_is_placed_typed_labelled_and_follows_its_definitions,
        ),
    ]);
}
