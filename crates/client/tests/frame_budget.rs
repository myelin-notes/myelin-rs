mod common;
use client::shell::Root;
use common::{Harness, percentile};
use gpui::{AppContext as _, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point, ScrollDelta, ScrollWheelEvent, TouchPhase, point, px};
use std::time::Duration;

// Thread CPU time, so a loaded machine doesn't inflate the numbers.
#[derive(Clone, Copy)]
struct Instant(Duration);

impl Instant {
    fn now() -> Self {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
        Self(Duration::new(t.tv_sec as u64, t.tv_nsec as u32))
    }

    fn elapsed(self) -> Duration {
        Self::now().0 - self.0
    }
}

type Ms = Vec<f64>;

// One frame is the event plus the draw it causes, like a real frame on the main thread.
fn step(ui: &mut Harness, event: Option<PlatformInput>, ms: &mut Ms) {
    ui.cx.run_until_parked();
    let start = Instant::now();
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            match event {
                Some(e) => {
                    window.dispatch_event(e, cx);
                }
                None => window.refresh(),
            }
            window.draw(cx).clear(cx);
            window.present_if_needed();
        })
        .expect("window");
    ms.push(start.elapsed().as_secs_f64() * 1e3);
}

fn mv(p: Point<Pixels>) -> PlatformInput {
    PlatformInput::MouseMove(MouseMoveEvent { position: p, pressed_button: None, modifiers: Modifiers::default() })
}

fn scroll(p: Point<Pixels>, dy: f32) -> PlatformInput {
    PlatformInput::ScrollWheel(ScrollWheelEvent { position: p, delta: ScrollDelta::Pixels(point(px(0.), px(-dy))), modifiers: Modifiers::default(), touch_phase: TouchPhase::Moved })
}

fn key(ui: &mut Harness, k: &str) {
    ui.cx.update_window(ui.window, |_, window, cx| window.dispatch_keystroke(gpui::Keystroke::parse(k).unwrap(), cx)).expect("window");
}

fn click_at(ui: &mut Harness, at: Point<Pixels>, ms: &mut Ms) {
    let event = |down: bool| {
        if down {
            PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at, modifiers: Modifiers::default(), click_count: 1, first_mouse: false })
        } else {
            PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at, modifiers: Modifiers::default(), click_count: 1 })
        }
    };
    step(ui, Some(mv(at)), ms);
    step(ui, Some(event(true)), ms);
    step(ui, Some(event(false)), ms);
}

// Accessibility is off on a real device unless a screen reader is running, so it is off while measuring.
fn a11y(ui: &mut Harness, on: bool) {
    ui.cx.update_window(ui.window, |_, window, _| window.set_a11y_forced(on)).expect("window");
    ui.frame();
}

fn go(ui: &mut Harness, screen: &str) {
    if screen == "canvas" {
        if ui.find("canvas.toolbar.tool.pen").is_none() {
            ui.click("shell.sidebar.nav.home");
            ui.click("home.open-canvas");
        }
    } else {
        ui.click(&format!("shell.sidebar.nav.{screen}"));
    }
    ui.frame();
}

fn centers(ui: &mut Harness, keep: impl Fn(&common::Node) -> bool) -> Vec<Point<Pixels>> {
    ui.tree().into_iter().filter(|n| keep(n)).filter_map(|n| n.bounds).map(|b| b.center()).collect()
}

