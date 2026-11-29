use super::section_label;
use crate::sample::TAGS;
use gpui::{AppContext as _, Context, Entity, IntoElement, Render, SharedString, Window, div, prelude::*};
use gpui_elements::editable_text::{EditableTextState, StringStorage};
use ui::{Button, Dialog, DialogAction, Icon, Layout, Tag, TextInput, Theme, Variant};

struct ManageTags {
    active: Vec<SharedString>,
    all: Vec<SharedString>,
    adding: bool,
    input: Entity<EditableTextState>,
}

impl ManageTags {
    fn toggle(&mut self, tag: &SharedString, cx: &mut Context<Self>) {
        match self.active.iter().position(|t| t == tag) {
            Some(i) => {
                self.active.remove(i);
            }
            None => self.active.push(tag.clone()),
        }
        cx.notify();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).as_str().trim().trim_start_matches('#').to_ascii_lowercase();
        if !text.is_empty() {
            let tag = SharedString::from(text);
            if !self.all.contains(&tag) {
                self.all.push(tag.clone());
            }
            if !self.active.contains(&tag) {
                self.active.push(tag);
            }
        }
        self.input.update(cx, |s, cx| s.emplace("", cx));
        self.adding = false;
        cx.notify();
    }
}

impl Render for ManageTags {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let chips = |tags: Vec<&SharedString>, on: bool, cx: &mut Context<Self>| {
            let prefix = if on { "active" } else { "available" };
            div().flex().flex_wrap().gap(sp.sm).children(tags.into_iter().map(|t| {
                let tag = t.clone();
                Tag::new(format!("dialogs.tags.{prefix}.{t}"), format!("#{t}"))
                    .selected(on)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&tag, cx)))
            }))
        };
        let active = chips(self.active.iter().collect(), true, cx);
        let unused: Vec<&SharedString> = self.all.iter().filter(|t| !self.active.contains(t)).collect();
        let available = chips(unused.clone(), false, cx);
        let create = if self.adding {
            div()
                .flex()
                .items_center()
                .gap(sp.sm)
                .child(div().flex_1().child(TextInput::new("dialogs.tags.new", "Tag name").placeholder("Tag name...").state(self.input.clone())))
                .child(Button::new("dialogs.tags.add", "Add").on_click(cx.listener(|this, _, _, cx| this.create(cx))))
        } else {
            div().child(
                Button::new("dialogs.tags.create", "Create new tag")
                    .variant(Variant::Ghost)
                    .icon(Icon::Plus)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.adding = true;
                        cx.notify();
                    })),
            )
        };
        div()
            .flex()
            .flex_col()
            .gap(sp.lg)
            .child(
                div().flex().flex_col().gap(sp.sm).child(section_label(&th, "Active Tags")).child(if self.active.is_empty() {
                    th.text(div().italic(), &th.recipes.dialog.description).child("No tags yet").into_any_element()
                } else {
                    active.into_any_element()
                }),
            )
            .when(!unused.is_empty(), |e| e.child(div().flex().flex_col().gap(sp.sm).child(section_label(&th, "Available")).child(available)))
            .child(create)
    }
}

pub fn manage_tags(name: &str, tags: &[usize], window: &mut gpui::Window, cx: &mut gpui::App) {
    let active: Vec<SharedString> = tags.iter().map(|&t| SharedString::new_static(TAGS[t])).collect();
    let all = TAGS.iter().map(|t| SharedString::new_static(t)).collect();
    let input = cx.new(|cx| EditableTextState::new(StringStorage::default(), cx));
    let view = cx.new(|_| ManageTags { active, all, adding: false, input });
    Dialog::new("library.tags-dialog", "Manage Tags")
        .description(format!("Tags on {name}"))
        .body(move |_, _| view.clone().into_any_element())
        .open(window, cx);
}

pub fn new_tag(window: &mut gpui::Window, cx: &mut gpui::App) {
    Dialog::new("library.new-tag", "New tag")
        .body(|_, _| TextInput::new("library.new-tag.name", "Tag name").placeholder("Tag name...").into_any_element())
        .actions(vec![DialogAction::new("cancel", "Cancel").variant(Variant::Secondary), DialogAction::new("create", "Create")])
        .open(window, cx);
}

pub fn delete_tag(tag: &str, count: usize, window: &mut gpui::Window, cx: &mut gpui::App) {
    let items = if count == 1 { "item" } else { "items" };
    Dialog::new("library.delete-tag", "Delete used tag?")
        .description(format!(
            "#{tag} is used by {count} {items}. Deleting it will also remove matching child tags from those items."
        ))
        .alert()
        .actions(vec![
            DialogAction::new("cancel", "Cancel").variant(Variant::Secondary),
            DialogAction::new("delete", "Delete tag").variant(Variant::Destructive),
        ])
        .open(window, cx);
}
