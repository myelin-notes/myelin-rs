mod server;

use base64::Engine as _;
use futures::StreamExt as _;
use gpui::{AnyWindowHandle, App, Keystroke, Modifiers, Window, accesskit, px, size};
use serde_json::{Value, json};

fn text(v: Value) -> Result<Vec<Value>, String> {
    Ok(vec![json!({ "type": "text", "text": v.to_string() })])
}

fn tools() -> Value {
    let obj = |props: Value, required: &[&str]| json!({ "type": "object", "properties": props, "required": required });
    let s = json!({ "type": "string" });
    let n = json!({ "type": "number" });
    json!([
        { "name": "ui_tree", "description": "Accessibility tree: id, role, label, value, state, window-space bounds. Optional substring filter.",
          "inputSchema": obj(json!({ "filter": s }), &[]) },
        { "name": "ui_click", "description": "Click the node with this accessibility id.", "inputSchema": obj(json!({ "id": s }), &["id"]) },
        { "name": "ui_focus", "description": "Focus the node with this accessibility id.", "inputSchema": obj(json!({ "id": s }), &["id"]) },
        { "name": "ui_type", "description": "Type text into the focused element.", "inputSchema": obj(json!({ "text": s }), &["text"]) },
        { "name": "ui_key", "description": "Press a keystroke such as cmd-k or escape.", "inputSchema": obj(json!({ "keystroke": s }), &["keystroke"]) },
        { "name": "ui_resize", "description": "Resize the window content area in logical pixels.", "inputSchema": obj(json!({ "width": n, "height": n }), &["width", "height"]) },
        { "name": "ui_hover", "description": "Move the pointer to window coordinates (logical px).", "inputSchema": obj(json!({ "x": n, "y": n }), &["x", "y"]) },
        { "name": "ui_scroll", "description": "Scroll wheel at window coordinates; positive dy scrolls down (pixels).", "inputSchema": obj(json!({ "x": n, "y": n, "dx": n, "dy": n }), &["x", "y"]) },
        { "name": "ui_pointer", "description": "Left-button pointer event at window coordinates: press, drag or release (for drawing).",
          "inputSchema": obj(json!({ "x": n, "y": n, "phase": { "enum": ["down", "move", "up"] } }), &["x", "y", "phase"]) },
        { "name": "ui_theme", "description": "Set the theme.", "inputSchema": obj(json!({ "name": { "enum": ["light", "dark", "system"] } }), &["name"]) },
        { "name": "ui_screenshot", "description": "PNG of the window.", "inputSchema": obj(json!({}), &[]) },
        { "name": "frame_stats", "description": "Frame time p50/p95/max in ms over the frames rendered since the previous call (at most 240), and their count.",
          "inputSchema": obj(json!({}), &[]) },
    ])
}

pub fn start(window: AnyWindowHandle, cx: &mut App) {
    let (jobs, mut rx) = futures::channel::mpsc::unbounded();
    if let Err(e) = server::spawn(jobs, tools()) {
        eprintln!("automation: cannot bind port {}: {e}", server::port());
        return;
    }
    eprintln!("automation: MCP at http://127.0.0.1:{}/mcp", server::port());
    cx.spawn(async move |cx| {
        let mut last_total = gpui::recent_frame_times().0;
        while let Some(job) = rx.next().await {
            let server::Job { tool, args, reply } = job;
            let out = cx
                .update(|cx| window.update(cx, |_, window, cx| call(window, cx, &tool, &args, &mut last_total)))
                .unwrap_or_else(|e| Err(e.to_string()));
            reply.send(out).ok();
        }
    })
    .detach();
}

fn call(window: &mut Window, cx: &mut App, tool: &str, args: &Value, last_total: &mut u64) -> Result<Vec<Value>, String> {
    // The tree is only built while a tool needs it, so hover, scroll and draw frames are timed as on a device without a screen reader.
    let needs_tree = matches!(tool, "ui_tree" | "ui_click" | "ui_focus");
    if needs_tree {
        window.set_a11y_forced(true);
        window.draw(cx).clear(cx);
    }
    let out = call_inner(window, cx, tool, args, last_total);
    if needs_tree {
        window.set_a11y_forced(false);
    }
    out
}

fn call_inner(window: &mut Window, cx: &mut App, tool: &str, args: &Value, last_total: &mut u64) -> Result<Vec<Value>, String> {
    if matches!(tool, "ui_tree" | "ui_screenshot") {
        // An idle window presents nothing, so its last frame can be stale (or missing a resize).
        window.draw(cx).clear(cx);
    }
    let out = run(window, cx, tool, args, last_total);
    if matches!(tool, "ui_click" | "ui_focus" | "ui_type" | "ui_key" | "ui_resize" | "ui_theme") {
        window.draw(cx).clear(cx);
    }
    out
}

