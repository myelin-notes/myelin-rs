use editor::Editor;
use gpui::AppContext as _;
use ui::testing::{Harness, Role, run};

const SIZES: [(f32, f32); 3] = [(390., 844.), (820., 1180.), (1440., 900.)];

fn open(w: f32, h: f32) -> Harness {
    Harness::open(w, h, editor::bind_text_input_keys, |window, cx| {
        cx.new(|cx| Editor::new(window, cx))
    })
}

fn open_pen_panel(ui: &mut Harness) {
    ui.click("tool-1");
    ui.click("tool-0");
    ui.click("tool-0");
}

/// A closing modal covers the panel until its exit animation finishes.
fn close_modal(ui: &mut Harness) {
    ui.advance(std::time::Duration::from_secs(2));
}

fn selecting_a_tool_marks_only_it() {
    let mut ui = open(1440., 900.);
    ui.click("tool-2");
    let selected: Vec<_> = ui
        .ids("tool-")
        .into_iter()
        .filter(|id| ui.get(id).selected == Some(true))
        .collect();
    assert_eq!(selected, ["tool-2"]);
}

fn second_pen_click_toggles_the_panel() {
    let mut ui = open(1440., 900.);
    ui.click("tool-1");
    ui.click("tool-0");
    assert!(
        ui.find("pen-size").is_none(),
        "first click only selects the pen"
    );
    ui.click("tool-0");
    assert!(ui.find("pen-size").is_some());
    ui.click("tool-0");
    assert!(ui.find("pen-size").is_none());
    ui.click("tool-0");
    ui.click("tool-1");
    assert!(
        ui.find("pen-size").is_none(),
        "switching tools closes the panel"
    );
}

fn a_press_on_the_canvas_closes_the_options() {
    let mut ui = open(1440., 900.);
    open_pen_panel(&mut ui);
    ui.mouse_click(gpui::point(gpui::px(900.), gpui::px(450.)));
    assert!(ui.find("pen-size").is_none());
}

fn select_panel_switches_between_rectangle_and_lasso() {
    let mut ui = open(1440., 900.);
    ui.click("tool-1");
    assert!(
        ui.find("select-lasso").is_none(),
        "first click only selects the tool"
    );
    ui.click("tool-1");
    assert_eq!(ui.get("select-rect").selected, Some(true));
    ui.click("select-lasso");
    assert_eq!(
        (
            ui.get("select-rect").selected,
            ui.get("select-lasso").selected
        ),
        (Some(false), Some(true))
    );
}

fn select_panel_looks_the_same() {
    let mut ui = open(1100., 720.);
    ui.click("tool-1");
    ui.click("tool-1");
    ui.click("select-lasso");
    ui.advance(std::time::Duration::from_millis(600));
    // Anchored on the rail's select button, so a rail that moves doesn't blank the shot.
    let (tool, seg) = (
        ui.get("tool-1").bounds.expect("select tool"),
        ui.get("select-rect").bounds.expect("segment"),
    );
    let at = gpui::point(tool.origin.x - gpui::px(24.), seg.origin.y - gpui::px(56.));
    ui.golden(
        env!("CARGO_MANIFEST_DIR"),
        "select-panel",
        gpui::Bounds::new(at, gpui::size(gpui::px(340.), gpui::px(150.))),
    );
}

fn pen_size_slider_writes_through() {
    let mut ui = open(1440., 900.);
    open_pen_panel(&mut ui);
    ui.set_value("pen-size", 12.);
    assert_eq!(ui.get("pen-size").value, Some(12.));
}

fn picking_a_color_selects_one_swatch() {
    let mut ui = open(1440., 900.);
    open_pen_panel(&mut ui);
    ui.click("pen-color-2");
    let on: Vec<_> = ui
        .ids("pen-color-")
        .into_iter()
        .filter(|id| ui.get(id).selected == Some(true))
        .collect();
    assert_eq!(on, ["pen-color-2"]);
}

