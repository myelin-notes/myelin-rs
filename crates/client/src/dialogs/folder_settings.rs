use super::section_label;
use crate::library::TEMPLATES;
use gpui::{AppContext as _, Context, Entity, IntoElement, Render, Window, div, prelude::*};
use gpui_elements::editable_text::{EditableTextState, StringStorage};
use ui::{Layout, RadioGroup, Segmented, Tag, TextInput, Theme};

const TOKENS: &[(&str, &str)] = &[
    ("{date}", "November 29, 2026"),
    ("{date:short}", "11/29/26"),
    ("{date:full}", "Sunday, November 29, 2026"),
    ("{time}", "9:41 AM"),
    ("{weekday}", "Sunday"),
];

fn preview(pattern: &str) -> String {
    TOKENS.iter().fold(pattern.to_string(), |s, (t, v)| s.replace(t, v))
}

struct FolderSettings {
    mode: usize,
    pattern: Entity<EditableTextState>,
}

impl Render for FolderSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let mut templates = RadioGroup::new("dialogs.folder.template", "Default template").option("dialogs.folder.template.none", "None");
        for t in TEMPLATES {
            templates = templates.option(format!("dialogs.folder.template.{}", t.to_ascii_lowercase().replace(' ', "-")), *t);
        }
        let mut col = div()
            .flex()
            .flex_col()
            .gap(sp.lg)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp.sm)
                    .child(section_label(&th, "Default template"))
                    .child(templates)
                    .child(th.text(div(), &th.recipes.menu.shortcut).child("Plain “New canvas” in this folder uses the default template.")),
            )
            .child(
                div().flex().flex_col().gap(sp.sm).child(section_label(&th, "New canvas name")).child(
                    Segmented::new("dialogs.folder.rule", "New canvas name")
                        .option("dialogs.folder.rule.none", "None")
                        .option("dialogs.folder.rule.custom", "Custom")
                        .option("dialogs.folder.rule.inherit", "Inherit from parent")
                        .fill()
                        .selected(self.mode)
                        .on_change({
                            let me = cx.entity();
                            move |i, _, cx| me.update(cx, |this, cx| {
                                this.mode = i;
                                cx.notify();
                            })
                        }),
                ),
            );
        if self.mode == 1 {
            let text = self.pattern.read(cx).as_str().to_string();
            let pattern = self.pattern.clone();
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp.sm)
                    .child(TextInput::new("dialogs.folder.pattern", "Name pattern").placeholder("{date} - ").state(self.pattern.clone()))
                    .child(div().flex().flex_wrap().gap(sp.sm).children(TOKENS.iter().map(|(t, _)| {
                        let pattern = pattern.clone();
                        Tag::new(format!("dialogs.folder.token.{}", t.trim_matches(|c| c == '{' || c == '}').replace(':', "-")), *t)
                            .on_click(move |_, _, cx| pattern.update(cx, |s, cx| {
                                let next = format!("{}{t}", s.as_str());
                                s.emplace(&next, cx);
                            }))
                    })))
                    .child(th.text(div().truncate(), &th.recipes.menu.shortcut).child(format!("Preview: {}", preview(&text)))),
            );
        }
        col
    }
}

pub fn folder_settings(window: &mut Window, cx: &mut gpui::App) {
    let pattern = cx.new(|cx| EditableTextState::new(StringStorage::default(), cx));
    let view = cx.new(|_| FolderSettings { mode: 0, pattern });
    ui::Dialog::new("library.folder-settings", "Folder settings")
        .body(move |_, _| view.clone().into_any_element())
        .actions(vec![ui::DialogAction::new("save", "Save")])
        .open(window, cx);
}
