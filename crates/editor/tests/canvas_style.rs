use std::path::PathBuf;

use editor::{CanvasAppearance, CanvasImage, CanvasPattern, DeviceCanvasStyle, Editor};
use gpui::{AppContext as _, Entity};
use myelin_core::{
    block::{BlockId, BlockKind, Layout, LineSpacing, Page},
    doc::{CanvasColorMode, CanvasStyle, CanvasStyleEdit, Document},
    node::{Kind, NodeData},
};
use ui::testing::{Harness, run};

// The entity comes first so it is released before the app checks for leaks.
struct Ui {
    editor: Entity<Editor>,
    h: Harness,
}

fn open() -> Ui {
    let setup = |cx: &mut gpui::App| {
        editor::bind_text_input_keys(cx);
        cx.set_reduce_motion(true);
    };
    let mut slot = None;
    let h = Harness::open(1440., 900., setup, |window, cx| {
        let editor = cx.new(|cx| Editor::new(window, cx));
        slot = Some(editor.clone());
        editor
    });
    Ui {
        h,
        editor: slot.expect("editor"),
    }
}

impl Ui {
    /// The canvas is a cached view, so a change behind its back needs a full redraw.
    fn redraw(&mut self) {
        self.h.cx.run_until_parked();
        self.h
            .cx
            .update_window(self.h.window, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            })
            .expect("window");
    }

    fn click(&mut self, id: &str) {
        self.h.click(id);
        self.redraw();
    }

    fn edit<R>(
        &mut self,
        f: impl FnOnce(&mut Document, &mut editor::session::Session) -> R,
    ) -> R {
        let editor = self.editor.clone();
        let r = self
            .h
            .cx
            .update(|cx| editor.update(cx, |e, cx| e.edit_canvas(cx, f)));
        self.redraw();
        r
    }

    fn style(&mut self) -> CanvasStyle {
        self.edit(|doc, _| doc.canvas_style())
    }

    /// What a fresh load of the saved canvas holds.
    fn saved(&mut self) -> CanvasStyle {
        let bytes = self.edit(|doc, _| doc.encode());
        Document::load(&bytes).expect("reload").canvas_style()
    }

    fn appearance(&mut self) -> CanvasAppearance {
        let editor = self.editor.clone();
        self.h.cx.update(|cx| editor.read(cx).canvas_appearance(cx))
    }

    fn device(&mut self, style: DeviceCanvasStyle) {
        self.h.cx.update(|cx| cx.set_global(style));
        self.redraw();
    }

    fn type_hex(&mut self, hex: &str) {
        self.h.advance(std::time::Duration::from_millis(16));
        self.h.press("cmd-a");
        for c in hex.chars() {
            self.h.press(&c.to_string());
        }
        self.redraw();
    }
}

fn own(edit: impl FnOnce(&mut CanvasStyle)) -> CanvasStyle {
    let mut style = CanvasStyle::default();
    edit(&mut style);
    style
}

fn png_file(name: &str, w: u32, h: u32) -> PathBuf {
    let path = std::env::temp_dir().join(format!("myelin-style-{}-{name}", std::process::id()));
    image::RgbaImage::from_pixel(w, h, image::Rgba([9, 8, 7, 255]))
        .save_with_format(&path, image::ImageFormat::Png)
        .expect("png");
    path
}

