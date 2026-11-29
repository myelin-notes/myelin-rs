use gpui::{AnyElement, Context, IntoElement, ParentElement, InteractiveElement, Styled, Window, div};
use ui::{
    Button, Chip, DetailRow, Icon, IconButton, Layout, Popover, Segmented, Size, Swatch, Theme, Toolbar, Variant, highlighted, scroll_area, section_label,
};

use super::{Chrome, kit, sample};

fn flags_popover() -> Popover {
    Popover::new("canvas.title.flags.popover", "Flags", |_, cx| {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let mut body = scroll_area("canvas.title.flags.list").max_h(th.recipes.dialog.width).flex().flex_col().gap(sp.md).min_w(th.recipes.menu.min_width * 2.);
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(sp.xs)
                .child(div().flex_1().child(section_label("Flags", &th)))
                .child(IconButton::new("canvas.title.flags.previous", Icon::ChevronUp, "Previous flag").size(Size::Sm))
                .child(IconButton::new("canvas.title.flags.next", Icon::ChevronDown, "Next flag").size(Size::Sm)),
        );
        for (k, kind) in sample::FLAG_TYPES.iter().enumerate() {
            let flags: Vec<_> = sample::FLAGS.iter().filter(|f| f.kind == k).collect();
            if flags.is_empty() {
                continue;
            }
            let mut group = div().flex().flex_col().child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp.sm)
                    .px(sp.md)
                    .child(ui::icon(Icon::Flag).size(sp.icon_sm).text_color(sample::hsla(kind.color)))
                    .child(div().flex_1().child(kind.name))
                    .child(Chip::new(flags.len().to_string())),
            );
            for f in flags {
                group = group.child(DetailRow::new(f.id, if f.label.is_empty() { "Flag" } else { f.label }));
            }
            body = body.child(group);
        }
        kit::frame(false, &"canvas.title.flags.popover".into(), "Flags", body, cx)
    })
}

fn backlinks_popover() -> Popover {
    Popover::new("canvas.title.backlinks.popover", "Backlinks", |_, cx| {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let mut body = scroll_area("canvas.title.backlinks.list").max_h(th.recipes.dialog.width).flex().flex_col().gap(sp.xs).min_w(th.recipes.menu.min_width * 2.);
        body = body.child(
            div().flex().items_center().gap(sp.sm).child(div().flex_1().child(section_label("Linked mentions", &th))).child(Chip::new(sample::BACKLINKS.len().to_string())),
        );
        for b in sample::BACKLINKS {
            let hit = b.snippet.to_lowercase().find(&sample::BACKLINK_TITLE.to_lowercase()).map(|s| s..s + sample::BACKLINK_TITLE.len());
            let hits: Vec<_> = hit.into_iter().collect();
            let text = div()
                .flex()
                .flex_col()
                .child(highlighted(b.snippet, &hits, &th))
                .child(th.text(div(), &th.recipes.menu.shortcut).italic().child(format!("— {}", b.source)));
            body = body.child(DetailRow::new(b.id, b.source).body(text));
        }
        kit::frame(false, &"canvas.title.backlinks.popover".into(), "Backlinks", body, cx)
    })
}

fn style_popover() -> Popover {
    Popover::new("canvas.title.style.popover", "Canvas style", |_, cx| {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let mut pattern = Segmented::new("canvas.style.pattern", "Pattern").fill();
        for p in ["Grid", "Dots", "Blank", "Lines", "Image"] {
            pattern = pattern.option(format!("canvas.style.pattern.{}", p.to_lowercase()), p);
        }
        let mut swatches = div().flex().flex_wrap().gap(sp.sm);
        for (i, c) in sample::TEXT_COLORS.iter().enumerate() {
            swatches = swatches.child(Swatch::new(format!("canvas.style.pattern-color.{i}"), "Pattern color", *c).large());
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(sp.lg)
            .w(th.recipes.dialog.width)
            .max_w_full()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().flex().flex_col().child("Canvas style").child(th.text(div(), &th.recipes.menu.shortcut).child("Following the default from Settings. Any change here applies to this canvas only.")))
                    .child(Button::new("canvas.style.reset", "Use default").variant(Variant::Link).size(Size::Sm)),
            )
            .child(kit::labelled("Pattern", &th, pattern))
            .child(kit::labelled(
                "Background color",
                &th,
                Segmented::new("canvas.style.background", "Background color").option("canvas.style.background.theme", "Default").option("canvas.style.background.custom", "Custom"),
            ))
            .child(kit::labelled("Pattern color", &th, swatches));
        kit::frame(false, &"canvas.title.style.popover".into(), "Canvas style", body, cx)
    })
}

impl Chrome {
    pub(super) fn title_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let icon = |id: &'static str, i: Icon, label: &'static str, keys: Option<&'static str>| {
            let b = IconButton::new(format!("canvas.title.{id}"), i, label).size(Size::Sm);
            match keys {
                Some(k) => b.shortcut(k),
                None => b,
            }
        };
        div().occlude().child(Toolbar::new("canvas.title", "Canvas actions")
            .child(icon("find", Icon::Search, "Find in canvas", Some(FIND)).on_click(cx.listener(|this, _, _, cx| this.open_search(cx))))
            .child(icon("undo", Icon::Undo2, "Undo", Some(UNDO)))
            .child(icon("redo", Icon::Redo2, "Redo", Some(REDO)))
            .child(icon("export", Icon::Download, "Export canvas as PDF", None).on_click(|_, w, cx| super::dialogs::export(w, cx)))
            .child(style_popover().trigger(Button::new("canvas.title.style", "Canvas style").icon_only(Icon::Palette).variant(Variant::Ghost).size(Size::Sm), window, cx))
            .child(icon("history", Icon::History, "Version History", None).on_click(|_, w, cx| super::version_history::open(w, cx)))
            .child(flags_popover().trigger(
                Button::new("canvas.title.flags", "Flags").icon(Icon::Flag).variant(Variant::Ghost).size(Size::Sm).tooltip("Flags"),
                window,
                cx,
            ))
            .child(backlinks_popover().trigger(
                Button::new("canvas.title.backlinks", "Backlinks").icon(Icon::Link2).variant(Variant::Ghost).size(Size::Sm).tooltip("Backlinks"),
                window,
                cx,
            ))
            ).into_any_element()
    }
}

const FIND: &str = if cfg!(target_os = "macos") { "⌘F" } else { "Ctrl+F" };
const UNDO: &str = if cfg!(target_os = "macos") { "⌘Z" } else { "Ctrl+Z" };
const REDO: &str = if cfg!(target_os = "macos") { "⇧⌘Z" } else { "Ctrl+Shift+Z" };