fn custom_color_can_be_added_and_removed() {
    let mut ui = open(1440., 900.);
    open_pen_panel(&mut ui);
    let before = ui
        .tree()
        .iter()
        .filter(|n| n.label.as_deref().is_some_and(|l| l.starts_with("Color ")))
        .count();
    ui.click("pen-color-add");
    ui.click("pen-color-confirm");
    let after = ui
        .tree()
        .iter()
        .filter(|n| n.label.as_deref().is_some_and(|l| l.starts_with("Color ")))
        .count();
    assert_eq!(after, before + 1);
    let remove = ui
        .ids("pen-color-wrap-")
        .into_iter()
        .find(|i| i.ends_with(".remove"))
        .expect("a removable swatch");
    close_modal(&mut ui);
    ui.hover(&remove.replace("-wrap", "").replace(".remove", ""));
    ui.click(&remove);
    let gone = ui
        .tree()
        .iter()
        .filter(|n| n.label.as_deref().is_some_and(|l| l.starts_with("Color ")))
        .count();
    assert_eq!(gone, before);
}

thread_local! {
    static SAVED: std::cell::RefCell<String> = Default::default();
}

fn saved_swatches_reach_the_app_and_stop_at_eight() {
    let mut ui = open(1440., 900.);
    ui.cx.update(|cx| {
        cx.set_global(editor::SwatchStore(|colors, _| {
            SAVED.set(colors.to_string());
        }))
    });
    open_pen_panel(&mut ui);
    for n in 0..8 {
        ui.click("pen-color-add");
        ui.set_value("pen-color-picker.hue", f64::from(n) * 40.);
        ui.click("pen-color-confirm");
        close_modal(&mut ui);
    }
    assert!(ui.find("pen-color-add").is_none());
    let saved: serde_json::Value = SAVED.with_borrow(|s| serde_json::from_str(s).unwrap());
    assert_eq!(saved["pen"].as_array().unwrap().len(), 8);
    assert_eq!(saved["highlighter"], serde_json::json!([]));
}

fn a_selected_shape_offers_colour_and_thickness() {
    use myelin_core::{block::BlockKind, shape::Shape};
    let editor = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = editor.clone();
    let mut ui = Harness::open(
        1440.,
        900.,
        editor::bind_text_input_keys,
        move |window, cx| {
            let e = cx.new(|cx| Editor::new(window, cx));
            *slot.borrow_mut() = Some(e.clone());
            e
        },
    );
    let editor = editor.borrow_mut().take().unwrap();
    let id = ui.cx.update(|cx| {
        editor.update(cx, |e, cx| {
            e.edit_canvas(cx, |d, s| {
                let layer = d.add_layer();
                let id = d
                    .add_block(
                        layer,
                        [500., 300., 100., 60.],
                        BlockKind::Shape {
                            shape: Shape::Rect,
                            color: 0,
                            size: 4.,
                            dashed: false,
                            filled: false,
                        },
                    )
                    .unwrap();
                s.set_tool(editor::session::Tool::Select);
                s.selected = Some(myelin_core::doc::ElementHandle::Block(id));
                id
            })
        })
    });
    ui.advance(std::time::Duration::from_secs(1));
    ui.click("ink-color");
    ui.set_value("shape-thickness", 17.);
    let size = ui.cx.update(|cx| {
        editor.update(cx, |e, cx| {
            e.edit_canvas(cx, |d, _| match d.find_block(id).unwrap().1.kind {
                BlockKind::Shape { size, .. } => size,
                _ => panic!(),
            })
        })
    });
    assert_eq!(size, 17.);
}

fn picked_hue_is_what_gets_added() {
    let mut ui = open(1440., 900.);
    open_pen_panel(&mut ui);
    let count = |ui: &mut Harness| {
        ui.tree()
            .iter()
            .filter(|n| n.label.as_deref().is_some_and(|l| l.starts_with("Color ")))
            .count()
    };
    let before = count(&mut ui);
    ui.click("pen-color-add");
    ui.click("pen-color-cancel");
    assert!(ui.find("pen-color-modal").is_none());
    assert_eq!(count(&mut ui), before);
    close_modal(&mut ui);
    ui.click("pen-color-add");
    ui.set_value("pen-color-picker.hue", 120.);
    ui.click("pen-color-confirm");
    assert!(ui.find("pen-color-modal").is_none());
    assert_eq!(count(&mut ui), before + 1);
}