fn each_field_is_authored_alone_survives_reload_and_returns_to_inherited() {
    let mut ui = open();
    assert_eq!(
        ui.appearance().pattern,
        CanvasPattern::Dots,
        "Tauri's default"
    );
    ui.device(DeviceCanvasStyle {
        pattern: Some(CanvasPattern::Lines),
        background_mode: Some(CanvasColorMode::Custom),
        background: Some("#112233".into()),
        ..Default::default()
    });
    let inherited = ui.appearance();
    assert_eq!(
        (inherited.pattern, inherited.background),
        (CanvasPattern::Lines, Some([0x11, 0x22, 0x33]))
    );
    ui.click("canvas-style");
    assert!(ui.h.find("canvas-style-reset").is_none());

    ui.click("canvas-style-pattern-grid");
    let grid = own(|s| s.pattern = Some(CanvasPattern::Grid));
    assert_eq!((ui.style(), ui.saved()), (grid.clone(), grid));
    assert_eq!(ui.appearance().pattern, CanvasPattern::Grid);

    ui.click("canvas-style-background-custom");
    ui.type_hex("445566");
    ui.click("canvas-style-picker-confirm");
    ui.click("canvas-style-pattern-color-custom");
    ui.type_hex("778899");
    ui.click("canvas-style-picker-confirm");
    let all = own(|s| {
        s.pattern = Some(CanvasPattern::Grid);
        s.background_mode = Some(CanvasColorMode::Custom);
        s.background = Some("#445566".into());
        s.pattern_mode = Some(CanvasColorMode::Custom);
        s.pattern_color = Some("#778899".into());
    });
    assert_eq!((ui.style(), ui.saved()), (all.clone(), all.clone()));
    let drawn = ui.appearance();
    assert_eq!(
        (drawn.background, drawn.pattern_color),
        (Some([0x44, 0x55, 0x66]), Some([0x77, 0x88, 0x99]))
    );

    // The theme hides the custom colour without forgetting it.
    ui.click("canvas-style-background-theme");
    assert_eq!(ui.appearance().background, None);
    assert_eq!(ui.saved().background.as_deref(), Some("#445566"));
    ui.click("canvas-style-background-custom");
    ui.click("canvas-style-picker-cancel");
    assert_eq!(ui.style(), all);

    ui.click("canvas-style-pattern-blank");
    ui.click("canvas-style-reset");
    assert_eq!(ui.saved(), CanvasStyle::default());
    assert_eq!(ui.appearance(), inherited);
}

fn the_image_is_scaled_stored_as_a_blob_suppressed_or_inherited() {
    let mut ui = open();
    ui.click("canvas-style");
    // No image anywhere: picking the pattern asks for one, and cancelling writes nothing.
    ui.click("canvas-style-pattern-image");
    ui.h.choose_paths(vec![]);
    ui.redraw();
    assert_eq!(ui.style(), CanvasStyle::default());

    ui.click("canvas-style-pattern-image");
    ui.h.choose_paths(vec![png_file("big.png", 1000, 501)]);
    ui.redraw();
    let style = ui.saved();
    assert_eq!(style.pattern, Some(CanvasPattern::Image));
    let tile = style.tile.clone().flatten().expect("tile");
    assert_eq!(tile.world_size, [256.0, 128.5]);
    let bytes = ui.edit(|doc, _| doc.blobs.get(&tile.blob)).expect("blob");
    assert_eq!(
        image::guess_format(&bytes).unwrap(),
        image::ImageFormat::Png
    );
    let stored = image::load_from_memory(&bytes).unwrap();
    assert_eq!((stored.width(), stored.height()), (512, 257));
    assert_eq!(ui.appearance().tile.expect("drawn").blob, tile.blob);

    let device = CanvasImage::import(&std::fs::read(png_file("small.png", 4, 2)).unwrap())
        .expect("image");
    assert_eq!(
        device.world_size(),
        [2.0, 1.0],
        "small images are not enlarged"
    );
    ui.device(DeviceCanvasStyle {
        image: Some(device),
        ..Default::default()
    });
    assert_eq!(ui.appearance().tile.expect("own").blob, tile.blob);
    // A converted canvas can hide the device's image; picking the pattern then asks for one.
    ui.edit(|doc, _| doc.edit_canvas_style(CanvasStyleEdit::Tile(Some(None))));
    assert_eq!(ui.saved().tile, Some(None));
    assert_eq!(ui.appearance().tile, None);
    let hidden = ui.style();
    ui.click("canvas-style-pattern-image");
    ui.h.choose_paths(vec![]);
    ui.redraw();
    assert_eq!(ui.style(), hidden);
    ui.edit(|doc, _| doc.edit_canvas_style(CanvasStyleEdit::Tile(None)));
    assert_eq!(ui.saved().tile, None);
    assert_eq!(ui.appearance().tile.expect("device").world_size, [2.0, 1.0]);

    let junk = std::env::temp_dir().join(format!("myelin-style-{}-junk", std::process::id()));
    std::fs::write(&junk, b"not an image").unwrap();
    let before = ui.style();
    ui.click("canvas-style-image-choose");
    ui.h.choose_paths(vec![junk]);
    ui.redraw();
    assert_eq!(ui.style(), before);
    ui.h.cx.update(|cx| cx.set_global(editor::Gate(|_| false)));
    ui.click("canvas-style-image-choose");
    assert_eq!(
        ui.h.get("canvas-style-notice").label.as_deref(),
        Some("Your own canvas background")
    );
    assert_eq!(ui.style(), before);
}

