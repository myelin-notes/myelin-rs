//! Raise and lower from the selection bar, and pictures from a web address.
use std::io::Cursor;

use editor::{
    Editor, Fetched, ImageFetcher, MAX_URL_BYTES,
    session::{Phase, Session, Tool},
};
use futures::future::{BoxFuture, FutureExt as _};
use gpui::{AppContext as _, ClipboardItem, point, px};
use myelin_core::{
    block::BlockKind,
    doc::{Document, ElementHandle, LayerId, PaintRun},
    stroke::simplify,
};
use ui::testing::{Harness, run};

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image::RgbaImage::new(width, height)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

/// Stands in for the network: the address picks the answer.
fn fetch(url: String) -> BoxFuture<'static, Option<Fetched>> {
    async move {
        let (mime, body) = match url.rsplit('/').next().unwrap_or_default() {
            "page" => ("text/html", b"<p>".to_vec()),
            "paper" => ("application/pdf", b"%PDF".to_vec()),
            "broken" => ("image/png", b"not a png".to_vec()),
            "huge" => ("image/png", vec![0; MAX_URL_BYTES as usize + 1]),
            "bomb" => {
                // A valid header claiming 40,000 x 40,000.
                let mut out = png(1, 1);
                out[16..20].copy_from_slice(&40_000u32.to_be_bytes());
                out[20..24].copy_from_slice(&40_000u32.to_be_bytes());
                ("image/png", out)
            }
            "gone" => return None,
            _ => ("Image/PNG; q=1", png(100, 50)),
        };
        Some(Fetched {
            mime: mime.into(),
            body,
        })
    }
    .boxed()
}

