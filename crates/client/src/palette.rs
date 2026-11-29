use crate::{
    nav::{self, Screen},
    sample, search,
};
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement, KeyBinding, ListSizingBehavior, Render, SharedString,
    UniformListScrollHandle, Window, div, prelude::*, px, relative, uniform_list,
};
use gpui_elements::editable_text::{
    EditableTextState, StringStorage,
    actions::{Enter, Escape, NavDown, NavUp},
};
use std::rc::Rc;
use ui::{
    Icon, Kbd, Layout, ResultRow, TextInput, Theme,
    overlay::{self, Kind, Overlay, Place},
};

gpui::actions!(palette, [Open]);

const ID: &str = "palette";
const NOTE_LIMIT: usize = 50;
const RECENT: usize = 6;

pub fn bind(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("cmd-k", Open, None)]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([KeyBinding::new("ctrl-k", Open, None)]);
    cx.on_action(|_: &Open, cx| {
        // the window is leased while a keystroke dispatches, so open on the next tick
        cx.defer(|cx| {
            if let Some(w) = cx.active_window().or_else(|| cx.windows().into_iter().next()) {
                w.update(cx, |_, window, cx| open(window, cx)).ok();
            }
        });
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Commands,
    Notes,
}

#[derive(Clone, Copy)]
enum Run {
    OpenNotes,
    Note,
    Close,
}

struct Row {
    id: SharedString,
    label: SharedString,
    description: SharedString,
    icon: Icon,
    run: Run,
}

struct Command {
    id: &'static str,
    label: &'static str,
    description: &'static str,
    keywords: &'static [&'static str],
    icon: Icon,
    run: Run,
}

const COMMANDS: &[Command] = &[
    Command { id: "open-note", label: "Open note", description: "Jump to a recent or matching canvas", keywords: &["canvas", "file", "recent"], icon: Icon::BookOpen, run: Run::OpenNotes },
    Command { id: "create-note", label: "Create note", description: "Start a new canvas in the library root", keywords: &["new", "canvas"], icon: Icon::Plus, run: Run::Close },
    Command { id: "import-markdown", label: "Import Markdown", description: "Create a canvas from a Markdown file", keywords: &["markdown", "md", "file"], icon: Icon::FileText, run: Run::Close },
];

pub fn commands(query: &str) -> Vec<usize> {
    let terms = search::terms(query);
    COMMANDS
        .iter()
        .enumerate()
        .filter(|(_, c)| search::contains_all(&format!("{} {} {}", c.label, c.description, c.keywords.join(" ")), &terms))
        .map(|(i, _)| i)
        .collect()
}