fn a_peer_editing_another_field_keeps_both() {
    let mut ui = open();
    let bytes = ui.edit(|doc, _| doc.encode());
    let mut peer = Document::load(&bytes).expect("peer");
    ui.click("canvas-style");
    // The first edit on each side happens before either has seen the other.
    ui.click("canvas-style-background-custom");
    ui.type_hex("010203");
    peer.edit_canvas_style(CanvasStyleEdit::Pattern(Some(CanvasPattern::Blank)));
    let theirs = peer.encode();
    ui.edit(|doc, _| doc.apply_snapshot(&theirs).expect("merge"));
    ui.click("canvas-style-picker-confirm");
    let ours = ui.edit(|doc, _| doc.encode());
    peer.apply_snapshot(&ours).expect("merge");
    let both = own(|s| {
        s.pattern = Some(CanvasPattern::Blank);
        s.background_mode = Some(CanvasColorMode::Custom);
        s.background = Some("#010203".into());
    });
    assert_eq!(
        (ui.style(), peer.canvas_style()),
        (both.clone(), both.clone())
    );
    assert_eq!(ui.appearance().pattern, CanvasPattern::Blank);
    assert_eq!(ui.h.get("canvas-style-pattern-blank").selected, Some(true));
}

fn undo_leaves_canvas_style_alone() {
    let mut ui = open();
    ui.click("canvas-style");
    ui.click("canvas-style-pattern-grid");
    ui.edit(|doc, _| {
        let mut peer = Document::load(&doc.encode()).expect("peer");
        peer.edit_canvas_style(CanvasStyleEdit::Background(Some("#000000".into())));
        doc.apply_snapshot(&peer.encode()).expect("merge");
    });
    ui.edit(|doc, _| assert!(!doc.canvas_undo(false)));
    let expected = own(|s| {
        s.pattern = Some(CanvasPattern::Grid);
        s.background = Some("#000000".into());
    });
    assert_eq!(ui.saved(), expected);
}