fn open(fetcher: bool) -> Harness {
    let init: fn(&mut gpui::App) = if fetcher {
        |cx| {
            cx.set_global(ImageFetcher(fetch));
            editor::bind_text_input_keys(cx);
        }
    } else {
        editor::bind_text_input_keys
    };
    let mut ui = Harness::open(1000., 800., init, |window, cx| {
        cx.new(|cx| Editor::new(window, cx))
    });
    // As the app does at launch, so the canvas has the keyboard.
    ui.cx
        .update_window(ui.window, |root, window, cx| {
            let editor = root.downcast::<Editor>().unwrap();
            editor.update(cx, |e, cx| e.focus(window, cx));
        })
        .unwrap();
    ui.frame();
    ui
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

fn drag(s: &mut Session, d: &mut Document, from: [f32; 2], to: [f32; 2]) {
    s.set_tool(Tool::Select);
    s.pointer(d, 1, Phase::Started, from, 0.5, false);
    s.pointer(d, 1, Phase::Moved, to, 0.5, false);
    s.pointer(d, 1, Phase::Ended, to, 0.5, false);
}

fn order(d: &Document, layer: LayerId) -> Vec<PaintRun> {
    d.layers()
        .iter()
        .find(|l| l.id == layer)
        .unwrap()
        .paint_order()
}

/// A thick line of palette colour `color`.
fn line(d: &mut Document, layer: LayerId, from: [f32; 2], to: [f32; 2], color: u8) {
    let mut points: Vec<_> = (0..=20)
        .map(|i| {
            let t = i as f32 / 20.0;
            [0, 1].map(|a| from[a] + (to[a] - from[a]) * t)
        })
        .map(|[x, y]| [x, y, 12.0])
        .collect();
    d.add_stroke(layer, &simplify(&mut points, color));
}

/// Counts canvas paints; headless has no GPU, so this is what shows a redraw was asked for.
fn renders(ui: &mut Harness) -> u64 {
    ui.frame();
    ui.cx
        .update_window(ui.window, |root, _, cx| {
            root.downcast::<Editor>()
                .unwrap()
                .read(cx)
                .canvas_renders(cx)
        })
        .unwrap()
}

fn off(ui: &mut Harness, id: &str) -> bool {
    ui.get(id).disabled
}

fn raise_and_lower_redraw_and_undo_as_one_step() {
    let mut ui = open(false);
    let layer = state(&mut ui, |d, _| {
        let layer = d.add_layer();
        line(d, layer, [300., 400.], [500., 400.], 1);
        line(d, layer, [400., 300.], [400., 500.], 2);
        layer
    });
    state(&mut ui, |d, s| drag(s, d, [250., 350.], [320., 410.]));
    assert_eq!(ui.get("move-higher").label.as_deref(), Some("Move forward"));
    assert_eq!(ui.get("move-lower").label.as_deref(), Some("Move backward"));
    assert!(!off(&mut ui, "move-higher") && off(&mut ui, "move-lower"));
    let before = state(&mut ui, |d, _| order(d, layer));

    // `state` notifies the canvas itself, so renders are counted around the input alone.
    let drawn = renders(&mut ui);
    ui.click("move-higher");
    assert!(renders(&mut ui) > drawn);
    let raised = state(&mut ui, |d, _| order(d, layer));
    assert_ne!(raised, before);
    assert!(off(&mut ui, "move-higher") && !off(&mut ui, "move-lower"));

    let drawn = renders(&mut ui);
    ui.press("secondary-z");
    assert!(renders(&mut ui) > drawn);
    assert_eq!(state(&mut ui, |d, _| order(d, layer)), before);
    ui.press("secondary-shift-z");
    assert_eq!(state(&mut ui, |d, _| order(d, layer)), raised);
}

fn a_selection_across_layers_moves_together_and_locked_elements_stay() {
    let mut ui = open(false);
    let [a, b] = state(&mut ui, |d, _| {
        let layers = [d.add_layer(), d.add_layer()];
        for l in layers {
            line(d, l, [300., 400.], [500., 400.], 1);
            line(d, l, [700., 600.], [800., 600.], 2);
        }
        layers
    });
    // The marquee touches the first line of each layer only.
    state(&mut ui, |d, s| drag(s, d, [250., 350.], [320., 410.]));
    let both = |d: &Document| [order(d, a), order(d, b)];
    let before = state(&mut ui, |d, _| both(d));
    ui.click("move-higher");
    ui.frame();
    let after = state(&mut ui, |d, _| both(d));
    assert!(before[0] != after[0] && before[1] != after[1]);
    assert_eq!(state(&mut ui, |_, s| s.group().len()), 2);
    assert!(state(&mut ui, |d, _| d.canvas_undo(false)));
    assert_eq!(state(&mut ui, |d, _| both(d)), before);

    state(&mut ui, |d, s| {
        for layer in [a, b] {
            d.set_locked(&ElementHandle::Stroke { layer, index: 0 }, true);
        }
        s.reorder(d, true);
    });
    assert!(off(&mut ui, "move-higher") && off(&mut ui, "move-lower"));
    assert_eq!(state(&mut ui, |d, _| both(d)), before);

    state(&mut ui, |d, s| {
        for layer in [a, b] {
            d.set_locked(&ElementHandle::Stroke { layer, index: 0 }, false);
            d.set_layer_locked(layer, true);
        }
        s.reorder(d, true);
    });
    assert_eq!(state(&mut ui, |d, _| both(d)), before);
}

fn the_bar_wraps_instead_of_leaving_a_narrow_window() {
    let mut ui = Harness::open(300., 700., editor::bind_text_input_keys, |window, cx| {
        cx.new(|cx| Editor::new(window, cx))
    });
    state(&mut ui, |d, s| {
        let id = editor::blocks::image::insert(
            s,
            d,
            png(150, 100).into(),
            [150., 350.],
            [300., 700.],
        )
        .unwrap();
        s.selected = Some(ElementHandle::Block(id));
    });
    // The bar is placed from its measured size, a frame behind.
    ui.frame();
    ui.frame();
    let ids = ["anchor", "crop", "move-higher", "move-lower", "delete"];
    let placed = ids.map(|id| ui.get(id).bounds.unwrap());
    for b in placed {
        assert!(b.left() >= px(0.) && b.right() <= px(300.), "{placed:?}");
    }
    ui.frame();
    assert_eq!(placed, ids.map(|id| ui.get(id).bounds.unwrap()));
}

fn paste_address(ui: &mut Harness, url: &str) {
    let bounds = ui.get("embed-url").bounds.unwrap();
    ui.mouse_click(bounds.center());
    ui.frame();
    ui.cx
        .update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(url.into())));
    ui.press("secondary-a");
    ui.press("secondary-v");
}

fn open_composer(ui: &mut Harness) {
    ui.click("insert");
    ui.frame();
    ui.click("insert-embed");
    ui.frame();
}

fn source_urls(d: &Document) -> Vec<Option<String>> {
    d.layers()
        .iter()
        .flat_map(|l| d.blocks(l.id))
        .filter_map(|b| match &b.kind {
            BlockKind::Image(i) => Some(i.source_url.clone()),
            _ => None,
        })
        .collect()
}

