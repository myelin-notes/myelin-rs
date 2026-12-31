use std::collections::HashSet;

use gpui::{
    App, Context, Div, Entity, EventEmitter, Focusable as _, KeyDownEvent, Stateful, Task,
    Window, prelude::*,
};
use gpui_elements::editable_text::{
    EditableTextState, StringStorage,
    actions::{Enter, Escape},
    text_input,
};
use myelin_core::{
    block::BlockId,
    doc::FlagEdit,
    repository::{FlagRef, new_uuid},
};
use ui::{Layout, Theme};

use super::{FlagError, FlagHost, FlagType, MAX_TYPES, resolve, save_types, types};
use crate::view::CanvasView;

const COLORS: [&str; 7] = [
    "#ef4444", "#f97316", "#eab308", "#22c55e", "#3b82f6", "#a855f7", "#6b7280",
];

/// Adds, names, recolours and deletes flag types, for whatever lists them.
pub struct TypeEditor {
    /// The canvas on screen, whose flags may be saved nowhere.
    canvas: Option<Entity<CanvasView>>,
    /// The type being edited, and the field for its name.
    editing: Option<(String, Entity<EditableTextState>)>,
    removal: Option<Removal>,
}

/// A type whose deletion waits for consent because flags use it.
struct Removal {
    id: String,
    name: String,
    saved: Vec<FlagRef>,
    count: usize,
    /// Cleared to close; the rest stays while the dialog fades.
    open: bool,
}

/// The user finished editing this type, so the keys need somewhere to go.
pub struct Edited(pub String);

impl EventEmitter<Edited> for TypeEditor {}

impl TypeEditor {
    /// For a list away from any canvas.
    pub fn new() -> Self {
        Self::with(None)
    }

    pub(crate) fn on(canvas: Entity<CanvasView>) -> Self {
        Self::with(Some(canvas))
    }

    fn with(canvas: Option<Entity<CanvasView>>) -> Self {
        Self {
            canvas,
            editing: None,
            removal: None,
        }
    }

    pub fn is_editing(&self, id: &str) -> bool {
        self.editing.as_ref().is_some_and(|(of, _)| of == id)
    }

    /// Starts editing a type, with its whole name selected.
    pub fn edit(&mut self, kind: &FlagType, window: &mut Window, cx: &mut Context<Self>) {
        self.settle(cx);
        let name = StringStorage::from(kind.name.as_str());
        let field = cx.new(|cx| EditableTextState::new(name, cx));
        field.update(cx, |s, cx| s.select_document(cx));
        window.focus(&field.focus_handle(cx), cx);
        self.editing = Some((kind.id.clone(), field));
        cx.notify();
    }

