use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, prelude::*};
use gpui_elements::editable_text::EditableTextState;
use ui::{Icon, IconButton, Layout, SearchField, Size, Theme};

use super::{Chrome, sample};

const INPUT: &str = "canvas.search.input";

impl Chrome {
    pub(super) fn open_search(&mut self, cx: &mut Context<Self>) {
        self.search = true;
        self.search_at = 1;
        cx.notify();
    }

    fn close_search(&mut self, cx: &mut Context<Self>) {
        self.search = false;
        cx.notify();
    }

    fn step(&mut self, by: isize, total: usize, cx: &mut Context<Self>) {
        if total > 0 {
            self.search_at = (self.search_at as isize - 1 + by).rem_euclid(total as isize) as usize + 1;
            cx.notify();
        }
    }

    pub(super) fn top_stack(&mut self, th: &Theme, presets: AnyElement, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().items_center().gap(th.space(Layout::get(cx)).md);
        if self.search {
            col = col.child(self.search_bar(th, window, cx));
        }
        if let Some(name) = self.template.clone() {
            col = col.child(super::misc::template_bar(&name, th, cx));
        }
        col.child(presets).into_any_element()
    }

    fn search_bar(&mut self, th: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let sp = th.space(Layout::get(cx));
        let text = EditableTextState::use_keyed(INPUT, window, cx).read(cx).as_str().to_owned();
        let total = sample::matches(&text);
        let at = self.search_at.clamp(1, total.max(1));
        let counter = match (text.trim().is_empty(), total) {
            (true, _) => String::new(),
            (false, 0) => "No results".to_owned(),
            _ => format!("{at}/{total}"),
        };
        let color = if !text.trim().is_empty() && total == 0 { th.tokens.palette.destructive_text } else { th.tokens.palette.muted };
        Theme::surface(div().flex().items_center().gap(sp.sm).p(th.recipes.toolbar.pad).occlude(), &th.recipes.toolbar.surface)
            .id("canvas.search")
            .role(gpui::Role::Dialog)
            .aria_label("Find in canvas")
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    this.close_search(cx);
                }
            }))
            .child(div().w(th.recipes.dialog.width / 1.5).child(SearchField::new(INPUT, "Find in canvas").placeholder("Find in canvas")))
            .child(th.text(div().min_w(sp.xl * 2.), &th.recipes.menu.shortcut).text_color(color).child(counter))
            .child(IconButton::new("canvas.search.previous", Icon::ChevronUp, "Previous match").size(Size::Sm).disabled(total == 0).on_click(cx.listener(move |this, _, _, cx| this.step(-1, total, cx))))
            .child(IconButton::new("canvas.search.next", Icon::ChevronDown, "Next match").size(Size::Sm).disabled(total == 0).on_click(cx.listener(move |this, _, _, cx| this.step(1, total, cx))))
            .child(IconButton::new("canvas.search.close", Icon::X, "Clear").size(Size::Sm).on_click(cx.listener(|this, _, _, cx| this.close_search(cx))))
            .into_any_element()
    }
}