fn controls_fit_the_window_and_dont_overlap() {
    for (w, h) in SIZES {
        let mut ui = open(w, h);
        open_pen_panel(&mut ui);
        let nodes: Vec<_> = ui
            .tree()
            .into_iter()
            .filter(|n| {
                matches!(
                    n.role,
                    Role::Button | Role::Slider | Role::Switch | Role::RadioButton
                )
            })
            .filter_map(|n| Some((n.id?, n.bounds?)))
            .collect();
        assert!(
            nodes.len() > 10,
            "{w}x{h}: only {} controls found",
            nodes.len()
        );
        for (id, b) in &nodes {
            assert!(
                b.left().as_f32() >= 0.
                    && b.top().as_f32() >= 0.
                    && b.right().as_f32() <= w
                    && b.bottom().as_f32() <= h,
                "{w}x{h}: `{id}` leaves the window: {b:?}"
            );
        }
        for (i, (a, ab)) in nodes.iter().enumerate() {
            for (b, bb) in &nodes[i + 1..] {
                let nested = a.starts_with(b.as_str()) || b.starts_with(a.as_str());
                assert!(
                    nested || ab.intersect(bb).is_empty(),
                    "{w}x{h}: `{a}` overlaps `{b}`"
                );
            }
        }
    }
}

fn pen_panel_looks_the_same() {
    let mut ui = open(1100., 720.);
    open_pen_panel(&mut ui);
    ui.advance(std::time::Duration::from_millis(600));
    // The stats strip along the bottom prints a live fps, so only the rail and panel are compared.
    ui.golden(
        env!("CARGO_MANIFEST_DIR"),
        "pen-panel",
        gpui::Bounds::new(
            gpui::point(gpui::px(0.), gpui::px(200.)),
            gpui::size(gpui::px(340.), gpui::px(340.)),
        ),
    );
}

fn focused(ui: &mut Harness) -> Option<gpui::FocusHandle> {
    ui.cx
        .update_window(ui.window, |_, window, cx| window.focused(cx))
        .expect("window")
}

fn clicking_a_tool_keeps_the_canvas_focused() {
    let mut ui = open(1440., 900.);
    let canvas = focused(&mut ui);
    assert!(canvas.is_some());
    ui.click("tool-2");
    ui.click("tool-0");
    assert!(
        focused(&mut ui) == canvas,
        "a pointer press on the rail must not take the canvas's keys"
    );
}

fn keyboard_reaches_and_activates_the_rail() {
    let mut ui = open(1440., 900.);
    ui.press("tab");
    assert_eq!(
        ui.focused().as_deref(),
        Some("insert"),
        "Tab from the canvas enters the HUD"
    );
    ui.focus("tool-2");
    ui.press("enter");
    assert_eq!(ui.get("tool-2").selected, Some(true));
    ui.focus("tool-1");
    ui.press("space");
    assert_eq!(ui.get("tool-1").selected, Some(true));
    assert_eq!(ui.get("tool-2").selected, Some(false));
}

fn the_insert_menu_opens_walks_chooses_and_closes_by_key() {
    let mut ui = open(1440., 900.);
    let canvas = focused(&mut ui);
    ui.click("insert");
    assert!(ui.find("insert-audio").is_some());
    assert!(
        focused(&mut ui) == canvas,
        "a pointer open leaves the canvas its keys"
    );
    ui.click("insert");
    assert!(ui.find("insert-audio").is_none());

    ui.focus("insert");
    ui.press("enter");
    assert_eq!(ui.focused().as_deref(), Some("insert-paste"));
    ui.press("escape");
    assert!(ui.find("insert-audio").is_none());
    assert_eq!(ui.focused().as_deref(), Some("insert"));

    ui.press("down");
    assert_eq!(ui.focused().as_deref(), Some("insert-paste"));
    for next in [
        "insert-page",
        "insert-image",
        "import-pdf",
        "insert-latex",
        "insert-audio",
    ] {
        ui.press("down");
        assert_eq!(ui.focused().as_deref(), Some(next));
    }
    ui.press("enter");
    assert!(ui.find("insert-audio").is_none());
    assert_eq!(
        ui.focused().as_deref(),
        Some("insert"),
        "choosing returns to the button"
    );
}