struct Palette {
    input: Entity<EditableTextState>,
    mode: Mode,
    active: usize,
    computed: Option<(Mode, String)>,
    rows: Rc<Vec<Row>>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl Palette {
    fn refresh(&mut self, cx: &App) {
        let q = self.input.read(cx).as_str();
        if matches!(&self.computed, Some((m, t)) if *m == self.mode && t == q) {
            return;
        }
        let lib = sample::library();
        let rows = match self.mode {
            Mode::Commands => commands(q)
                .into_iter()
                .map(|i| {
                    let c = &COMMANDS[i];
                    Row { id: c.id.into(), label: c.label.into(), description: c.description.into(), icon: c.icon, run: c.run }
                })
                .collect(),
            Mode::Notes if q.trim().is_empty() => lib.notes.iter().take(RECENT).map(|n| note_row(n.id.clone(), &n.name, n.tags)).collect(),
            Mode::Notes => search::notes(lib, q, NOTE_LIMIT).into_iter().map(|h| note_row(lib.notes[h.note].id.clone(), &lib.notes[h.note].name, lib.notes[h.note].tags)).collect(),
        };
        self.rows = Rc::new(rows);
        self.computed = Some((self.mode, q.to_string()));
        self.active = 0;
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.rows.len();
        if n > 0 {
            self.active = (self.active as isize + delta).rem_euclid(n as isize) as usize;
            self.scroll.scroll_to_item(self.active, gpui::ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn run(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !overlay::is_open(window, cx, ID) {
            return;
        }
        let Some(row) = self.rows.get(i) else { return };
        match row.run {
            Run::OpenNotes => {
                self.mode = Mode::Notes;
                self.input.update(cx, |s, cx| s.emplace("", cx));
                cx.notify();
            }
            Run::Note => {
                overlay::close(window, cx, ID);
                nav::go(Screen::Canvas, cx);
            }
            Run::Close => overlay::close(window, cx, ID),
        }
    }
}

fn note_row(id: String, name: &str, tags: &[usize]) -> Row {
    let description = if tags.is_empty() {
        "Canvas note".to_string()
    } else {
        tags.iter().map(|&t| format!("#{}", sample::TAGS[t])).collect::<Vec<_>>().join(" ")
    };
    Row { id: id.into(), label: name.to_string().into(), description: description.into(), icon: Icon::FileText, run: Run::Note }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(cx);
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let sp = th.space(layout);
        let p = &th.tokens.palette;
        let notes = self.mode == Mode::Notes;
        let (placeholder, section, empty) = if notes {
            let section = if self.input.read(cx).as_str().trim().is_empty() { "Recent notes" } else { "Notes" };
            ("Search notes...", section, "No matching notes")
        } else {
            ("Search commands...", "Commands", "No matching commands")
        };
        let view = cx.entity();
        let rows = self.rows.clone();
        let active = self.active;
        let list = uniform_list("palette.list", rows.len(), {
            let rows = rows.clone();
            move |range, _, _| {
                range
                    .map(|i| {
                        let r = &rows[i];
                        let (v1, v2) = (view.clone(), view.clone());
                        ResultRow::new(format!("palette.item.{}", r.id), r.label.clone(), r.description.clone(), r.icon)
                            .active(i == active)
                            .on_click(move |_, w, cx| v1.update(cx, |p, cx| p.run(i, w, cx)))
                            .on_hover(move |_, cx| {
                                v2.update(cx, |p, cx| {
                                    p.active = i;
                                    cx.notify();
                                })
                            })
                    })
                    .collect()
            }
        })
        .track_scroll(&self.scroll)
        .with_sizing_behavior(ListSizingBehavior::Infer)
        .max_h(sp.xl * 17.);

        let header = div()
            .flex()
            .items_center()
            .gap(sp.md)
            .p(sp.md)
            .child(
                div()
                    .size(sp.control_lg)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(th.tokens.radius.xl)
                    .bg(p.primary)
                    .child(ui::icon(Icon::Command).size(sp.icon).text_color(p.on_primary)),
            )
            .child(div().flex_1().child(TextInput::new("palette.input", "Command Palette").placeholder(placeholder).state(self.input.clone())))
            .when(!layout.touch(), |e| e.child(Kbd::new("Esc")));
        let body = if rows.is_empty() {
            div().px(sp.lg).py(sp.xl).text_center().text_color(p.muted).child(empty).into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .child(div().px(sp.md).pb(sp.xs).child(th.text(div(), &th.recipes.menu.label).child(section)))
                .child(list)
                .into_any_element()
        };
        let footer = div()
            .flex()
            .items_center()
            .justify_between()
            .px(sp.lg)
            .py(sp.sm)
            .bg(p.surface)
            .child(th.text(div(), &th.recipes.menu.shortcut).child("Arrow keys to navigate, Enter to run"))
            .child(th.text(div(), &th.recipes.menu.shortcut).child(if cfg!(target_os = "macos") { "⌘K" } else { "Ctrl K" }));

        let compact = layout.compact();
        let surface = if compact { &th.recipes.sheet.surface } else { &th.recipes.popover };
        let root = Theme::surface(div().id("palette.panel").flex().flex_col().overflow_hidden(), surface)
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &Escape, w, cx| overlay::close(w, cx, ID)))
            .capture_action(cx.listener(|this, _: &NavDown, _, cx| this.step(1, cx)))
            .capture_action(cx.listener(|this, _: &NavUp, _, cx| this.step(-1, cx)))
            .capture_action(cx.listener(|this, _: &Enter, w, cx| {
                let i = this.active;
                this.run(i, w, cx)
            }))
            .capture_action(cx.listener(|_, _: &Escape, w, cx| overlay::close(w, cx, ID)))
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, w, cx| match ev.keystroke.key.as_str() {
                "down" => this.step(1, cx),
                "up" => this.step(-1, cx),
                "enter" => {
                    let i = this.active;
                    this.run(i, w, cx)
                }
                _ => {}
            }))
            .child(header)
            .child(div().px(sp.sm).pb(sp.sm).flex_1().min_h_0().child(body));
        if compact {
            root.w_full().h(window.viewport_size().height * 0.92).child(footer.into_any_element().into_any_element())
        } else {
            root.w(sp.xl * 28.).max_w(relative(0.95)).child(footer)
        }
    }
}

pub fn open(window: &mut Window, cx: &mut App) {
    if overlay::is_open(window, cx, ID) {
        overlay::close(window, cx, ID);
        return;
    }
    let input = cx.new(|cx| EditableTextState::new(StringStorage::default(), cx));
    let focus = cx.focus_handle();
    let view = cx.new(|cx| {
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        Palette { input: input.clone(), mode: Mode::Commands, active: 0, computed: None, rows: Rc::default(), scroll: UniformListScrollHandle::new(), focus: focus.clone() }
    });
    let (kind, place) = if Layout::get(cx).compact() { (Kind::Sheet, Place::Bottom) } else { (Kind::Dialog, Place::Top) };
    overlay::open(window, cx, Overlay::new(ID, kind, place, move |_, _, _| view.clone().into_any_element()).focus(focus));
    window.focus(&input.read(cx).focus_handle(cx), cx);
    let _ = px(0.);
}
