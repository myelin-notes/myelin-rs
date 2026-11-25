//! Input lab: shows what each input path delivers, for checking mobl-adapter on simulators,
//! emulators and stylus hardware. Off mobile, the pen and lifecycle streams never yield.

use crate::{LINK_OPENED, OPENED_URL};
use futures::StreamExt;
use gpui::{
    Bounds, ClipboardItem, Context, Corners, DispatchPhase, FocusHandle, HapticFeedbackStyle,
    KeyDownEvent, Keystroke, LongPressEvent, MouseButton, PaintQuad, PathPromptOptions, Pixels,
    Point, PromptLevel, TouchPhase, Window, canvas, colors::Colors, div, prelude::*, px, rems,
    size,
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
    /// Measured pen strokes as flat `[x, y, …]`, for handwriting recognition.
    strokes: Vec<Vec<f32>>,
    /// Folder picked with "Pick folder", for "Folder test".
    folder: Option<mobl_adapter::folders::Folder>,
    /// Measured (not predicted) pen positions with their pressure.
    ink: Vec<(Point<Pixels>, f32)>,
    /// Outcome of the last system-service button.
    service: String,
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
                        if sample.phase == TouchPhase::Started || this.strokes.is_empty() {
                            this.strokes.push(Vec::new());
                        }
                        let stroke = this.strokes.last_mut().unwrap();
                        stroke.extend([sample.position.x.as_f32(), sample.position.y.as_f32()]);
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

        let (tx, mut links) = futures::channel::mpsc::unbounded();
        *LINK_OPENED.lock().unwrap() = Some(tx);
        cx.spawn(async move |this, cx| {
            while links.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();

        let mut gestures = mobl_adapter::pencil::subscribe();
        cx.spawn(async move |this, cx| {
            while let Some(gesture) = gestures.next().await {
                let reported = this.update(cx, |this, cx| {
                    this.report(
                        format!("pencil {:?} {:?}", gesture.kind, gesture.action),
                        cx,
                    )
                });
                if reported.is_err() {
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
            service: String::new(),
            strokes: Vec::new(),
            folder: None,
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

impl InputLab {
    fn report(&mut self, result: impl Into<String>, cx: &mut Context<Self>) {
        self.service = result.into();
        cx.notify();
    }

    /// One button per system service (M4), plus a line with the last outcome.
    fn services(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = Colors::for_appearance(window);
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded_md()
                .bg(colors.container)
                .child(label)
        };
        let opened = OPENED_URL
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| "–".into());
        let info = format!(
            "{:?} · thermal {:?} · opened {opened} · {}",
            cx.window_appearance(),
            cx.thermal_state(),
            self.service
        );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .text_sm()
                    .child(
                        button("copy", "Copy").on_click(cx.listener(|this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                "mobl clipboard".into(),
                            ));
                            this.report("copied", cx);
                        })),
                    )
                    .child(
                        button("paste", "Paste").on_click(cx.listener(|this, _, _, cx| {
                            let text = cx.read_from_clipboard().and_then(|item| item.text());
                            this.report(format!("pasted {text:?}"), cx);
                        })),
                    )
                    .child(
                        button("url", "Open URL")
                            .on_click(|_, _, cx| cx.open_url("https://example.com")),
                    )
                    .child(
                        button("alert", "Alert").on_click(cx.listener(|_, _, window, cx| {
                            let answer = window.prompt(
                                PromptLevel::Info,
                                "Alert test",
                                Some("Pick one"),
                                &["OK", "Cancel"],
                                cx,
                            );
                            cx.spawn(async move |this, cx| {
                                let answer = answer.await;
                                this.update(cx, |this, cx| {
                                    this.report(format!("alert {answer:?}"), cx)
                                })
                                .ok();
                            })
                            .detach();
                        })),
                    )
                    .child(
                        button("file", "Pick file").on_click(cx.listener(|_, _, _, cx| {
                            let paths = cx.prompt_for_paths(PathPromptOptions {
                                files: true,
                                directories: false,
                                multiple: false,
                                prompt: None,
                            });
                            cx.spawn(async move |this, cx| {
                                let result = match paths.await {
                                    Ok(Ok(Some(paths))) => paths
                                        .first()
                                        .map(|path| {
                                            let size = std::fs::metadata(path).map(|m| m.len());
                                            format!("picked {} ({size:?} bytes)", path.display())
                                        })
                                        .unwrap_or_default(),
                                    Ok(Ok(None)) => "pick cancelled".into(),
                                    other => format!("pick failed {other:?}"),
                                };
                                this.update(cx, |this, cx| this.report(result, cx)).ok();
                            })
                            .detach();
                        })),
                    )
                    .child(
                        button("save-cred", "Save cred").on_click(cx.listener(|_, _, _, cx| {
                            let task = cx.write_credentials("mobl-lab", "lab-user", b"lab-secret");
                            cx.spawn(async move |this, cx| {
                                let result = format!("saved {:?}", task.await);
                                this.update(cx, |this, cx| this.report(result, cx)).ok();
                            })
                            .detach();
                        })),
                    )
                    .child(
                        button("load-cred", "Load cred").on_click(cx.listener(|_, _, _, cx| {
                            let task = cx.read_credentials("mobl-lab");
                            cx.spawn(async move |this, cx| {
                                let result = match task.await {
                                    Ok(Some((user, secret))) => {
                                        format!(
                                            "loaded {user} {:?}",
                                            String::from_utf8_lossy(&secret)
                                        )
                                    }
                                    other => format!("loaded {other:?}"),
                                };
                                this.update(cx, |this, cx| this.report(result, cx)).ok();
                            })
                            .detach();
                        })),
                    )
                    .child(
                        button("haptic", "Haptic").on_click(cx.listener(|this, _, _, cx| {
                            cx.play_haptic_feedback(HapticFeedbackStyle::Generic);
                            this.report("haptic played", cx);
                        })),
                    ),
            )
            .child(div().text_xs().text_color(colors.disabled).child(info))
    }
}

/// myelin's Pro product; the dev app ID has no store setup, so purchases report "not available".
const PRO_PRODUCT_ID: &str = "com.github.wintersteve25.myelin.pro";

impl InputLab {
    /// Runs one myelin feature call (M5) and reports its outcome.
    fn run<T: std::fmt::Debug + 'static>(
        cx: &mut Context<Self>,
        label: &'static str,
        call: impl std::future::Future<Output = anyhow::Result<T>> + 'static,
    ) {
        cx.spawn(async move |this, cx| {
            let result = format!("{label} {:?}", call.await);
            this.update(cx, |this, cx| this.report(result, cx)).ok();
        })
        .detach();
    }

    /// One button per myelin native feature (M5). Results show on the services info line.
    fn features(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        use mobl_adapter::{folders, handwriting, store, web_auth};
        let colors = Colors::for_appearance(window);
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded_md()
                .bg(colors.container)
                .child(label)
        };
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .text_sm()
            .child(
                button("recognize", "Recognize ink").on_click(cx.listener(|this, _, _, cx| {
                    // All strokes as one line; the pad is one line of handwriting.
                    let lines = vec![std::mem::take(&mut this.strokes)];
                    this.ink.clear();
                    Self::run(cx, "recognized", handwriting::recognize(lines));
                })),
            )
            .child(
                button("pro", "Pro status").on_click(cx.listener(|_, _, _, cx| {
                    Self::run(
                        cx,
                        "entitlement",
                        store::pro_entitlement(PRO_PRODUCT_ID, false),
                    );
                })),
            )
            .child(
                button("buy", "Buy Pro").on_click(cx.listener(|_, _, _, cx| {
                    Self::run(cx, "purchase", store::purchase_pro(PRO_PRODUCT_ID));
                })),
            )
            .child(
                button("storefront", "Storefront").on_click(cx.listener(|_, _, _, cx| {
                    Self::run(cx, "storefront", store::storefront());
                })),
            )
            .child(
                button("auth", "Web auth").on_click(cx.listener(|_, _, _, cx| {
                    Self::run(
                        cx,
                        "auth",
                        web_auth::authenticate("https://example.com", "myelinrs"),
                    );
                })),
            )
            .child(
                button("cancel-auth", "Cancel auth").on_click(cx.listener(|_, _, _, cx| {
                    Self::run(cx, "cancel", web_auth::cancel());
                })),
            )
            .child(
                button("folder", "Pick folder").on_click(cx.listener(|_, _, _, cx| {
                    cx.spawn(async move |this, cx| {
                        let picked = folders::pick_folder().await;
                        this.update(cx, |this, cx| {
                            if let Ok(Some(folder)) = &picked {
                                this.folder = Some(folder.clone());
                            }
                            this.report(format!("folder {picked:?}"), cx);
                        })
                        .ok();
                    })
                    .detach();
                })),
            )
            .child(
                button("folder-test", "Folder test").on_click(cx.listener(|this, _, _, cx| {
                    let Some(folder) = this.folder.clone() else {
                        return this.report("pick a folder first", cx);
                    };
                    Self::run(cx, "folder test", async move {
                        let id = folder.id.as_str();
                        folders::create_dir(id, "mobl-lab/sub", true).await?;
                        folders::write_file(
                            id,
                            "mobl-lab/sub/hello.txt",
                            "héllo 日本".as_bytes(),
                            true,
                        )
                        .await?;
                        let exists = folders::exists(id, "mobl-lab/sub/hello.txt").await?;
                        let text = String::from_utf8(
                            folders::read_file(id, "mobl-lab/sub/hello.txt").await?,
                        )?;
                        let entries = folders::read_dir(id, "mobl-lab").await?;
                        folders::remove_dir(id, "mobl-lab", true).await?;
                        let gone = !folders::exists(id, "mobl-lab").await?;
                        Ok((exists, text, entries, gone))
                    });
                })),
            )
    }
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
            .child(self.services(window, cx))
            .child(self.features(window, cx))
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