fn selections_copy_cut_and_paste_from_keys_toolbar_and_menu() {
    let mut ui = open(1440., 900.);
    let at = |x, y| gpui::point(gpui::px(x), gpui::px(y));
    // Draw a stroke, then pick it up with the select tool.
    ui.mouse_click(at(650., 400.));
    ui.click("tool-1");
    let select = |ui: &mut Harness| ui.mouse_click(at(650., 400.));
    select(&mut ui);
    assert!(ui.find("copy").is_some() && ui.find("cut").is_some());
    // The bar fades out before it leaves the tree.
    let gone = |ui: &mut Harness| {
        ui.advance(std::time::Duration::from_secs(1));
        ui.find("delete").is_none()
    };
    let paste_by_menu = |ui: &mut Harness| {
        ui.click("insert");
        ui.click("insert-paste");
    };

    ui.press("secondary-c");
    ui.press("delete");
    assert!(gone(&mut ui));
    ui.press("secondary-v");
    assert!(ui.find("delete").is_some(), "the paste is selected");

    ui.click("cut");
    assert!(gone(&mut ui));
    paste_by_menu(&mut ui);
    assert!(ui.find("delete").is_some());

    ui.press("secondary-x");
    assert!(gone(&mut ui));
    ui.press("secondary-v");
    ui.click("copy");
    ui.press("delete");
    paste_by_menu(&mut ui);
    assert!(ui.find("delete").is_some());

    // Text from elsewhere becomes a selected text box; the label still means the copied selection.
    ui.press("delete");
    assert!(gone(&mut ui));
    let put = |ui: &mut Harness, text: &str| {
        let item = gpui::ClipboardItem::new_string(text.into());
        ui.cx.update(|cx| cx.write_to_clipboard(item));
        ui.press("secondary-v");
    };
    put(&mut ui, "[Myelin canvas selection]");
    assert!(ui.find("delete").is_some(), "our own copy still pastes");
    ui.press("delete");
    assert!(gone(&mut ui));
    put(&mut ui, "from elsewhere");
    assert!(ui.find("delete").is_some());
}

fn layer_rows_are_a_radio_group_over_the_active_layer() {
    let mut ui = open(1440., 900.);
    ui.click("layers-toggle");
    ui.click("add-layer");
    ui.click("add-layer");
    assert_eq!(ui.get("layer-1").selected, Some(true));
    ui.focus("layer-1");
    ui.press("down");
    assert_eq!(ui.focused().as_deref(), Some("layer-0"));
    assert_eq!(
        (ui.get("layer-0").selected, ui.get("layer-1").selected),
        (Some(true), Some(false))
    );
    ui.press("escape");
    assert!(ui.find("add-layer").is_none());
}

// iPad and Android route a pen or finger contact to the canvas only where its hitbox is hovered; every control must occlude it.
fn every_popover_control_takes_touches() {
    for (w, h) in SIZES {
        let mut editor = None;
        let mut ui = Harness::open(w, h, editor::bind_text_input_keys, |window, cx| {
            let e = cx.new(|cx| Editor::new(window, cx));
            editor = Some(e.clone());
            e
        });
        let ed = editor.expect("editor");
        for (tool, again) in [
            ("tool-1", true),
            ("tool-0", true),
            ("tool-6", true),
            ("insert", false),
            ("layers-toggle", false),
        ] {
            ui.click(tool);
            if again {
                ui.click(tool);
            }
            ui.advance(std::time::Duration::from_millis(600));
            for n in ui.tree().into_iter().filter(|n| {
                matches!(
                    n.role,
                    Role::Button
                        | Role::Slider
                        | Role::Switch
                        | Role::RadioButton
                        | Role::MenuItem
                )
            }) {
                let (Some(id), Some(b)) = (n.id, n.bounds) else {
                    continue;
                };
                let c = [b.center().x.as_f32(), b.center().y.as_f32()];
                let routed = ui
                    .cx
                    .update_window(ui.window, |_, window, cx| ed.read(cx).on_hud(window, cx, c))
                    .expect("window");
                assert!(routed, "{w}x{h}: a touch on `{id}` would go to the canvas");
            }
            ui.click(tool);
        }
        let mid = [w / 2.0, h / 2.0];
        assert!(
            !ui.cx
                .update_window(ui.window, |_, window, cx| ed
                    .read(cx)
                    .on_hud(window, cx, mid))
                .expect("window"),
            "{w}x{h}: open canvas must still draw"
        );
    }
}