fn the_panel_closes_on_any_outside_press_and_returns_keyboard_focus() {
    let mut ui = open();
    let center = |ui: &mut Ui, id: &str| ui.h.get(id).bounds.expect("bounds").center();
    let shown = |ui: &mut Ui| ui.h.find("canvas-style-panel").is_some();
    let trigger = center(&mut ui, "canvas-style");
    ui.h.mouse_click(trigger);
    assert!(shown(&mut ui));
    // The button's own press must not close and reopen it.
    ui.h.mouse_click(trigger);
    assert!(!shown(&mut ui));

    ui.h.mouse_click(trigger);
    let blank = center(&mut ui, "canvas-style-pattern-blank");
    ui.h.mouse_click(blank);
    assert_eq!(
        center(&mut ui, "canvas-style-pattern-blank"),
        blank,
        "a pattern with fewer settings leaves the swatches in place"
    );
    ui.click("canvas-style-background-custom");
    let apply = center(&mut ui, "canvas-style-picker-confirm");
    ui.h.mouse_click(apply);
    assert!(shown(&mut ui), "the dialog is part of the panel");
    let rail = center(&mut ui, "layers-toggle");
    ui.h.mouse_click(rail);
    assert!(!shown(&mut ui));

    let layers = |ui: &mut Ui| ui.h.find("add-layer").is_some();
    assert!(layers(&mut ui));
    ui.h.focus("canvas-style");
    ui.h.press("enter");
    assert_eq!((layers(&mut ui), shown(&mut ui)), (false, true));
    ui.h.focus("layers-toggle");
    ui.h.press("enter");
    assert_eq!((layers(&mut ui), shown(&mut ui)), (true, false));
    ui.h.press("escape");

    ui.h.focus("canvas-style");
    ui.h.press("enter");
    let focused = |ui: &mut Ui| ui.h.focused();
    assert_eq!(
        focused(&mut ui).as_deref(),
        Some("canvas-style-pattern-blank")
    );
    ui.h.focus("canvas-style-background-custom");
    ui.h.press("left");
    assert_eq!(
        focused(&mut ui).as_deref(),
        Some("canvas-style-background-theme"),
        "choosing the theme color keeps focus in the panel"
    );
    ui.h.press("escape");
    assert!(!shown(&mut ui));
    assert_eq!(focused(&mut ui).as_deref(), Some("canvas-style"));
}

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 0.01, "{a} != {b}");
}

fn page(layout: Layout) -> (Ui, BlockId) {
    let mut ui = open();
    let editor = ui.editor.clone();
    ui.h.cx
        .update_window(ui.h.window, |_, window, cx| {
            editor.update(cx, |e, cx| e.use_headless_page_ui(window, cx))
        })
        .expect("window");
    let id = ui.edit(|doc, _| {
        let layer = doc.add_layer();
        let mut page = Page::custom();
        page.layout = layout;
        let id = doc
            .add_block(layer, [80.0, 80.0, 600.0, 500.0], BlockKind::Page(page))
            .expect("page");
        for (i, (kind, text)) in [
            (Kind::Para, "one"),
            (Kind::Heading(1), "two"),
            (
                Kind::Code {
                    lang: String::new(),
                    id: None,
                },
                "code",
            ),
            (Kind::Quote { callout: None }, "three"),
        ]
        .into_iter()
        .enumerate()
        {
            doc.insert_node(id, i, NodeData::plain(kind, text))
                .expect("node");
        }
        id
    });
    ui.redraw();
    (ui, id)
}

impl Ui {
    fn spacing(&mut self, page: BlockId) -> (LineSpacing, Vec<Option<LineSpacing>>) {
        let bytes = self.edit(|doc, _| doc.encode());
        let doc = Document::load(&bytes).expect("reload");
        let Some((_, b)) = doc.find_block(page) else {
            panic!("page")
        };
        let BlockKind::Page(p) = &b.kind else {
            panic!("page")
        };
        (
            p.line_spacing,
            doc.nodes(page).iter().map(|n| n.line_spacing()).collect(),
        )
    }

    /// Line heights as laid out for drawing.
    fn heights(&mut self, page: BlockId) -> Vec<f32> {
        self.redraw();
        self.edit(|doc, session| {
            session.flow.slots(doc);
            let laid = session.flow.laid_of(doc, page).expect("laid");
            laid.paras.iter().map(|p| p.line_h).collect()
        })
    }
}

fn page_setup_sets_the_frame_spacing_in_both_layouts() {
    for layout in [Layout::Vertical, Layout::Continuous] {
        let (mut ui, id) = page(layout);
        let normal = ui.heights(id);
        ui.click(&format!("page-menu-{id}"));
        ui.click("menu-3");
        assert_eq!(
            ui.h.get("setup-spacing-normal").selected,
            Some(true),
            "{layout:?}"
        );
        assert_eq!(
            ui.h.find("setup-numbers").is_some(),
            layout == Layout::Vertical
        );
        ui.click("setup-spacing-double");
        ui.click("setup-done");
        assert_eq!(ui.spacing(id), (LineSpacing::Double, vec![None; 4]));
        let double = ui.heights(id);
        close(double[0], normal[0] * 32.0 / 22.0);
        close(double[1], normal[1] * 52.0 / 38.0);
        assert_eq!(double[2], normal[2], "code keeps its own line height");
    }
}

