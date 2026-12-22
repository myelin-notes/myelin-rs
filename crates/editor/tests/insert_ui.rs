use std::{io::Cursor, path::PathBuf};

use editor::{Editor, session::Session};
use gpui::{
    AppContext as _, ClipboardItem, ExternalPaths, FileDropEvent, Image, ImageFormat,
    PlatformInput, point, px,
};
use myelin_core::{block::BlockKind, doc::Document};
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

fn main() {
    run(&[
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
            "a_double_click_or_the_button_crops",
            a_double_click_or_the_button_crops,
        ),
        (
            "a_flag_is_placed_typed_labelled_and_follows_its_definitions",
            a_flag_is_placed_typed_labelled_and_follows_its_definitions,
        ),
    ]);
}