fn a_picture_from_an_address_keeps_it_through_reload_and_replica() {
    let mut ui = open(true);
    open_composer(&mut ui);
    paste_address(&mut ui, "  HTTPS://Example.test:8/a b/cat.png \n");
    ui.click("embed-fetch");
    ui.frame();
    // Nothing is added until the preview is accepted.
    assert!(state(&mut ui, |d, _| source_urls(d)).is_empty());
    ui.click("embed-image");
    ui.frame();
    assert!(ui.find("embed-url").is_none());
    let url = "HTTPS://Example.test:8/a b/cat.png";
    let (bytes, urls) = state(&mut ui, |d, _| (d.encode(), source_urls(d)));
    assert_eq!(urls, [Some(url.to_owned())]);
    let loaded = Document::load(&bytes).unwrap();
    assert_eq!(source_urls(&loaded), urls);
    let mut replica = Document::new();
    replica.apply_snapshot(&bytes).unwrap();
    assert_eq!(source_urls(&replica), urls);
    assert!(state(&mut ui, |d, _| d.canvas_undo(false)));
    assert!(state(&mut ui, |d, _| source_urls(d)).is_empty());
}

fn a_refused_or_failed_address_changes_nothing() {
    let mut ui = open(true);
    let before = state(&mut ui, |d, _| d.encode());
    // The composer's key, as in Tauri.
    ui.press("m");
    ui.frame();
    for url in [
        "",
        "ftp://a.test/x",
        "file:///etc/passwd",
        "https://",
        "a.test",
    ] {
        paste_address(&mut ui, url);
        ui.press("enter");
        assert!(ui.find("embed-error").is_none(), "{url}");
        assert!(ui.find("embed-image").is_none(), "{url}");
    }
    const UNFETCHED: &str = "Couldn't fetch that link.";
    for (url, message) in [
        (
            "http://a.test/page",
            "That link does not point to an image or PDF.",
        ),
        (
            "http://a.test/paper",
            "application/pdf is not currently supported",
        ),
        ("http://a.test/broken", "Couldn't embed that file."),
        ("http://a.test/bomb", "Couldn't embed that file."),
        ("http://a.test/huge", UNFETCHED),
        ("http://a.test/gone", UNFETCHED),
        ("http://user:secret@a.test/cat", UNFETCHED),
    ] {
        paste_address(&mut ui, url);
        ui.press("enter");
        ui.frame();
        assert_eq!(
            ui.get("embed-error").label.as_deref(),
            Some(message),
            "{url}"
        );
        assert!(ui.find("embed-image").is_none(), "{url}");
    }
    // Editing the address clears the message.
    paste_address(&mut ui, "http://a.test/other");
    assert!(ui.find("embed-error").is_none());
    // A preview can be cleared, and closing drops it.
    ui.press("enter");
    ui.frame();
    ui.click("embed-clear");
    ui.frame();
    assert!(ui.find("embed-image").is_none());
    // A press on the canvas leaves the composer open.
    state(&mut ui, |_, s| s.set_tool(Tool::Select));
    ui.mouse_click(point(px(800.), px(600.)));
    ui.frame();
    ui.click("embed-close");
    ui.frame();
    assert!(ui.find("embed-url").is_none());
    assert_eq!(state(&mut ui, |d, _| d.encode()), before);
}

fn without_a_fetcher_the_composer_is_not_offered() {
    let mut ui = open(false);
    ui.click("insert");
    ui.frame();
    assert!(ui.find("insert-embed").is_none());
    ui.press("escape");
    ui.press("m");
    ui.frame();
    assert!(ui.find("embed-url").is_none());
}

fn main() {
    run(&[
        (
            "the_bar_wraps_instead_of_leaving_a_narrow_window",
            the_bar_wraps_instead_of_leaving_a_narrow_window,
        ),
        (
            "raise_and_lower_redraw_and_undo_as_one_step",
            raise_and_lower_redraw_and_undo_as_one_step,
        ),
        (
            "a_selection_across_layers_moves_together_and_locked_elements_stay",
            a_selection_across_layers_moves_together_and_locked_elements_stay,
        ),
        (
            "a_picture_from_an_address_keeps_it_through_reload_and_replica",
            a_picture_from_an_address_keeps_it_through_reload_and_replica,
        ),
        (
            "a_refused_or_failed_address_changes_nothing",
            a_refused_or_failed_address_changes_nothing,
        ),
        (
            "without_a_fetcher_the_composer_is_not_offered",
            without_a_fetcher_the_composer_is_not_offered,
        ),
    ]);
}
