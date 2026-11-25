mod lab;

use std::sync::Mutex;

use futures::channel::mpsc::UnboundedSender;

use futures::StreamExt;

use gpui::{
    App, Bounds, Context, Entity, FontWeight, Pixels, QuitMode, Window, WindowBounds, WindowInsets,
    WindowOptions, colors::Colors, div, prelude::*, px, rems, size,
};

use gpui_elements::editable_text::actions::{DEFAULT_INPUT_CONTEXT, default_bindings};
use lab::InputLab;

/// Layout tier picked from the window width on every render.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Breakpoint {
    Compact,
    Medium,
    Wide,
}

impl Breakpoint {
    fn from_width(width: Pixels) -> Self {
        if width < px(640.) {
            Self::Compact
        } else if width < px(1024.) {
            Self::Medium
        } else {
            Self::Wide
        }
    }

    fn columns(self) -> u16 {
        match self {
            Self::Compact => 1,
            Self::Medium => 2,
            Self::Wide => 3,
        }
    }
}

struct Client {
    lab: Entity<InputLab>,
    /// Keeps content clear of the status bar, notch, home indicator and soft keyboard.
    insets: WindowInsets,
}

impl Client {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut insets = mobl_adapter::insets::subscribe();
        cx.spawn(async move |this, cx| {
            while let Some(insets) = insets.next().await {
                let updated = this.update(cx, |this, cx| {
                    this.insets = insets;
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            lab: cx.new(|cx| InputLab::new(window, cx)),
            insets: WindowInsets::default(),
        }
    }
}

impl Render for Client {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let colors = Colors::for_appearance(window);
        let viewport = window.viewport_size();
        let bp = Breakpoint::from_width(viewport.width);

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .h(rems(3.))
            .px_4()
            .border_b_1()
            .border_color(colors.separator)
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Myelin"))
            .child(div().text_xs().text_color(colors.disabled).child(format!(
                "{bp:?} · {:.0}×{:.0}",
                viewport.width.as_f32(),
                viewport.height.as_f32()
            )));

        // Sidebar only on wide windows; compact/medium get the full width for content.
        let sidebar = div()
            .w(px(220.))
            .flex_shrink_0()
            .p_4()
            .border_r_1()
            .border_color(colors.separator)
            .text_sm()
            .text_color(colors.disabled)
            .child("Sidebar");

        let cards = div()
            .id("cards")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .p(if bp == Breakpoint::Compact {
                rems(0.75)
            } else {
                rems(1.5)
            })
            .flex()
            .flex_col()
            .gap_4()
            .child(self.lab.clone())
            .child(
                div()
                    .grid()
                    .grid_cols(bp.columns())
                    .gap_4()
                    .children((1..=9).map(|i| {
                        div()
                            .h(rems(6.))
                            .p_4()
                            .rounded_lg()
                            .bg(colors.container)
                            .child(format!("Card {i}"))
                    })),
            );

        let inset = self.insets.effective();
        div()
            .size_full()
            .flex()
            .flex_col()
            .pt(inset.top)
            .pr(inset.right)
            .pb(inset.bottom)
            .pl(inset.left)
            .bg(colors.background)
            .text_color(colors.text)
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(bp == Breakpoint::Wide, |row| row.child(sidebar))
                    .child(cards),
            )
    }
}

/// Last deep link the OS opened the app with, shown by the lab.
pub(crate) static OPENED_URL: Mutex<Option<String>> = Mutex::new(None);
/// Pinged on each deep link so the lab repaints; set once the lab exists.
pub(crate) static LINK_OPENED: Mutex<Option<UnboundedSender<()>>> = Mutex::new(None);

/// Desktop `main` and the mobile shells (via `mobl_main`) both start here.
pub fn run() -> gpui::ApplicationHandle {
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let app = gpui_platform::application();
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let app = mobl_adapter::application();

    app.on_open_urls(|urls| {
        *OPENED_URL.lock().unwrap() = urls.into_iter().next();
        if let Some(tx) = &*LINK_OPENED.lock().unwrap() {
            tx.unbounded_send(()).ok();
        }
    });
    app.with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            cx.bind_keys(default_bindings().as_keybindings(Some(DEFAULT_INPUT_CONTEXT)));
            let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(320.), px(240.))),
                    ..Default::default()
                },
                |window, cx| cx.new(|cx| Client::new(window, cx)),
            )
            .unwrap();
            cx.activate(true);
        })
}

#[cfg(any(target_os = "ios", target_os = "android"))]
mobl_adapter::main!(run);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breakpoints() {
        assert_eq!(Breakpoint::from_width(px(320.)), Breakpoint::Compact);
        assert_eq!(Breakpoint::from_width(px(640.)), Breakpoint::Medium);
        assert_eq!(Breakpoint::from_width(px(1023.)), Breakpoint::Medium);
        assert_eq!(Breakpoint::from_width(px(1024.)), Breakpoint::Wide);
    }
}