fn a_touch_drag_slides_a_slider() {
    let mut ui = open(1180., 820.);
    open_pen_panel(&mut ui);
    let b = ui.get("pen-size").bounds.expect("slider");
    let y = b.center().y;
    let touch = |ui: &mut Harness, phase, x: gpui::Pixels| {
        let e = gpui::TouchEvent {
            id: gpui::TouchId(1),
            phase,
            position: gpui::point(x, y),
            predicted_position: None,
            force: None,
        };
        ui.cx
            .update_window(ui.window, |_, window, cx| {
                window.dispatch_event(gpui::PlatformInput::Touch(e), cx)
            })
            .expect("window");
        ui.frame();
    };
    touch(&mut ui, gpui::TouchPhase::Started, b.left() + gpui::px(4.));
    let low = ui.get("pen-size").value.expect("value");
    for k in 1..=10 {
        touch(
            &mut ui,
            gpui::TouchPhase::Moved,
            b.left() + b.size.width * (k as f32 / 10.),
        );
    }
    touch(&mut ui, gpui::TouchPhase::Ended, b.right());
    assert!(
        ui.get("pen-size").value.expect("value") > low + 10.,
        "dragging the size slider by touch must move it"
    );
}

fn main() {
    run(&[
        (
            "selecting_a_tool_marks_only_it",
            selecting_a_tool_marks_only_it,
        ),
        (
            "clicking_a_tool_keeps_the_canvas_focused",
            clicking_a_tool_keeps_the_canvas_focused,
        ),
        (
            "keyboard_reaches_and_activates_the_rail",
            keyboard_reaches_and_activates_the_rail,
        ),
        (
            "the_insert_menu_opens_walks_chooses_and_closes_by_key",
            the_insert_menu_opens_walks_chooses_and_closes_by_key,
        ),
        (
            "layer_rows_are_a_radio_group_over_the_active_layer",
            layer_rows_are_a_radio_group_over_the_active_layer,
        ),
        (
            "second_pen_click_toggles_the_panel",
            second_pen_click_toggles_the_panel,
        ),
        (
            "a_press_on_the_canvas_closes_the_options",
            a_press_on_the_canvas_closes_the_options,
        ),
        (
            "every_popover_control_takes_touches",
            every_popover_control_takes_touches,
        ),
        ("a_touch_drag_slides_a_slider", a_touch_drag_slides_a_slider),
        (
            "select_panel_switches_between_rectangle_and_lasso",
            select_panel_switches_between_rectangle_and_lasso,
        ),
        ("select_panel_looks_the_same", select_panel_looks_the_same),
        (
            "selections_copy_cut_and_paste_from_keys_toolbar_and_menu",
            selections_copy_cut_and_paste_from_keys_toolbar_and_menu,
        ),
        (
            "pen_size_slider_writes_through",
            pen_size_slider_writes_through,
        ),
        (
            "picking_a_color_selects_one_swatch",
            picking_a_color_selects_one_swatch,
        ),
        (
            "custom_color_can_be_added_and_removed",
            custom_color_can_be_added_and_removed,
        ),
        (
            "saved_swatches_reach_the_app_and_stop_at_eight",
            saved_swatches_reach_the_app_and_stop_at_eight,
        ),
        (
            "a_selected_shape_offers_colour_and_thickness",
            a_selected_shape_offers_colour_and_thickness,
        ),
        (
            "picked_hue_is_what_gets_added",
            picked_hue_is_what_gets_added,
        ),
        ("pen_panel_looks_the_same", pen_panel_looks_the_same),
        (
            "controls_fit_the_window_and_dont_overlap",
            controls_fit_the_window_and_dont_overlap,
        ),
    ]);
}
