use crate::sample;
use gpui::{AppContext as _, Context, IntoElement, Render, Window, div, px, prelude::*};
use ui::{Dialog, DialogAction, Icon, IconButton, Layout, ListRow, Theme, scroll_area};

struct MoveItem {
    path: Vec<usize>,
    skip: Option<usize>,
}

impl Render for MoveItem {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let lib = sample::library();
        let here = self.path.last().copied();
        let title = here.map_or("Workspace", |i| lib.folders[i].name);
        let rows = lib.folders.iter().enumerate().filter(|(i, f)| f.parent == here && Some(*i) != self.skip).map(|(i, f)| {
            ListRow::new(format!("dialogs.move.{}", f.id), f.name).icon(Icon::Folder).on_click(cx.listener(move |this, _, _, cx| {
                this.path.push(i);
                cx.notify();
            }))
        });
        div()
            .flex()
            .flex_col()
            .gap(sp.md)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp.sm)
                    .child(IconButton::new("dialogs.move.back", Icon::ChevronLeft, "Back").disabled(self.path.is_empty()).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.path.pop();
                            cx.notify();
                        },
                    )))
                    .child(div().truncate().child(title)),
            )
            .child(scroll_area("dialogs.move.list").max_h(px(288.)).min_h(px(96.)).children(rows))
    }
}

pub fn move_item(skip: Option<usize>, window: &mut Window, cx: &mut gpui::App) {
    let view = cx.new(|_| MoveItem { path: Vec::new(), skip });
    Dialog::new("library.move-dialog", "Move to…")
        .body(move |_, _| view.clone().into_any_element())
        .actions(vec![DialogAction::new("cancel", "Cancel").variant(ui::Variant::Secondary), DialogAction::new("here", "Move here")])
        .open(window, cx);
}
