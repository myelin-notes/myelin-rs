use gpui::{App, IntoElement, ParentElement, Styled, Window};
use ui::{Dialog, DialogAction, Layout, Theme, Variant, DetailRow, scroll_area};

use super::sample::VERSIONS;

/// Opens the version history dialog for the open canvas.
pub fn open(window: &mut Window, cx: &mut App) {
    Dialog::new("canvas.versions", "Version History")
        .description("Previous versions of L07 Substitution")
        .body(|window, cx| {
            let th = Theme::get(cx);
            let sp = th.space(Layout::get(cx));
            let picked = window.use_keyed_state("canvas.versions.picked", cx, |_, _| 0usize);
            let cur = *picked.read(cx);
            let mut list = scroll_area("canvas.versions.list").max_h(th.recipes.dialog.width).flex().flex_col().gap(sp.xs);
            for (i, v) in VERSIONS.iter().enumerate() {
                let picked = picked.clone();
                list = list.child(DetailRow::new(v.id, v.when).description(v.size).selected(i == cur).on_click(move |_, _, cx| {
                    picked.update(cx, |p, cx| {
                        *p = i;
                        cx.notify();
                    })
                }));
            }
            list.into_any_element()
        })
        .actions(vec![DialogAction::new("cancel", "Cancel").variant(Variant::Outline), DialogAction::new("restore", "Restore")])
        .open(window, cx);
}
