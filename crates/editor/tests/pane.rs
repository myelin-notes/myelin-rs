use editor::{Area, Editor, Rect, session::Tool};
use gpui::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PlatformInput, Render, Window, div, point, prelude::*, px,
};
use myelin_core::block::BlockKind;
use ui::testing::{Harness, run};

const W: f32 = 1440.;
const H: f32 = 900.;

fn half(x: f32) -> Area {
    Area {
        origin: [x, 0.],
        shown: Rect {
            min: [x, 0.],
            max: [x + W / 2., H],
        },
    }
}

/// Editors placed as the app places them: each in a clipped box, offset back to window coordinates.
struct Panes(Vec<(Area, Entity<Editor>)>);

impl Render for Panes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panes = self.0.clone();
        div()
            .size_full()
            .relative()
            .children(panes.into_iter().map(|(a, editor)| {
                editor.update(cx, |e, cx| e.set_area(a, cx));
                div()
                    .absolute()
                    .left(px(a.origin[0]))
                    .top(px(a.origin[1]))
                    .w(px(a.shown.max[0] - a.origin[0]))
                    .h(px(a.shown.max[1] - a.origin[1]))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left(px(-a.origin[0]))
                            .top(px(-a.origin[1]))
                            .w(px(W))
                            .h(px(H))
                            .child(editor),
                    )
            }))
    }
}

// The entities come first so they are released before the app checks for leaks.
struct Ui {
    panes: Entity<Panes>,
    editors: Vec<Entity<Editor>>,
    h: Harness,
}

fn open(areas: &[Area]) -> Ui {
    let mut slot = None;
    let h = Harness::open(W, H, editor::bind_text_input_keys, |window, cx| {
        let editors: Vec<_> = areas
            .iter()
            .map(|a| (*a, cx.new(|cx| Editor::new(window, cx))))
            .collect();
        let panes = cx.new(|_| Panes(editors.clone()));
        slot = Some((panes.clone(), editors));
        panes
    });
    let (panes, editors) = slot.expect("panes");
    Ui {
        panes,
        editors: editors.into_iter().map(|e| e.1).collect(),
        h,
    }
}

impl Ui {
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

    fn edit<R>(
        &mut self,
        i: usize,
        f: impl FnOnce(&mut myelin_core::doc::Document, &mut editor::session::Session) -> R,
    ) -> R {
        let editor = self.editors[i].clone();
        let r = self
            .h
            .cx
            .update(|cx| editor.update(cx, |e, cx| e.edit_canvas(cx, f)));
        self.redraw();
        r
    }

    fn move_to(&mut self, i: usize, area: Area) {
        let panes = self.panes.clone();
        self.h.cx.update(|cx| {
            panes.update(cx, |p, cx| {
                p.0[i].0 = area;
                cx.notify();
            })
        });
        self.h.frame();
    }

    fn camera(&mut self, i: usize) -> (f32, [f32; 2]) {
        let editor = self.editors[i].clone();
        self.h.cx.update(|cx| editor.read(cx).view().camera(cx))
    }

    /// Where in the window `world` is drawn.
    fn on_screen(&mut self, i: usize, world: [f32; 2]) -> [f32; 2] {
        self.edit(i, |_, s| {
            [0, 1].map(|k| (world[k] + s.camera.offset[k]) * s.camera.zoom)
        })
    }

    fn strokes(&mut self, i: usize) -> u32 {
        self.edit(i, |d, _| d.layers().iter().map(|l| l.strokes()).sum())
    }

    fn send(&mut self, event: PlatformInput) {
        self.h
            .cx
            .update_window(self.h.window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .expect("window");
        self.h.frame();
    }

    fn drag(&mut self, from: [f32; 2], to: [f32; 2]) {
        let (button, modifiers) = (MouseButton::Left, Modifiers::default());
        let at = |p: [f32; 2]| point(px(p[0]), px(p[1]));
        self.send(PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: at(from),
            modifiers,
            click_count: 1,
            first_mouse: false,
        }));
        for k in 1..=4 {
            let t = k as f32 / 4.;
            self.send(PlatformInput::MouseMove(MouseMoveEvent {
                position: at([0, 1].map(|i| from[i] + (to[i] - from[i]) * t)),
                pressed_button: Some(button),
                modifiers,
            }));
        }
        self.send(PlatformInput::MouseUp(MouseUpEvent {
            button,
            position: at(to),
            modifiers,
            click_count: 1,
        }));
    }
}

