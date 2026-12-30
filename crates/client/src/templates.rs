//! What the fields of a template stand for, the bar that inserts them, and `.myelin-template` files.

use std::{io, path::Path, sync::Mutex};

use chrono::{Local, NaiveDateTime};
use gpui::{
    App, ClipboardItem, Context, IntoElement, Keystroke, Render, Role, SharedString, Window,
    div, prelude::*, px,
};
use myelin_core::{
    doc::Document,
    repository::{FsStorage, Node, Repository, library::is_templates_root, note_json},
};
use ui::{Theme, icons};

use crate::dates;

pub const EXTENSION: &str = ".myelin-template";

pub const FIELDS: [&str; 7] = [
    "title",
    "folder",
    "date",
    "date:short",
    "date:full",
    "time",
    "weekday",
];

/// `folder` is the containing folder's name, empty at the library's root.
pub fn field(
    name: &str,
    title: &str,
    folder: &str,
    at: NaiveDateTime,
    locale: &str,
) -> Option<String> {
    Some(match name {
        "title" => title.into(),
        "folder" => folder.into(),
        "date" => dates::long(at, locale),
        "date:short" => dates::short(at, locale),
        "date:full" => dates::full(at, locale),
        "time" => dates::time(at, locale),
        "weekday" => dates::weekday(at, locale).into(),
        _ => return None,
    })
}

/// What a note's fields become besides its own names, fixed when its name is.
pub(crate) struct Filler {
    at: NaiveDateTime,
    locale: &'static str,
}

impl Filler {
    pub(crate) fn now(cx: &App) -> Self {
        Self {
            at: Local::now().naive_local(),
            locale: ui::i18n::locale(cx),
        }
    }

    /// Fills the fields of a note called `title` in `folder`, and says whether it had any. A
    /// template keeps its own.
    pub(crate) fn fill(&self, doc: &mut Document, title: &str, folder: Option<&Node>) -> bool {
        if folder.is_some_and(is_templates_root) {
            return false;
        }
        let folder = folder.map_or("", |f| &f.name);
        doc.fill_fields(|name| field(name, title, folder, self.at, self.locale)) > 0
    }
}

struct Media<'a>(Mutex<&'a mut Repository<FsStorage>>);

impl migrate::Media for Media<'_> {
    fn read(&self, digest: &str) -> io::Result<Option<Vec<u8>>> {
        let found = self.0.lock().unwrap().read_media(digest)?;
        Ok(found.map(|b| b.to_vec()))
    }
}

/// The name and canvas in a template file, which an older app may have written.
pub(crate) fn read(
    path: &Path,
    repository: &mut Repository<FsStorage>,
) -> io::Result<(String, Document)> {
    let note: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
    let doc = match note["version"].as_u64() {
        Some(1) => migrate::from_json(&note, &Media(Mutex::new(repository)))
            .map_err(io::Error::other)?,
        _ => note_json::read(&note)?,
    };
    let name = note["name"].as_str().map(str::trim);
    let name = name.filter(|n| !n.is_empty()).map(str::to_owned);
    let file = || {
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let mut stem = file.strip_suffix(EXTENSION).unwrap_or(&file);
        // Android's picker copies files as `0-Name`, `1-Name`, ...
        if cfg!(target_os = "android") {
            stem = stem.split_once('-').map_or(stem, |(_, name)| name);
        }
        stem.to_owned()
    };
    Ok((name.unwrap_or_else(file), doc))
}

struct FieldTip {
    /// What the field would become now; a template's own folder says nothing.
    example: Option<SharedString>,
}

impl Render for FieldTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        th.look(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .max_w(px(260.))
                .px(px(10.))
                .py(px(6.)),
            &th.recipes.tooltip.look,
        )
        .children(self.example.clone().map(|e| div().child(e)))
        .child(
            div()
                .opacity(0.8)
                .child(ui::t!(cx, library.templates.fieldHint)),
        )
    }
}

/// Types `{name}` where the caret is, or copies it when nothing is being edited.
fn insert(name: &'static str, window: &mut Window, cx: &mut App) {
    // After this click, whose handling a nested event would disturb.
    window.defer(cx, move |window, cx| {
        let token = format!("{{{name}}}");
        let typed = Keystroke {
            key_char: Some(token.clone()),
            ..Keystroke::default()
        };
        if !window.dispatch_keystroke(typed, cx) {
            let text = ui::t!(cx, library.templates.fieldCopied, token = token);
            cx.write_to_clipboard(ClipboardItem::new_string(token));
            ui::toast(text, icons::COPY, cx);
        }
    });
}

/// Shown over an open template called `title`.
pub(crate) fn fields_bar(title: SharedString, th: &Theme, cx: &App) -> impl IntoElement {
    let p = &th.tokens.palette;
    let label = ui::t!(cx, library.templates.fieldsLabel);
    let caption = th
        .text(div().flex_none(), &th.recipes.text.eyebrow)
        .child(SharedString::from(label.to_uppercase()));
    let fields = FIELDS.map(|name| {
        let id = SharedString::from(format!("template-field-{}", name.replace(':', "-")));
        let token = SharedString::from(format!("{{{name}}}"));
        let title = title.clone();
        let button = ui::named(div(), Role::Button, id.clone(), token.clone());
        th.text(ui::focusable(button, th), &th.recipes.text.mono)
            .track_focus(&ui::focus_handle(&id.into(), cx))
            .flex_none()
            .text_size(px(12.))
            .rounded(px(6.))
            .px(px(8.))
            .py(px(4.))
            .bg(p.surface)
            .text_color(p.fg_soft)
            .hover_style(|s| s.text_color(p.fg))
            .cursor_pointer()
            .child(token)
            .tooltip(move |_, cx| {
                let now = Local::now().naive_local();
                let example = (name != "folder")
                    .then(|| field(name, &title, "", now, ui::i18n::locale(cx)))
                    .flatten()
                    .map(Into::into);
                cx.new(|_| FieldTip { example }).into()
            })
            .on_click(move |_, window, cx| insert(name, window, cx))
    });
    ui::named(ui::float(th), Role::Toolbar, "template-fields", label)
        .flex()
        .items_center()
        .gap(px(6.))
        .min_w_0()
        .max_w_full()
        .overflow_x_scroll()
        .px(px(12.))
        .py(px(8.))
        .child(caption)
        .children(fields)
}