    /// Adds a type in an unused colour and starts editing it, unless there are already `MAX_TYPES`. Returns its id.
    pub fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        let mut all = types(cx);
        if all.len() >= MAX_TYPES {
            return None;
        }
        let color = COLORS
            .into_iter()
            .find(|c| all.iter().all(|t| t.color != *c))
            .unwrap_or(COLORS[0]);
        let added = FlagType {
            id: new_uuid(),
            name: ui::t!(cx, canvas.flagTypes.newFlag).to_string(),
            color: color.into(),
        };
        all.push(added.clone());
        save_types(&all, cx);
        self.edit(&added, window, cx);
        Some(added.id)
    }

    /// Keeps what was typed, for when the list goes away.
    pub fn settle(&mut self, cx: &mut Context<Self>) {
        if let Some((id, field)) = self.editing.take() {
            let name = field.read(cx).as_str().trim().to_owned();
            // Deferred because a list settles this as it draws.
            cx.defer(move |cx| rename(&id, name, cx));
            cx.notify();
        }
    }

    /// Ends the editing; without `keep` the name stays as it was.
    pub fn finish(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some((id, _)) = &self.editing else { return };
        cx.emit(Edited(id.clone()));
        if keep {
            self.settle(cx);
        }
        self.editing = None;
        cx.notify();
    }

    /// Drops everything, for when the types are no longer the same ones.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        (self.editing, self.removal) = (None, None);
        cx.notify();
    }

    /// Closes the dialog or ends the editing, if either is going on.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        if self.removal.as_ref().is_some_and(|r| r.open) {
            self.dismiss_removal(cx);
        } else if self.editing.is_some() {
            self.finish(false, cx);
        } else {
            return false;
        }
        true
    }

    /// Deletes a type, asking first if any flags would go with it. It stays if that can't be known, which the user is told.
    pub fn remove(&mut self, id: String, cx: &mut Context<Self>) {
        self.settle(cx);
        let used = saved_users(&id, cx);
        cx.spawn(async move |this, cx| {
            let saved = used.await;
            this.update(cx, |this, cx| match saved {
                Ok(saved) => this.ask_removal(id, saved, cx),
                Err(FlagError::Unreadable(names)) => {
                    let names = names.join(", ");
                    let kept = ui::t!(cx, canvas.flagTypes.kept);
                    let why = ui::t!(cx, canvas.flagTypes.keptDescription, names = names);
                    ui::toast_error(format!("{kept}. {why}"), cx);
                }
                Err(e) => e.show(cx),
            })
            .ok();
        })
        .detach();
    }

    fn ask_removal(&mut self, id: String, saved: Vec<FlagRef>, cx: &mut Context<Self>) {
        let Some(kind) = types(cx).into_iter().find(|t| t.id == id) else {
            return;
        };
        let mut open = self.on_canvas(&id, cx);
        for flag in &saved {
            open.remove(&flag.id);
        }
        let count = saved.len() + open.len();
        if count == 0 {
            return drop_type(&id, cx);
        }
        self.removal = Some(Removal {
            id,
            name: kind.name,
            saved,
            count,
            open: true,
        });
        cx.notify();
    }

    fn dismiss_removal(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = &mut self.removal {
            r.open = false;
            cx.notify();
        }
    }

    fn confirm_removal(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.removal.as_mut().filter(|r| r.open) else {
            return;
        };
        r.open = false;
        let (id, saved) = (r.id.clone(), r.saved.clone());
        cx.notify();
        let removed = match cx.try_global::<FlagHost>().copied() {
            Some(host) => (host.remove)(saved, cx),
            None => Task::ready(Ok(())),
        };
        // Goes on without the list, or the type would outlive its flags.
        cx.spawn(async move |this, cx| {
            let removed = removed.await;
            this.update(cx, |this, cx| {
                if removed.is_ok() {
                    this.remove_on_canvas(&id, cx);
                }
            })
            .ok();
            cx.update(|cx| match removed {
                Ok(()) => drop_type(&id, cx),
                Err(e) => e.show(cx),
            });
        })
        .detach();
    }

    /// Flags of the canvas that resolve to type `id`.
    fn on_canvas(&self, id: &str, cx: &App) -> HashSet<BlockId> {
        let Some(canvas) = &self.canvas else {
            return HashSet::new();
        };
        let types = types(cx);
        let flags = canvas.read(cx).doc.flag_blocks();
        flags
            .filter(|(_, of, _)| resolve(&types, of).is_some_and(|t| t.id == id))
            .map(|(block, ..)| block)
            .collect()
    }

    fn remove_on_canvas(&self, id: &str, cx: &mut App) {
        let gone = self.on_canvas(id, cx);
        if let Some(canvas) = &self.canvas {
            canvas.update(cx, |c, cx| {
                c.doc.edit_flags(&gone, &FlagEdit::Remove);
                cx.notify();
            });
        }
    }

    /// The field for the name of the type being edited.
    pub fn field(&self, th: &Theme, cx: &App) -> Option<impl IntoElement + use<>> {
        let (_, field) = self.editing.as_ref()?;
        let p = &th.tokens.palette;
        Some(
            text_input("flag-type-name")
                .state(field.downgrade())
                .placeholder(ui::t!(cx, canvas.flagTypes.name))
                .placeholder_color(p.muted)
                .caret_color(th.recipes.field.caret)
                .selection_color(th.recipes.field.selection)
                .whitespace_nowrap()
                .w_full(),
        )
    }
}