fn the_selection_toolbar_overrides_blocks_and_returns_them_to_the_frame() {
    let (mut ui, id) = page(Layout::Vertical);
    let normal = ui.heights(id);
    ui.edit(|doc, session| session.set_editing(doc, Some(id)));
    ui.redraw();
    ui.h.press("cmd-a");
    ui.redraw();
    ui.click("page-spacing");
    assert_eq!(ui.h.get("page-spacing-normal").selected, Some(true));
    // A real press, so the toolbar is shown to keep the page's selection.
    let at =
        ui.h.get("page-spacing-relaxed")
            .bounds
            .expect("bounds")
            .center();
    ui.h.mouse_click(at);
    ui.redraw();
    let relaxed = Some(LineSpacing::Relaxed);
    assert_eq!(
        ui.spacing(id),
        (LineSpacing::Normal, vec![relaxed, relaxed, None, relaxed])
    );
    close(ui.heights(id)[0], normal[0] * 26.0 / 22.0);

    ui.click("page-spacing");
    assert_eq!(ui.h.get("page-spacing-relaxed").selected, Some(true));
    ui.click("page-spacing-normal");
    assert_eq!(ui.spacing(id), (LineSpacing::Normal, vec![None; 4]));
    assert_eq!(ui.heights(id), normal);
    // One undo step per pick, however many blocks it changed.
    ui.h.press("cmd-z");
    ui.redraw();
    assert_eq!(ui.spacing(id).1, vec![relaxed, relaxed, None, relaxed]);

    // A peer's override on one block while this frame's spacing changes: both stay.
    let bytes = ui.edit(|doc, _| doc.encode());
    let mut peer = Document::load(&bytes).expect("peer");
    peer.set_node_line_spacing(id, 0, Some(LineSpacing::Compact))
        .expect("peer edit");
    let theirs = peer.encode();
    ui.edit(|doc, _| doc.apply_snapshot(&theirs).expect("merge"));
    assert_eq!(ui.spacing(id).1[0], Some(LineSpacing::Compact));
    close(ui.heights(id)[0], normal[0] * 16.0 / 22.0);

    // Enter at the end of an overridden block carries the override to the new one.
    ui.h.press("cmd-down");
    ui.h.press("enter");
    ui.redraw();
    assert_eq!(ui.spacing(id).1.last(), Some(&relaxed));
    assert_eq!(ui.spacing(id).1.len(), 5);
}

fn main() {
    run(&[
        (
            "each_field_is_authored_alone_survives_reload_and_returns_to_inherited",
            each_field_is_authored_alone_survives_reload_and_returns_to_inherited,
        ),
        (
            "the_image_is_scaled_stored_as_a_blob_suppressed_or_inherited",
            the_image_is_scaled_stored_as_a_blob_suppressed_or_inherited,
        ),
        (
            "a_peer_editing_another_field_keeps_both",
            a_peer_editing_another_field_keeps_both,
        ),
        (
            "undo_leaves_canvas_style_alone",
            undo_leaves_canvas_style_alone,
        ),
        (
            "the_panel_closes_on_any_outside_press_and_returns_keyboard_focus",
            the_panel_closes_on_any_outside_press_and_returns_keyboard_focus,
        ),
        (
            "page_setup_sets_the_frame_spacing_in_both_layouts",
            page_setup_sets_the_frame_spacing_in_both_layouts,
        ),
        (
            "the_selection_toolbar_overrides_blocks_and_returns_them_to_the_frame",
            the_selection_toolbar_overrides_blocks_and_returns_them_to_the_frame,
        ),
    ]);
}
