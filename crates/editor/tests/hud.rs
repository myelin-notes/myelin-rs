use editor::CanvasView;
use gpui::AppContext as _;
use ui::testing::{Harness, Role, run};

const SIZES: [(f32, f32); 3] = [(390., 844.), (820., 1180.), (1440., 900.)];

fn open(w: f32, h: f32) -> Harness {
    Harness::open(w, h, editor::bind_text_input_keys, |window, cx| cx.new(|cx| CanvasView::new(window, cx)))
}

fn open_pen_panel(ui: &mut Harness) {
    ui.click("tool-1");
    ui.click("tool-0");
    ui.click("tool-0");
}

fn selecting_a_tool_marks_only_it() {
    let mut ui = open(1440., 900.);
    ui.click("tool-2");
    let selected: Vec<_> = ui.ids("tool-").into_iter().filter(|id| ui.get(id).selected == Some(true)).collect();
    assert_eq!(selected, ["tool-2"]);
}

fn second_pen_click_toggles_the_panel() {
    let mut ui = open(1440., 900.);
    ui.click("tool-1");
    ui.click("tool-0");
    assert!(ui.find("pen-size").is_none(), "first click only selects the pen");
    ui.click("tool-0");
    assert!(ui.find("pen-size").is_some());
    ui.click("tool-0");
    assert!(ui.find("pen-size").is_none());
    ui.click("tool-0");
    ui.click("tool-1");
    assert!(ui.find("pen-size").is_none(), "switching tools closes the panel");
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
    let on: Vec<_> = ui.ids("pen-color-").into_iter().filter(|id| ui.get(id).selected == Some(true)).collect();
    assert_eq!(on, ["pen-color-2"]);
}

fn custom_color_can_be_added_and_removed() {
    let mut ui = open(1440., 900.);
    open_pen_panel(&mut ui);
    let before = ui.tree().iter().filter(|n| n.label.as_deref().is_some_and(|l| l.starts_with("Color "))).count();
    ui.click("pen-color-add");
    ui.click("pen-color-commit");
    let after = ui.tree().iter().filter(|n| n.label.as_deref().is_some_and(|l| l.starts_with("Color "))).count();
    assert_eq!(after, before + 1);
    let remove = ui.ids("pen-color-wrap-").into_iter().find(|i| i.ends_with(".remove")).expect("a removable swatch");
    ui.hover(&remove.replace("-wrap", "").replace(".remove", ""));
    ui.click(&remove);
    let gone = ui.tree().iter().filter(|n| n.label.as_deref().is_some_and(|l| l.starts_with("Color "))).count();
    assert_eq!(gone, before);
}

fn picked_hue_is_what_gets_added() {
    let mut ui = open(1440., 900.);
    open_pen_panel(&mut ui);
    let count = |ui: &mut Harness| ui.tree().iter().filter(|n| n.label.as_deref().is_some_and(|l| l.starts_with("Color "))).count();
    let before = count(&mut ui);
    ui.click("pen-color-add");
    ui.click("pen-color-cancel");
    assert!(ui.find("pen-color-modal").is_none());
    assert_eq!(count(&mut ui), before);
    ui.click("pen-color-add");
    ui.set_value("pen-color-picker.hue", 120.);
    ui.click("pen-color-commit");
    assert!(ui.find("pen-color-modal").is_none());
    assert_eq!(count(&mut ui), before + 1);
}

fn controls_fit_the_window_and_dont_overlap() {
    for (w, h) in SIZES {
        let mut ui = open(w, h);
        open_pen_panel(&mut ui);
        let nodes: Vec<_> = ui.tree().into_iter().filter(|n| matches!(n.role, Role::Button | Role::Slider | Role::Switch | Role::RadioButton)).filter_map(|n| Some((n.id?, n.bounds?))).collect();
        assert!(nodes.len() > 10, "{w}x{h}: only {} controls found", nodes.len());
        for (id, b) in &nodes {
            assert!(b.left().as_f32() >= 0. && b.top().as_f32() >= 0. && b.right().as_f32() <= w && b.bottom().as_f32() <= h, "{w}x{h}: `{id}` leaves the window: {b:?}");
        }
        for (i, (a, ab)) in nodes.iter().enumerate() {
            for (b, bb) in &nodes[i + 1..] {
                let nested = a.starts_with(b.as_str()) || b.starts_with(a.as_str());
                assert!(nested || ab.intersect(bb).is_empty(), "{w}x{h}: `{a}` overlaps `{b}`");
            }
        }
    }
}

fn pen_panel_looks_the_same() {
    let mut ui = open(1100., 720.);
    open_pen_panel(&mut ui);
    // The stats strip along the bottom prints a live fps, so only the rail and panel are compared.
    ui.golden(env!("CARGO_MANIFEST_DIR"), "pen-panel", gpui::Bounds::new(gpui::point(gpui::px(0.), gpui::px(200.)), gpui::size(gpui::px(340.), gpui::px(340.))));
}

fn main() {
    run(&[
        ("selecting_a_tool_marks_only_it", selecting_a_tool_marks_only_it),
        ("second_pen_click_toggles_the_panel", second_pen_click_toggles_the_panel),
        ("pen_size_slider_writes_through", pen_size_slider_writes_through),
        ("picking_a_color_selects_one_swatch", picking_a_color_selects_one_swatch),
        ("custom_color_can_be_added_and_removed", custom_color_can_be_added_and_removed),
        ("picked_hue_is_what_gets_added", picked_hue_is_what_gets_added),
        ("pen_panel_looks_the_same", pen_panel_looks_the_same),
        ("controls_fit_the_window_and_dont_overlap", controls_fit_the_window_and_dont_overlap),
    ]);
}
