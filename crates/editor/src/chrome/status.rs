use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, prelude::*};
use ui::{Button, DetailRow, Icon, IconButton, Layout, Popover, Size, Theme, Toolbar, Variant, section_label};

use super::{kit, sample};

pub struct StatusBar {
    zoom: u32,
    locked: bool,
}

impl StatusBar {
    pub fn new() -> Self {
        Self { zoom: 100, locked: false }
    }

    pub fn set_zoom(&mut self, zoom: u32, cx: &mut Context<Self>) {
        self.zoom = zoom;
        cx.notify();
    }
}

fn text_popover() -> Popover {
    Popover::new("canvas.status.recognized.popover", "Recognized handwriting", |_, cx| {
        let th = Theme::get(cx);
        let mut col = div().flex().flex_col().min_w(th.recipes.menu.min_width * 1.5).child(section_label("Recognized handwriting", &th));
        for (i, t) in sample::RECOGNIZED_TEXT.iter().enumerate() {
            col = col.child(DetailRow::new(format!("canvas.status.recognized.{i}"), *t));
        }
        kit::frame(false, &"canvas.status.recognized.popover".into(), "Recognized handwriting", col, cx)
    })
}

fn peer_popover() -> Popover {
    Popover::new("canvas.status.peers.popover", "Peer Sync", |_, cx| {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let line = |k: &'static str, v: &'static str| div().flex().justify_between().gap(sp.lg).child(th.text(div(), &th.recipes.menu.shortcut).child(k)).child(v);
        let mut col = div()
            .flex()
            .flex_col()
            .gap(sp.sm)
            .min_w(th.recipes.menu.min_width * 1.5)
            .child(section_label("Peer Sync", &th))
            .child(line("Sync", "Idle"))
            .child(line("Local peer", "Owner device"))
            .child(line("Writer", "Writer active"))
            .child(line("Repository", "Local only"))
            .child(section_label("Remote peers", &th));
        for p in sample::PEERS {
            col = col.child(DetailRow::new(format!("canvas.status.peer.{}", p.name.to_lowercase().replace(' ', "-")), p.name).description(p.mode));
        }
        kit::frame(false, &"canvas.status.peers.popover".into(), "Peer Sync", col, cx)
    })
}

impl Render for StatusBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let sp = th.space(layout);
        let mut bar = Toolbar::new("canvas.status", "Canvas status")
            .child(IconButton::new("canvas.status.fit", Icon::Crosshair, "Fit content in viewport").size(Size::Sm))
            .child(
                IconButton::new("canvas.status.lock", if self.locked { Icon::Lock } else { Icon::LockOpen }, if self.locked { "Unlock zoom" } else { "Lock zoom" })
                    .size(Size::Sm)
                    .selected(self.locked)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.locked = !this.locked;
                        cx.notify();
                    })),
            )
            .child(th.text(div().px(sp.sm).min_w(sp.xl * 2.), &th.recipes.menu.shortcut).child(format!("{}%", self.zoom)));
        if cfg!(debug_assertions) {
            bar = bar
                .child(IconButton::new("canvas.status.thumbnail", Icon::ImageDown, "Regenerate thumbnail").size(Size::Sm))
                .child(text_popover().trigger(
                    Button::new("canvas.status.recognized", "Show recognized handwriting").icon_only(Icon::ScanText).variant(Variant::Ghost).size(Size::Sm),
                    window,
                    cx,
                ))
                .child(peer_popover().trigger(Button::new("canvas.status.peers", "Peer Sync").icon_only(Icon::Network).variant(Variant::Ghost).size(Size::Sm), window, cx));
        }
        let at = div().absolute().right(sp.lg).occlude().child(bar);
        div().relative().size_full().child(if layout.compact() { at.top(sp.lg) } else { at.bottom(sp.lg) })
    }
}