impl Default for TypeEditor {
    fn default() -> Self {
        Self::new()
    }
}

/// Makes Enter anywhere in `el` keep the name being typed, and Escape discard it.
pub fn editing_keys<E: InteractiveElement>(el: E, editor: &Entity<TypeEditor>) -> E {
    let finish = |keep| {
        let editor = editor.clone();
        move |cx: &mut App| {
            cx.stop_propagation();
            editor.update(cx, |t, cx| t.finish(keep, cx));
        }
    };
    let (enter, escape, key) = (finish(true), finish(false), finish(false));
    el.capture_action(move |_: &Enter, _, cx| enter(cx))
        .capture_action(move |_: &Escape, _, cx| escape(cx))
        // Outside the field it is only a key.
        .on_key_down(move |e: &KeyDownEvent, _, cx| {
            if e.keystroke.key == "escape" {
                key(cx);
            }
        })
}

/// The colours a type can have.
pub fn swatches(
    kind: &FlagType,
    th: &Theme,
    layout: Layout,
) -> impl Iterator<Item = Stateful<Div>> {
    COLORS.into_iter().enumerate().map(move |(i, hex)| {
        let rgb = ui::color_picker::parse_hex(hex).unwrap_or_default();
        let id = kind.id.clone();
        ui::controls::swatch(
            ("flag-color", i),
            hex,
            ui::color_picker::srgb(rgb),
            kind.color == hex,
            th,
            layout,
        )
        .on_click(move |_, _, cx| recolor(&id, hex, cx))
    })
}

/// Asks before deleting a type that flags use, while there is one to ask about.
pub fn removal_modal(
    editor: &Entity<TypeEditor>,
    th: &Theme,
    layout: Layout,
    window: &mut Window,
    cx: &App,
) -> Option<Stateful<Div>> {
    let r = editor.read(cx).removal.as_ref()?;
    let (dismissed, confirmed) = (editor.clone(), editor.clone());
    ui::controls::confirm_modal(
        th,
        layout,
        "flag-type-remove",
        r.open,
        ui::t!(cx, canvas.flagTypes.removeTitle, name = r.name),
        ui::t!(cx, canvas.flagTypes.removeConfirm),
        ui::t!(cx, canvas.flagTypes.removeDescription, count = r.count),
        move |_, cx| dismissed.update(cx, |t, cx| t.dismiss_removal(cx)),
        move |_, cx| confirmed.update(cx, |t, cx| t.confirm_removal(cx)),
        window,
        cx,
    )
}

/// Keeps the old name if the new one is blank.
fn rename(id: &str, name: String, cx: &mut App) {
    let mut types = types(cx);
    if let Some(t) = types.iter_mut().find(|t| t.id == id)
        && !name.is_empty()
        && name != t.name
    {
        t.name = name;
        save_types(&types, cx);
    }
}

fn recolor(id: &str, color: &str, cx: &mut App) {
    let mut types = types(cx);
    if let Some(t) = types.iter_mut().find(|t| t.id == id) {
        t.color = color.into();
        save_types(&types, cx);
    }
}

fn drop_type(id: &str, cx: &mut App) {
    let mut types = types(cx);
    types.retain(|t| t.id != id);
    save_types(&types, cx);
}

/// The saved flags that deleting type `id` takes with it.
fn saved_users(id: &str, cx: &mut App) -> Task<Result<Vec<FlagRef>, FlagError>> {
    let Some(host) = cx.try_global::<FlagHost>().copied() else {
        return Task::ready(Ok(Vec::new()));
    };
    let (types, id) = (types(cx), id.to_owned());
    let test = move |of: &str| resolve(&types, of).is_some_and(|t| t.id == id);
    (host.used)(Box::new(test), cx)
}