fn main() {
    let mut ui = Harness::open_with(1440, 900, |cx| client::nav::go(client::nav::Screen::Home, cx), |window, cx| cx.new(|cx| Root::new(window, cx)));
    let mut rows: Vec<(String, Ms)> = Vec::new();
    let mut run = |name: &str, f: &mut dyn FnMut(&mut Ms)| {
        if std::env::var("MYELIN_ONLY").is_ok_and(|o| !name.contains(&o)) {
            return;
        }
        let mut ms = Ms::new();
        f(&mut ms);
        rows.push((name.to_string(), ms));
    };

    for screen in ["home", "library", "settings", "canvas"] {
        a11y(&mut ui, true);
        go(&mut ui, screen);
        let triggers: Vec<_> = ["shell.sidebar.new", "canvas.toolbar.insert", "canvas.title.export"].into_iter().filter_map(|id| ui.find(id)?.bounds).map(|b| b.center()).collect();
        let tools = centers(&mut ui, |n| n.role == "Button" && n.bounds.is_some_and(|b| b.center().x > px(260.)));
        let content = centers(&mut ui, |n| n.bounds.is_some_and(|b| b.center().x > px(260.) && b.center().y > px(60.)));
        a11y(&mut ui, false);
        run(&format!("{screen}.refresh"), &mut |ms| (0..16).for_each(|_| step(&mut ui, None, ms)));
        run(&format!("{screen}.modality"), &mut |ms| {
            for i in 0..16 {
                let start = Instant::now();
                key(&mut ui, "shift");
                ui.frame();
                ms.push(start.elapsed().as_secs_f64() * 1e3);
                step(&mut ui, Some(mv(point(px(700.), px(500. + i as f32)))), ms);
            }
        });
        let sidebar = centers(&mut ui, |n| n.bounds.is_some_and(|b| b.center().x < px(260.)) && matches!(n.role.as_str(), "ListBoxOption" | "TreeItem" | "Button"));
        run(&format!("{screen}.hover-sidebar"), &mut |ms| {
            for c in sidebar.iter().cycle().take(sidebar.len().max(120)) {
                step(&mut ui, Some(mv(*c)), ms);
            }
        });
        run(&format!("{screen}.hover-content"), &mut |ms| {
            for c in content.iter().cycle().take(content.len().max(120)) {
                step(&mut ui, Some(mv(*c)), ms);
            }
        });
        let (x, dy) = match screen {
            "library" => (900., 60.),
            "settings" => (1000., 80.),
            _ => (150., 40.),
        };
        run(&format!("{screen}.scroll"), &mut |ms| {
            for i in 0..80 {
                step(&mut ui, Some(scroll(point(px(x), px(500.)), if i < 40 { dy } else { -dy })), ms);
            }
        });
        if screen == "canvas" {
            run("canvas.hover-toolbar", &mut |ms| {
                for c in tools.iter().cycle().take(tools.len().max(120)) {
                    step(&mut ui, Some(mv(*c)), ms);
                }
            });
            for (name, at) in ["menu", "popover", "dialog"].into_iter().zip(&triggers) {
                run(&format!("canvas.{name}"), &mut |ms| {
                    for _ in 0..8 {
                        click_at(&mut ui, *at, ms);
                        let start = Instant::now();
                        key(&mut ui, "escape");
                        ui.frame();
                        ms.push(start.elapsed().as_secs_f64() * 1e3);
                        // Let the exit fade finish, as real time would between interactions.
                        ui.cx.advance_clock(Duration::from_millis(400));
                        ui.frame();
                    }
                });
            }
            run("canvas.draw", &mut |ms| {
                let at = |i: usize| point(px(720. + i as f32 * 0.7), px(450. + (i as f32 * 0.07).sin() * 160.));
                for s in 0..3 {
                    let at = |i: usize| point(at(i).x, at(i).y + px(s as f32 * 30.));
                    step(&mut ui, Some(mv(at(0))), ms);
                    step(&mut ui, Some(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at(0), modifiers: Modifiers::default(), click_count: 1, first_mouse: false })), ms);
                    for i in 1..400 {
                        step(&mut ui, Some(PlatformInput::MouseMove(MouseMoveEvent { position: at(i), pressed_button: Some(MouseButton::Left), modifiers: Modifiers::default() })), ms);
                    }
                    step(&mut ui, Some(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at(399), modifiers: Modifiers::default(), click_count: 1 })), ms);
                }
            });
        }
        if let Ok(dir) = std::env::var("MYELIN_SHOTS") {
            std::fs::create_dir_all(&dir).ok();
            if screen == "canvas" {
                a11y(&mut ui, true);
                ui.click("shell.sidebar.new");
                ui.cx.capture_screenshot(ui.window).expect("screenshot").save(format!("{dir}/canvas-menu.png")).expect("png");
                key(&mut ui, "escape");
                ui.frame();
            }
            let image = ui.cx.capture_screenshot(ui.window).expect("screenshot");
            image.save(format!("{dir}/{screen}.png")).expect("png");
        }
    }

    println!("{:24} {:>6} {:>7} {:>7} {:>7}", "scenario", "frames", "p50", "p95", "max");
    let mut over = Vec::new();
    for (name, mut ms) in rows {
        ms.sort_by(f64::total_cmp);
        let (p50, p95, max) = (percentile(&ms, 0.5), percentile(&ms, 0.95), *ms.last().unwrap());
        let bad = p95 >= 4.0 || max >= 8.0;
        if bad {
            over.push(name.clone());
        }
        println!("{name:24} {:6} {p50:7.2} {p95:7.2} {max:7.2}{}", ms.len(), if bad { "  OVER" } else { "" });
    }
    // ponytail: the 4 ms / 8 ms budget is a release-build target; debug builds only report.
    if !cfg!(debug_assertions) {
        assert!(over.is_empty(), "frame budget exceeded: {over:?}");
    }
}
