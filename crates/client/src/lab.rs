//! Input lab: shows what each input path delivers, for checking mobl-adapter on simulators,
//! emulators and stylus hardware. Off mobile, the pen and lifecycle streams never yield.

use futures::StreamExt;
use gpui::{
    Bounds, Context, Corners, DispatchPhase, FocusHandle, KeyDownEvent, Keystroke, LongPressEvent,
    MouseButton, PaintQuad, Pixels, Point, TouchPhase, Window, canvas, colors::Colors, div,
    prelude::*, px, rems, size,
};
use gpui_elements::editable_text::text_input;
use mobl_adapter::{
    lifecycle::{self, AppLifecyclePhase},
    pen::{self, PenSample},
};

/// Bounds the ink kept across a long session.
const MAX_INK: usize = 5000;

pub(crate) struct InputLab {
    focus: FocusHandle,
    taps: u32,
    long_presses: u32,
    last_key: Option<String>,
    phase: Option<AppLifecyclePhase>,
    last_pen: Option<PenSample>,
    /// Measured (not predicted) pen positions with their pressure.
    ink: Vec<(Point<Pixels>, f32)>,
}

impl InputLab {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        let mut samples = pen::subscribe();
        cx.spawn(async move |this, cx| {
            while let Some(sample) = samples.next().await {
                let updated = this.update(cx, |this, cx| {
                    if this.ink.len() == MAX_INK {
                        this.ink.clear();
                    }
                    if !sample.predicted {
                        this.ink.push((sample.position, sample.pressure));
                    }
                    this.last_pen = Some(sample);
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        let mut phases = lifecycle::subscribe();
        cx.spawn(async move |this, cx| {
            while let Some(phase) = phases.next().await {
                let updated = this.update(cx, |this, cx| {
                    this.phase = Some(phase);
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            focus,
            taps: 0,
            long_presses: 0,
            last_key: None,
            phase: None,
            last_pen: None,
            ink: Vec::new(),
        }
    }

    fn status(&self) -> String {
        let pen = self.last_pen.as_ref().map_or("–".into(), |s| {
            let eraser = if s.eraser { " eraser" } else { "" };
            format!(
                "p {:.2} alt {:.2} az {:.2}{eraser}",
                s.pressure, s.altitude, s.azimuth
            )
        });
        format!(
            "taps {} · long-press {} · key {} · phase {} · pen {pen}",
            self.taps,
            self.long_presses,
            self.last_key.as_deref().unwrap_or("–"),
            self.phase.map_or("–".into(), |phase| format!("{phase:?}")),
        )
    }
}

// gpui's `Keystroke` display has no iOS/Android branch: it uppercases the key and drops cmd.
fn key_label(keystroke: &Keystroke) -> String {
    let m = &keystroke.modifiers;
    let held = [
        (m.control, "ctrl-"),
        (m.alt, "alt-"),
        (m.shift, "shift-"),
        (m.platform, "cmd-"),
    ];
    let prefix: String = held
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, name)| *name)
        .collect();
    prefix + &keystroke.key
}

impl Render for InputLab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = Colors::for_appearance(window);
        let entity = cx.entity();
        let ink = self.ink.clone();
        let ink_color = colors.text;

        let pad = canvas(
            |bounds, _, _| pen::set_capture_region(Some(bounds)),
            move |_, (), window, _| {
                for (position, pressure) in ink {
                    let radius = px(1. + 3. * pressure);
                    let dot = Bounds::centered_at(position, size(radius * 2., radius * 2.));
                    window.paint_quad(
                        PaintQuad::new(dot)
                            .background(ink_color)
                            .corner_radii(Corners::all(radius)),
                    );
                }
                // Window-wide: counts a long press anywhere.
                window.on_mouse_event(move |event: &LongPressEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.phase == TouchPhase::Started {
                        entity.update(cx, |this, cx| {
                            this.long_presses += 1;
                            cx.notify();
                        });
                    }
                });
            },
        )
        .size_full();

        div()
            .track_focus(&self.focus)
            // Taps outside the text field (which stops propagation) take focus back, so the
            // soft keyboard hides.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.last_key = Some(key_label(&event.keystroke));
                cx.notify();
            }))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .id("tap")
                            .flex_shrink_0()
                            .px_4()
                            .py_2()
                            .rounded_md()
                            .bg(colors.container)
                            .child("Tap")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.taps += 1;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(colors.disabled)
                            .child(self.status()),
                    ),
            )
            .child(
                text_input("lab-text")
                    .placeholder("Type here (soft keyboard, IME)")
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(colors.separator)
                    .min_h_auto()
                    .whitespace_nowrap()
                    .overflow_x_scroll(),
            )
            .child(
                div()
                    .h(rems(10.))
                    .rounded_lg()
                    .border_1()
                    .border_color(colors.separator)
                    .overflow_hidden()
                    .child(pad),
            )
    }
}