fn a_right_half_editor_keeps_its_controls_and_framing_inside_it() {
    let mut ui = open(&[half(W / 2.)]);
    for id in ["tool-1", "fit", "zoom-lock"] {
        let b = ui.h.get(id).bounds.expect("bounds");
        assert!(
            b.origin.x >= px(W / 2.) && b.right() <= px(W) && b.bottom() <= px(H),
            "{id} at {b:?}"
        );
    }
    ui.edit(0, |d, _| {
        let layer = d.add_layer();
        let text = BlockKind::Text {
            text: "a".into(),
            size: 24.,
            color: 0,
        };
        d.add_block(layer, [5000., 3000., 100., 100.], text);
    });
    ui.h.click("fit");
    let middle = ui.on_screen(0, [5050., 3050.]);
    assert!(
        (middle[0] - W * 0.75).abs() < 1. && (middle[1] - H / 2.).abs() < 1.,
        "{middle:?}"
    );
}

fn content_moves_with_the_origin_and_the_saved_camera_does_not() {
    let mut ui = open(&[half(0.)]);
    ui.edit(0, |_, s| {
        (s.camera.zoom, s.camera.offset) = (2., [30., 40.])
    });
    let (saved, before) = (ui.camera(0), ui.on_screen(0, [10., 10.]));
    ui.move_to(0, half(200.));
    assert_eq!(ui.camera(0), saved);
    assert_eq!(ui.on_screen(0, [10., 10.]), [before[0] + 200., before[1]]);
}

fn a_saved_camera_restores_relative_to_another_areas_origin() {
    let mut ui = open(&[half(0.), half(W / 2.)]);
    ui.edit(0, |_, s| {
        (s.camera.zoom, s.camera.offset) = (0.5, [100., 60.])
    });
    let (zoom, offset) = ui.camera(0);
    let before = ui.on_screen(0, [8., 8.]);
    // As the app restores one: onto a canvas that isn't on screen yet.
    let editor = ui.editors[1].clone();
    ui.h.cx
        .update_window(ui.h.window, |_, window, cx| {
            editor.update(cx, |e, cx| {
                let view = e.new_view(None, window, cx);
                view.set_camera(zoom, offset, cx);
                e.show(view, window, cx);
            })
        })
        .expect("window");
    ui.redraw();
    assert_eq!(ui.camera(1), (zoom, offset));
    assert_eq!(ui.on_screen(1, [8., 8.]), [before[0] + W / 2., before[1]]);
}

fn a_drag_draws_only_on_the_canvas_it_began_on() {
    let mut ui = open(&[half(0.), half(W / 2.)]);
    for i in 0..2 {
        ui.edit(i, |_, s| s.set_tool(Tool::Pen));
    }
    ui.drag([500., 450.], [900., 450.]);
    assert_eq!((ui.strokes(0), ui.strokes(1)), (1, 0));
    ui.drag([900., 300.], [500., 300.]);
    assert_eq!((ui.strokes(0), ui.strokes(1)), (1, 1));
}

fn a_short_panes_tools_start_below_its_bar() {
    let mut ui = open(&[Area {
        origin: [0.; 2],
        shown: Rect::sized([W, H / 3.]),
    }]);
    let b = ui.h.get("insert").bounds.expect("bounds");
    assert!(b.origin.y >= px(40.), "{b:?}");
}

fn main() {
    run(&[
        (
            "a_short_panes_tools_start_below_its_bar",
            a_short_panes_tools_start_below_its_bar,
        ),
        (
            "a_right_half_editor_keeps_its_controls_and_framing_inside_it",
            a_right_half_editor_keeps_its_controls_and_framing_inside_it,
        ),
        (
            "content_moves_with_the_origin_and_the_saved_camera_does_not",
            content_moves_with_the_origin_and_the_saved_camera_does_not,
        ),
        (
            "a_saved_camera_restores_relative_to_another_areas_origin",
            a_saved_camera_restores_relative_to_another_areas_origin,
        ),
        (
            "a_drag_draws_only_on_the_canvas_it_began_on",
            a_drag_draws_only_on_the_canvas_it_began_on,
        ),
    ]);
}