fn run(window: &mut Window, cx: &mut App, tool: &str, args: &Value, last_total: &mut u64) -> Result<Vec<Value>, String> {
    let str_arg = |k: &str| args.get(k).and_then(Value::as_str).ok_or_else(|| format!("missing string argument `{k}`"));
    let num_arg = |k: &str| args.get(k).and_then(Value::as_f64).filter(|v| *v >= 1.0).ok_or_else(|| format!("missing positive number `{k}`"));
    match tool {
        "ui_tree" => text(tree(window, args.get("filter").and_then(Value::as_str))?),
        "ui_click" | "ui_focus" => {
            let id = str_arg("id")?;
            let node = node_by_id(window, id)?;
            let action = if tool == "ui_click" { accesskit::Action::Click } else { accesskit::Action::Focus };
            // Falls back to a synthesized click at the node's bounds when nothing handles Click.
            window.perform_a11y_action(node, action, None, cx);
            text(json!({ "ok": true, "id": id }))
        }
        "ui_type" => {
            for c in str_arg("text")?.chars() {
                let key = c.to_string();
                let keystroke = Keystroke { modifiers: Modifiers::default(), key: key.clone(), key_char: Some(key) };
                window.dispatch_keystroke(keystroke, cx);
            }
            text(json!({ "ok": true }))
        }
        "ui_key" => {
            let keystroke = Keystroke::parse(str_arg("keystroke")?).map_err(|e| e.to_string())?;
            let handled = window.dispatch_keystroke(keystroke, cx);
            text(json!({ "ok": true, "handled": handled }))
        }
        "ui_hover" | "ui_scroll" | "ui_pointer" => {
            let coord = |k: &str| args.get(k).and_then(Value::as_f64).ok_or_else(|| format!("missing number `{k}`"));
            let position = gpui::point(px(coord("x")? as f32), px(coord("y")? as f32));
            let left = gpui::MouseButton::Left;
            let event = if tool == "ui_pointer" {
                match str_arg("phase")? {
                    "down" => gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button: left, position, modifiers: Modifiers::default(), click_count: 1, first_mouse: false }),
                    "up" => gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button: left, position, modifiers: Modifiers::default(), click_count: 1 }),
                    _ => gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position, pressed_button: Some(left), modifiers: Modifiers::default() }),
                }
            } else if tool == "ui_hover" {
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() })
            } else {
                let d = |k: &str| args.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32;
                gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                    position,
                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(d("dx")), px(-d("dy")))),
                    modifiers: Modifiers::default(),
                    touch_phase: gpui::TouchPhase::Moved,
                })
            };
            window.dispatch_event(event, cx);
            text(json!({ "ok": true }))
        }
        "ui_resize" => {
            let (w, h) = (num_arg("width")?, num_arg("height")?);
            window.resize(size(px(w as f32), px(h as f32)));
            text(json!({ "ok": true, "width": w, "height": h }))
        }
        "ui_theme" => {
            let name = str_arg("name")?;
            let mode = match name {
                "light" => ui::theme::Mode::Light,
                "dark" => ui::theme::Mode::Dark,
                "system" => ui::theme::Mode::System,
                _ => return Err(format!("unknown theme `{name}`")),
            };
            ui::theme::Theme::set_mode(mode, window, cx);
            text(json!({ "ok": true, "theme": name }))
        }
        "ui_screenshot" => {
            let image = window.render_to_image().map_err(|e| e.to_string())?;
            let mut png = std::io::Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png).map_err(|e| e.to_string())?;
            let data = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
            Ok(vec![json!({ "type": "image", "data": data, "mimeType": "image/png" })])
        }
        "frame_stats" => {
            let st = crate::frame_stats::read(*last_total);
            let since = st.total - std::mem::replace(last_total, st.total);
            text(json!({ "frames_since_last_call": since, "total_frames": st.total, "samples": st.samples,
                "p50_ms": st.p50_ms, "p95_ms": st.p95_ms, "max_ms": st.max_ms }))
        }
        _ => Err(format!("unknown tool `{tool}`")),
    }
}

fn node_by_id(window: &Window, id: &str) -> Result<accesskit::NodeId, String> {
    let tree = window.a11y_tree().ok_or("no accessibility tree yet")?;
    tree.nodes.iter().find(|(_, n)| n.author_id() == Some(id)).map(|(nid, _)| *nid).ok_or_else(|| format!("no node with id `{id}`"))
}

fn tree(window: &Window, filter: Option<&str>) -> Result<Value, String> {
    let tree = window.a11y_tree().ok_or("no accessibility tree yet")?;
    let filter = filter.map(str::to_lowercase);
    let nodes: Vec<Value> = tree
        .nodes
        .iter()
        .filter_map(|(nid, n)| {
            let (id, label, value) = (n.author_id(), n.label(), n.value());
            let role = format!("{:?}", n.role());
            if let Some(f) = &filter {
                let hit = |s: Option<&str>| s.is_some_and(|s| s.to_lowercase().contains(f));
                if !(hit(id) || hit(label) || hit(value) || role.to_lowercase().contains(f)) {
                    return None;
                }
            }
            let bounds = window.a11y_node_bounds(*nid).map(|b| {
                json!({ "x": f32::from(b.origin.x), "y": f32::from(b.origin.y), "w": f32::from(b.size.width), "h": f32::from(b.size.height) })
            });
            Some(json!({ "id": id, "role": role, "label": label, "value": value,
                "toggled": n.toggled().map(|t| format!("{t:?}")), "selected": n.is_selected(),
                "expanded": n.is_expanded(), "disabled": n.is_disabled(), "bounds": bounds }))
        })
        .collect();
    Ok(json!(nodes))
}
