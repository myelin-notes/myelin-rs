use std::{cell::Cell, ops::Range, rc::Rc, time::Instant};

use gpui::Context;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Bounds, ClipboardEntry, ColorExt, DispatchPhase,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable, FontWeight, Hsla,
    InteractiveElement, IntoElement, KeyBinding, Keystroke, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PaintQuad, ParentElement, Pixels, Point, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, UTF16Selection, WeakEntity, Window,
    canvas, div, point, px, size,
};
use gpui_elements::editable_text::{EditableTextState, StringStorage, actions::*, text_area};
use myelin_core::{
    camera::Rect,
    doc::Document,
    node::{Kind, MarkEdit, Pos},
    table::Align,
};

use ui::{Theme, color_picker::srgb, icons};

use crate::{
    blocks::text::controls::{Controls, MONO_STACK, Menu, SERIF, TextEdit, pressable},
    keybinds::{Action, Keybinds},
    palette::{PRESETS, Palette},
};

use super::{
    input::{
        Dir, LangMenu, NestKind, Nested, PageEdit, TableCmd, Unit, utf8_to_utf16, utf16_to_utf8,
    },
    keys::{self, Mark},
};
use crate::view::CanvasView;

pub const CONTEXT: &str = "PageEdit";

/// (file stem, bytes) of each readable file; non-images are rejected when inserted.
fn read_images(paths: &[std::path::PathBuf]) -> Vec<Vec<u8>> {
    paths.iter().filter_map(|p| std::fs::read(p).ok()).collect()
}

/// Gives the page the popover's text, then leaves the source.
fn exit(ed: &mut PageEdit, doc: &mut Document, text: &str, _: Range<usize>) -> bool {
    ed.nested_replace(doc, text);
    ed.nested_exit(doc);
    true
}

fn history(ed: &mut PageEdit, doc: &mut Document, text: &str, redo: bool) -> bool {
    ed.nested_replace(doc, text);
    ed.undo(doc, redo);
    true
}

/// The frame of a floating menu or bar.
fn panel(ink: Hsla, paper: Hsla, radius: f32) -> gpui::Div {
    div()
        .absolute()
        .rounded(px(radius))
        .bg(paper)
        .border_1()
        .border_color(ink.opacity(0.2))
        .shadow_md()
}

const MENU_MAX_H: f32 = 320.0;

/// A floating menu's scrolling list of rows.
fn menu_list(id: &'static str, scroll: &ScrollHandle, th: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap(px(1.0))
        .max_h(px(MENU_MAX_H) - th.recipes.menu.pad * 2.0)
        .overflow_y_scroll()
        .track_scroll(scroll)
}

/// Puts a menu at `x` under `below`, or over `above` when it fits only there; it hangs from its bottom then, so a short menu still meets its anchor.
fn place<E: Styled>(
    el: E,
    window: &Window,
    Rect { min, max }: Rect,
    x: Pixels,
    [above, below]: [Pixels; 2],
) -> E {
    let vh = window.viewport_size().height;
    let el = el.absolute().left(x);
    let room = px(max[1]) - below;
    if room < px(MENU_MAX_H + 12.0) && above - px(min[1]) > room {
        el.bottom(vh - above + px(4.0))
    } else {
        el.top(below + px(4.0))
    }
}

/// Copies the text only when it changed, as this runs every frame.
fn copy_mirror(mirror: &mut (String, Range<usize>), ed: &PageEdit, doc: &Document) {
    let text = ed.active_text(doc);
    if mirror.0 != text {
        text.clone_into(&mut mirror.0);
    }
    mirror.1 = ed.input_sel(doc);
}

fn select(s: &mut EditableTextState, sel: &Range<usize>, cx: &mut Context<EditableTextState>) {
    s.move_to(sel.start, cx);
    if !sel.is_empty() {
        s.select_to(sel.end, cx);
    }
}

gpui::actions!(
    page_edit,
    [
        SoftBreak,
        ExitBlock,
        Outdent,
        PageUp,
        PageDown,
        SelectPageUp,
        SelectPageDown,
        Link
    ]
);

/// The popover that edits a formula's, diagram's or figure's source; the page's own key context does not reach it.
const POPOVER_CONTEXT: &str = "PagePopover";
const POPOVER_H: f32 = 330.0;
const POPOVER_PAD: f32 = 8.0;

pub fn bindings() -> Vec<KeyBinding> {
    let mut keys: Vec<KeyBinding> = default_bindings()
        .with::<SoftBreak>("shift-enter")
        .with::<ExitBlock>("secondary-enter")
        .with::<Outdent>("shift-tab")
        .with::<PageUp>("pageup")
        .with::<PageDown>("pagedown")
        .with::<SelectPageUp>("shift-pageup")
        .with::<SelectPageDown>("shift-pagedown")
        .with::<Link>("secondary-k")
        .as_keybindings(Some(CONTEXT))
        .collect();
    keys.extend([
        KeyBinding::new("shift-enter", SoftBreak, Some(POPOVER_CONTEXT)),
        KeyBinding::new("secondary-enter", ExitBlock, Some(POPOVER_CONTEXT)),
        KeyBinding::new("shift-tab", Outdent, Some(POPOVER_CONTEXT)),
    ]);
    keys
}

/// The text field of a popover, and what it and the page last agreed on.
struct Popover {
    state: Entity<EditableTextState>,
    /// The field's text as the page last took it.
    agreed: String,
    /// The page's text for the source as of the last sync.
    seen: String,
    was_focused: bool,
    _observe: gpui::Subscription,
}

pub(crate) mod spacing;

/// Drives one page's edit session from input events; the renderer feeds it the layout each frame.
pub struct PageEditor {
    view: WeakEntity<CanvasView>,
    pub ed: PageEdit,
    pub focus: FocusHandle,
    /// Window position of the frame's top-left, and window pixels per frame unit.
    pub origin: [f32; 2],
    pub zoom: f32,
    /// The part of the window the canvas shows, which menus stay inside.
    pub(super) shown: Rect,
    dragging: bool,
    /// The text of the caret's node (or cell) and the selection in it, copied so input-method queries never reach into the canvas view.
    mirror: (String, Range<usize>),
    pop: Option<Popover>,
    /// The line spacing choices under the selection toolbar are open.
    spacing_open: Cell<bool>,
    style_menu: Rc<Cell<Menu>>,
    lang_scroll: ScrollHandle,
    /// The language menu as last drawn, to scroll only when its pick moves.
    lang_shown: Cell<Option<LangMenu>>,
    slash_scroll: ScrollHandle,
    /// The slash menu's pick and length as last drawn.
    slash_shown: Cell<Option<(usize, usize)>>,
    type_ahead: Option<(String, Instant)>,
    pub(super) saved_colors: Vec<[u8; 3]>,
    pub(super) figure: Option<super::figure::Resize>,
    _formatting: gpui::Subscription,
}

impl PageEditor {
    pub fn new(view: WeakEntity<CanvasView>, ed: PageEdit, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let (me, page) = (cx.weak_entity(), focus.clone());
        // Ahead of the page's own bindings, so formatting can take one of their keys.
        let formatting = cx.intercept_keystrokes(move |e, window, cx| {
            if page.is_focused(window) {
                me.update(cx, |s, cx| s.format_key(&e.keystroke, cx)).ok();
            }
        });
        Self {
            view,
            ed,
            focus,
            origin: [0.0; 2],
            zoom: 1.0,
            shown: Rect::default(),
            dragging: false,
            mirror: Default::default(),
            pop: None,
            spacing_open: Cell::new(false),
            style_menu: Rc::default(),
            lang_scroll: ScrollHandle::new(),
            lang_shown: Cell::new(None),
            slash_scroll: ScrollHandle::new(),
            slash_shown: Cell::new(None),
            type_ahead: None,
            saved_colors: Vec::new(),
            figure: None,
            _formatting: formatting,
        }
    }

    fn format_key(&mut self, pressed: &Keystroke, cx: &mut Context<Self>) {
        let press = pressed.into();
        let marks: Vec<_> = Keybinds::get(cx).pressed(&press).filter_map(mark).collect();
        for mark in marks {
            cx.stop_propagation();
            self.command(cx, |ed, doc| ed.toggle(doc, mark));
        }
    }

    /// Runs `f` on the editing state and the document, then publishes the result.
    fn with_doc<R>(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut PageEdit, &mut Document) -> R,
    ) -> Option<R> {
        let view = self.view.upgrade()?;
        let (ed, mirror) = (&mut self.ed, &mut self.mirror);
        let r = view.update(cx, |v, vcx| {
            ed.sync(&v.doc);
            let r = f(ed, &mut v.doc);
            v.session.flow.set_resizing(ed.resizing());
            copy_mirror(mirror, ed, &v.doc);
            vcx.notify();
            r
        });
        cx.notify();
        Some(r)
    }

    pub fn publish(&mut self, doc: &Document) {
        self.ed.sync(doc);
        copy_mirror(&mut self.mirror, &self.ed, doc);
    }

    fn to_frame(&self, p: Point<Pixels>) -> [f32; 2] {
        [
            (p.x.as_f32() - self.origin[0]) / self.zoom,
            (p.y.as_f32() - self.origin[1]) / self.zoom,
        ]
    }

    pub(super) fn to_window(&self, p: [f32; 2]) -> Point<Pixels> {
        point(
            px(self.origin[0] + p[0] * self.zoom),
            px(self.origin[1] + p[1] * self.zoom),
        )
    }

    fn exit(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.view.upgrade() {
            view.update(cx, |v, cx| {
                v.session.set_editing(&mut v.doc, None);
                cx.notify();
            });
        }
    }

    fn slash_open(&mut self, cx: &mut Context<Self>) -> bool {
        self.with_doc(cx, |ed, doc| ed.slash(doc).is_some())
            .unwrap_or(false)
    }

    fn slash_move(&mut self, cx: &mut Context<Self>, by: isize) {
        self.with_doc(cx, |ed, doc| {
            if let Some((_, items)) = ed.slash(doc) {
                ed.slash_pick =
                    (ed.slash_pick as isize + by).rem_euclid(items.len() as isize) as usize;
            }
        });
    }

    fn slash_pick(&mut self, cx: &mut Context<Self>, at: Option<usize>) -> bool {
        self.with_doc(cx, |ed, doc| {
            let Some((a, items)) = ed.slash(doc) else {
                return false;
            };
            let item = items[at.unwrap_or(ed.slash_pick).min(items.len() - 1)];
            ed.pick_slash(doc, &a, item);
            true
        })
        .unwrap_or(false)
    }

    /// Brings the popover in step with the page once a frame: it opens while the selection is on a formula, diagram or figure, follows the page when its source moved under it (undo, someone else's edit), and gives the page what was typed in it. `true` when the page changed.
    pub fn sync_popover(
        &mut self,
        doc: &mut Document,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(n) = self.ed.nested(doc) else {
            if self.pop.take().is_some() {
                window.focus(&self.focus, cx);
            }
            return false;
        };
        let Some(m) = self.pop.as_mut() else {
            let state =
                cx.new(|cx| EditableTextState::new(StringStorage::from(n.text.as_str()), cx));
            // The page takes what is typed on its next frame.
            let observe = cx.observe(&state, |s, _, cx| {
                if let Some(v) = s.view.upgrade() {
                    v.update(cx, |_, vcx| vcx.notify());
                }
            });
            let end = n.text.len();
            state.update(cx, |s, cx| select(s, &(end..end), cx));
            window.focus(&state.read(cx).focus_handle(cx), cx);
            self.pop = Some(Popover {
                state,
                agreed: n.text.clone(),
                seen: n.text,
                was_focused: false,
                _observe: observe,
            });
            return false;
        };
        let text = m.state.read(cx).as_str().to_owned();
        let mut changed = false;
        if text != m.agreed {
            self.ed.nested_replace(doc, &text);
            m.seen = self.ed.nested(doc).map(|n| n.text).unwrap_or_default();
            m.agreed = text;
            changed = true;
        } else if n.text != m.seen {
            m.state.update(cx, |s, cx| s.emplace(&n.text, cx));
            (m.agreed, m.seen) = (n.text.clone(), n.text);
        }
        if let Some(sel) = self.ed.take_nest_sel() {
            m.state.update(cx, |s, cx| select(s, &sel, cx));
            changed = true;
        }
        // Clicking elsewhere takes the focus away, which closes the popover.
        let focused = m.state.read(cx).focus_handle(cx).is_focused(window);
        m.was_focused |= focused;
        if m.was_focused && !focused {
            self.ed.nested_close(doc);
            changed = true;
        }
        if changed {
            self.publish(doc);
        }
        changed
    }

    /// Runs `f` on the page with the popover's text and selection, which it first gives to the page.
    fn popover_do(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut PageEdit, &mut Document, &str, Range<usize>) -> bool,
    ) -> bool {
        let Some(m) = &self.pop else { return false };
        let (text, sel) = (
            m.state.read(cx).as_str().to_owned(),
            m.state.read(cx).selected_byte_range(),
        );
        self.with_doc(cx, |ed, doc| f(ed, doc, &text, sel))
            .unwrap_or(false)
    }

    fn lang_open(&mut self, cx: &mut Context<Self>) -> bool {
        self.with_doc(cx, |ed, _| ed.lang_menu.is_some())
            .unwrap_or(false)
    }

    fn lang_pick(&mut self, cx: &mut Context<Self>, at: Option<usize>) -> bool {
        self.with_doc(cx, |ed, doc| ed.pick_language(doc, at))
            .unwrap_or(false)
    }

    fn go(&mut self, cx: &mut Context<Self>, dir: Dir, extend: bool) {
        self.with_doc(cx, |ed, doc| ed.move_to(doc, dir, extend));
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let p = self.to_frame(e.position);
        // A click on a language chip opens its menu and leaves the selection alone.
        if let Some(laid) = self.ed.laid.as_ref()
            && let Some(chip) = laid.chip_at(p)
        {
            let node = chip.para;
            self.with_doc(cx, |ed, doc| ed.toggle_language(doc, node));
            return;
        }
        let follow = e.modifiers.secondary() && e.click_count < 2;
        let (drag, link) = self
            .with_doc(cx, |ed, doc| {
                let drag = ed.click(doc, p, e.click_count, e.modifiers.shift);
                (drag, follow.then(|| ed.link_here(doc)).flatten())
            })
            .unwrap_or_default();
        self.dragging = drag && link.is_none();
        if let Some(url) = link {
            cx.open_url(&url);
        }
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.figure.is_some() {
            let x = self.to_frame(e.position)[0];
            self.drag_figure(x, cx);
        } else if self.dragging {
            let p = self.to_frame(e.position);
            self.with_doc(cx, |ed, doc| ed.drag(doc, p));
        }
    }

    pub(super) fn command(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut PageEdit, &mut Document),
    ) {
        self.with_doc(cx, f);
    }

    fn copy(&mut self, cx: &mut Context<Self>, cut: bool) {
        let item = self.with_doc(cx, |ed, doc| {
            let item = ed.selected(doc)?;
            if cut {
                ed.delete(doc, true, Unit::Grapheme);
                doc.page_undo_boundary(ed.id);
            }
            Some(item)
        });
        if let Some(Some(item)) = item {
            cx.write_to_clipboard(item);
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        // As the pin: an image wins over whatever text or HTML came with it.
        let images = item.entries().iter().flat_map(|e| match e {
            ClipboardEntry::Image(i) => vec![i.bytes.clone()],
            ClipboardEntry::ExternalPaths(p) => read_images(p.paths()),
            ClipboardEntry::String(_) => Vec::new(),
        });
        if !self.insert_images(cx, images.collect())
            && item
                .entries()
                .iter()
                .any(|entry| matches!(entry, ClipboardEntry::String(_)))
        {
            self.with_doc(cx, |ed, doc| ed.paste_clipboard(doc, &item));
        }
    }

    /// Pasted images become canvas images hung at the caret.
    fn insert_images(&mut self, cx: &mut Context<Self>, images: Vec<Vec<u8>>) -> bool {
        let Some(view) = self.view.upgrade().filter(|_| !images.is_empty()) else {
            return false;
        };
        let ed = &mut self.ed;
        view.update(cx, |v, vcx| {
            ed.sync(&v.doc);
            let mut inserted = false;
            for bytes in images {
                let caret = ed.laid.as_ref().and_then(|l| match ed.cell_ref() {
                    Some(cell) => l.cell_caret(cell, ed.cell_sel().start),
                    None => l.caret(ed.head, false),
                });
                let rect = v
                    .doc
                    .find_block(ed.id)
                    .map(|(_, e)| (v.session.block_rect(e), v.session.block_affine(e)));
                if let Some((c, (r, affine))) = caret.zip(rect) {
                    let at = [r[0] + c.x, r[1] + c.y];
                    let at = affine.map_or(at, |a| a.apply(at));
                    let bytes = bytes.into();
                    let added = crate::blocks::image::insert_in_page(
                        &mut v.session,
                        &mut v.doc,
                        bytes,
                        ed.id,
                        at,
                    );
                    inserted |= added.is_some();
                }
            }
            vcx.notify();
            inserted
        })
    }
}

impl EntityInputHandler for PageEditor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let t = &self.mirror.0;
        let r = utf16_to_utf8(t, range.start)..utf16_to_utf8(t, range.end);
        *adjusted = Some(utf8_to_utf16(t, r.start)..utf8_to_utf16(t, r.end));
        Some(t[r].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (t, s) = (&self.mirror.0, &self.mirror.1);
        let reversed = self.ed.cell.as_ref().map_or(
            !self.ed.collapsed() && self.ed.head == self.ed.sel().0,
            |c| c.head < c.anchor,
        );
        Some(UTF16Selection {
            range: utf8_to_utf16(t, s.start)..utf8_to_utf16(t, s.end),
            reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let m = self.ed.marked.as_ref()?;
        Some(utf8_to_utf16(&self.mirror.0, m.start)..utf8_to_utf16(&self.mirror.0, m.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.ed.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        with: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Typing with the language menu open jumps to a language instead of editing the code.
        if let Some(m) = self.ed.lang_menu {
            let labels: Option<Vec<SharedString>> = self
                .with_doc(cx, |ed, doc| {
                    ed.language_menu(doc).map(|(_, _, rows)| {
                        rows.iter()
                            .map(|r| SharedString::from(r.0.to_owned()))
                            .collect()
                    })
                })
                .flatten();
            if let Some(j) = labels.and_then(|l| {
                ui::menu_step(
                    "",
                    Some(with),
                    Some(m.pick),
                    &l,
                    &mut self.type_ahead,
                    Instant::now(),
                )
            }) {
                self.command(cx, |ed, _| ed.lang_menu.iter_mut().for_each(|m| m.pick = j));
            }
            return;
        }
        let r = range.map(|r| {
            utf16_to_utf8(&self.mirror.0, r.start)..utf16_to_utf8(&self.mirror.0, r.end)
        });
        self.with_doc(cx, |ed, doc| ed.insert(doc, r, with));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        with: &str,
        sel: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = range.map(|r| {
            utf16_to_utf8(&self.mirror.0, r.start)..utf16_to_utf8(&self.mirror.0, r.end)
        });
        let sel = sel.map(|s| utf16_to_utf8(with, s.start)..utf16_to_utf8(with, s.end));
        self.with_doc(cx, |ed, doc| ed.mark(doc, r, with, sel));
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let at = utf16_to_utf8(&self.mirror.0, range.start);
        let laid = self.ed.laid.as_ref()?;
        let c = match self.ed.cell_ref() {
            Some(cr) => laid.cell_caret(cr, at)?,
            None => laid.caret(
                Pos {
                    node: self.ed.head.node,
                    at,
                },
                false,
            )?,
        };
        Some(Bounds::new(
            self.to_window([c.x, c.y]),
            size(px(1.0), px(c.h * self.zoom)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let (laid, p) = (self.ed.laid.as_ref()?, self.to_frame(p));
        let t = &self.mirror.0;
        let off = match self.ed.cell_ref() {
            Some(cr) => laid.cell_hit_in(cr, p),
            None => {
                let hit = laid.hit(p).pos;
                match hit.node.cmp(&self.ed.head.node) {
                    std::cmp::Ordering::Less => 0,
                    std::cmp::Ordering::Equal => hit.at,
                    std::cmp::Ordering::Greater => t.len(),
                }
            }
        };
        Some(utf8_to_utf16(t, off))
    }
}

macro_rules! on {
    ($el:expr, $entity:expr, $window:expr, $ty:ty, |$s:ident, $w:ident, $cx:ident| $body:expr) => {
        $el.on_action($window.listener_for(
            $entity,
            |$s: &mut PageEditor, _: &$ty, $w: &mut Window, $cx: &mut Context<PageEditor>| {
                let _ = (&$s, &$w, &$cx);
                $body
            },
        ))
    };
}

fn button(
    id: &'static str,
    label: impl Into<SharedString>,
    on: bool,
    ink: Hsla,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    let b = ui::named(div(), Role::Button, id, label.clone())
        .px(px(7.0))
        .py(px(3.0))
        .rounded(px(5.0))
        .text_size(px(13.0))
        .text_color(ink)
        .child(label);
    let b = if on { b.bg(ink.opacity(0.15)) } else { b };
    let b = match id {
        "B" => b.font_weight(FontWeight::BOLD),
        "I" => b.italic(),
        "U" => b.underline(),
        "S" => b.line_through(),
        _ => b,
    };
    pressable(b, run)
}

fn mark(action: Action) -> Option<Mark> {
    Some(match action {
        Action::Bold => Mark::Bold,
        Action::Italic => Mark::Italic,
        Action::Underline => Mark::Underline,
        Action::Strikethrough => Mark::Strike,
        Action::Code => Mark::Code,
        _ => return None,
    })
}

impl PageEditor {
    /// The editing surface for the frame: selection and caret painting, pointer and input-method wiring, key actions, the slash menu and the selection toolbar.
    pub fn element(
        &self,
        entity: &Entity<Self>,
        doc: &Document,
        window: &mut Window,
        rect_px: [f32; 4],
        ink: Hsla,
        paper: Hsla,
        cx: &App,
    ) -> AnyElement {
        let (laid, (lo, hi), end, marked) = (
            self.ed.laid.clone(),
            self.ed.sel(),
            self.ed.end,
            self.ed.marked.clone(),
        );
        // The popover has the caret, not the page.
        let in_popover = self.pop.is_some();
        let cell = self.ed.cell_ref().zip(self.ed.cell.clone());
        let selected = match &self.ed.cell {
            Some(c) if c.from.is_some() => {
                self.ed.cell_selection(doc).map_or_else(Vec::new, |s| s.1)
            }
            _ => Vec::new(),
        };
        let collapsed = self.ed.collapsed();
        let (origin, zoom, focus) = (self.origin, self.zoom, self.focus.clone());
        let me = entity.clone();
        let paint_entity = entity.clone();
        let surface = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                window.handle_input(
                    &focus,
                    ElementInputHandler::new(bounds, paint_entity.clone()),
                    cx,
                );
                let to_px = |r: [f32; 4]| {
                    Bounds::new(
                        point(px(origin[0] + r[0] * zoom), px(origin[1] + r[1] * zoom)),
                        size(px(r[2] * zoom), px(r[3] * zoom)),
                    )
                };
                let underline = |q: [f32; 4]| {
                    PaintQuad::new(to_px([q[0], q[1] + q[3] - 1.5, q[2], 1.5 / zoom]))
                        .background(ink)
                };
                if let (Some(laid), Some((cr, _))) = (&laid, &cell)
                    && !selected.is_empty()
                {
                    for q in selected
                        .iter()
                        .filter_map(|&(r, c)| laid.table_box(cr.node)?.cell_box(r, c))
                    {
                        window.paint_quad(
                            PaintQuad::new(to_px(q.1)).background(ink.opacity(0.18)),
                        );
                    }
                } else if let (Some(laid), Some((cr, c))) = (&laid, &cell) {
                    let r = c.anchor.min(c.head)..c.anchor.max(c.head);
                    for (_, q) in laid.cell_rects(*cr, r.clone()) {
                        window
                            .paint_quad(PaintQuad::new(to_px(q)).background(ink.opacity(0.25)));
                    }
                    for (_, q) in marked.iter().flat_map(|m| laid.cell_rects(*cr, m.clone())) {
                        window.paint_quad(underline(q));
                    }
                    if r.is_empty()
                        && !in_popover
                        && let Some(k) = laid.cell_caret(*cr, c.head)
                    {
                        window.paint_quad(
                            PaintQuad::new(to_px([k.x, k.y, 1.5 / zoom.max(0.5), k.h]))
                                .background(ink),
                        );
                    }
                } else if let Some(laid) = laid.as_ref().filter(|_| !in_popover) {
                    for (_, r) in laid.rects(lo, hi) {
                        window
                            .paint_quad(PaintQuad::new(to_px(r)).background(ink.opacity(0.25)));
                    }
                    for (_, r) in marked.iter().flat_map(|m| {
                        laid.rects(
                            Pos {
                                node: lo.node,
                                at: m.start,
                            },
                            Pos {
                                node: lo.node,
                                at: m.end,
                            },
                        )
                    }) {
                        window.paint_quad(underline(r));
                    }
                    if collapsed
                        && let Some(c) = laid.caret(lo, end)
                        && !laid.paras[lo.node].role.atom()
                    {
                        window.paint_quad(
                            PaintQuad::new(to_px([c.x, c.y, 1.5 / zoom.max(0.5), c.h]))
                                .background(ink),
                        );
                    }
                }
                // Window listeners ignore the clip, which is the pane's.
                let pressable = bounds.intersect(&window.content_mask().bounds);
                window.on_mouse_event({
                    let (e, focus) = (paint_entity.clone(), focus.clone());
                    move |ev: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble
                            && ev.button == MouseButton::Left
                            && pressable.contains(&ev.position)
                        {
                            cx.stop_propagation();
                            window.focus(&focus, cx);
                            e.update(cx, |s, cx| s.mouse_down(ev, cx));
                        }
                    }
                });
                window.on_mouse_event({
                    let e = paint_entity.clone();
                    move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            e.update(cx, |s, cx| s.mouse_move(ev, cx));
                        }
                    }
                });
                window.on_mouse_event({
                    let e = paint_entity.clone();
                    move |_: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            e.update(cx, |s, cx| {
                                s.dragging = false;
                                s.drop_figure(cx);
                                if s.ed.resize.is_some() {
                                    s.command(cx, |ed, doc| ed.end_resize(doc));
                                }
                            });
                        }
                    }
                });
            },
        )
        .absolute()
        .size_full();

        let mut root = div()
            .absolute()
            .left(px(rect_px[0]))
            .top(px(rect_px[1]))
            .w(px(rect_px[2]))
            .h(px(rect_px[3]))
            .cursor_text()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .child(surface);
        let (e, w) = (&me, &*window);
        root = on!(root, e, w, Escape, |s, w, cx| {
            if s.lang_open(cx) {
                s.command(cx, |ed, _| ed.lang_menu = None);
            } else if s.slash_open(cx) {
                s.command(cx, |ed, doc| ed.dismiss_slash(doc));
            } else {
                s.exit(cx);
            }
        });
        root = on!(root, e, w, Enter, |s, w, cx| if !s.lang_pick(cx, None)
            && !s.slash_pick(cx, None)
        {
            s.command(cx, |ed, doc| ed.enter(doc, false));
        });
        root = on!(root, e, w, SoftBreak, |s, w, cx| s
            .command(cx, |ed, doc| ed.enter(doc, true)));
        root = on!(root, e, w, ExitBlock, |s, w, cx| s
            .command(cx, |ed, doc| ed.exit_block(doc)));
        root = on!(root, e, w, Tab, |s, w, cx| if !s.lang_pick(cx, None)
            && !s.slash_pick(cx, None)
        {
            s.command(cx, |ed, doc| ed.tab(doc, false));
        });
        root = on!(root, e, w, Outdent, |s, w, cx| s
            .command(cx, |ed, doc| ed.tab(doc, true)));
        root = on!(root, e, w, DeleteLeft, |s, w, cx| s
            .command(cx, |ed, doc| ed.delete(doc, true, Unit::Grapheme)));
        root = on!(root, e, w, DeleteRight, |s, w, cx| s
            .command(cx, |ed, doc| ed.delete(doc, false, Unit::Grapheme)));
        root = on!(root, e, w, DeleteWordLeft, |s, w, cx| s
            .command(cx, |ed, doc| ed.delete(doc, true, Unit::Word)));
        root = on!(root, e, w, DeleteWordRight, |s, w, cx| s
            .command(cx, |ed, doc| ed.delete(doc, false, Unit::Word)));
        root = on!(root, e, w, DeleteToLineStart, |s, w, cx| s
            .command(cx, |ed, doc| ed.delete(doc, true, Unit::Line)));
        root = on!(root, e, w, DeleteToLineEnd, |s, w, cx| s
            .command(cx, |ed, doc| ed.delete(doc, false, Unit::Line)));
        root = on!(root, e, w, NavLeft, |s, w, cx| s.go(cx, Dir::Left, false));
        root = on!(root, e, w, NavRight, |s, w, cx| s.go(cx, Dir::Right, false));
        root = on!(root, e, w, NavUp, |s, w, cx| if s.lang_open(cx) {
            s.command(cx, |ed, doc| ed.move_language(doc, -1))
        } else if s.slash_open(cx) {
            s.slash_move(cx, -1)
        } else {
            s.go(cx, Dir::Up, false)
        });
        root = on!(root, e, w, NavDown, |s, w, cx| if s.lang_open(cx) {
            s.command(cx, |ed, doc| ed.move_language(doc, 1))
        } else if s.slash_open(cx) {
            s.slash_move(cx, 1)
        } else {
            s.go(cx, Dir::Down, false)
        });
        root = on!(root, e, w, NavLineStart, |s, w, cx| s.go(
            cx,
            Dir::LineStart,
            w.modifiers().shift
        ));
        root = on!(root, e, w, NavLineEnd, |s, w, cx| s.go(
            cx,
            Dir::LineEnd,
            w.modifiers().shift
        ));
        root = on!(root, e, w, NavDocumentStart, |s, w, cx| s.go(
            cx,
            Dir::DocStart,
            false
        ));
        root = on!(root, e, w, NavDocumentEnd, |s, w, cx| s.go(
            cx,
            Dir::DocEnd,
            false
        ));
        root = on!(root, e, w, NavWordLeft, |s, w, cx| s.go(
            cx,
            Dir::WordLeft,
            false
        ));
        root = on!(root, e, w, NavWordRight, |s, w, cx| s.go(
            cx,
            Dir::WordRight,
            false
        ));
        root = on!(root, e, w, PageUp, |s, w, cx| s.go(cx, Dir::PageUp, false));
        root = on!(root, e, w, PageDown, |s, w, cx| s.go(
            cx,
            Dir::PageDown,
            false
        ));
        root = on!(root, e, w, SelectLeft, |s, w, cx| s.go(cx, Dir::Left, true));
        root = on!(root, e, w, SelectRight, |s, w, cx| s.go(
            cx,
            Dir::Right,
            true
        ));
        root = on!(root, e, w, SelectUp, |s, w, cx| s.go(cx, Dir::Up, true));
        root = on!(root, e, w, SelectDown, |s, w, cx| s.go(cx, Dir::Down, true));
        root = on!(root, e, w, SelectDocumentStart, |s, w, cx| s.go(
            cx,
            Dir::DocStart,
            true
        ));
        root = on!(root, e, w, SelectDocumentEnd, |s, w, cx| s.go(
            cx,
            Dir::DocEnd,
            true
        ));
        root = on!(root, e, w, SelectWordLeft, |s, w, cx| s.go(
            cx,
            Dir::WordLeft,
            true
        ));
        root = on!(root, e, w, SelectWordRight, |s, w, cx| s.go(
            cx,
            Dir::WordRight,
            true
        ));
        root = on!(root, e, w, SelectPageUp, |s, w, cx| s.go(
            cx,
            Dir::PageUp,
            true
        ));
        root = on!(root, e, w, SelectPageDown, |s, w, cx| s.go(
            cx,
            Dir::PageDown,
            true
        ));
        root = on!(root, e, w, SelectAll, |s, w, cx| s
            .command(cx, |ed, doc| ed.select_all(doc)));
        root = on!(root, e, w, Copy, |s, w, cx| s.copy(cx, false));
        root = on!(root, e, w, Cut, |s, w, cx| s.copy(cx, true));
        root = on!(root, e, w, Paste, |s, w, cx| s.paste(cx));
        root = on!(root, e, w, Undo, |s, w, cx| s
            .command(cx, |ed, doc| ed.undo(doc, false)));
        root = on!(root, e, w, Redo, |s, w, cx| s
            .command(cx, |ed, doc| ed.undo(doc, true)));
        root = on!(root, e, w, Link, |s, w, cx| s
            .command(cx, |ed, doc| ed.link(doc)));
        root = on!(root, e, w, ShowCharacterPalette, |s, w, cx| w
            .show_character_palette());

        let mut out = div().absolute().size_full().child(root);
        if let Some(menu) = self.slash_menu(entity, doc, window, cx) {
            out = out.child(menu);
        }
        if let Some(pop) = self.popover(entity, doc, window, ink, paper, cx) {
            out = out.child(pop);
        }
        out = out.children(self.chips(cx));
        out = out.children(self.column_resizers(entity, cx));
        out = out.children(self.figure_handles(entity, doc, ink, cx));
        if self.ed.lang_menu.is_none() {
            self.lang_shown.set(None);
        }
        if self.ed.slash(doc).is_none() {
            self.slash_shown.set(None);
        }
        if let Some(menu) = self.language_menu(entity, doc, window, cx) {
            out = out.child(menu);
        }
        match self.toolbar(entity, doc, ink, paper, cx) {
            Some(bar) => out = out.child(bar),
            None => self.spacing_open.set(false),
        }
        if let Some(bar) = self.table_bar(entity, doc, ink, paper, cx) {
            out = out.child(bar);
        }
        out.into_any_element()
    }

    fn slash_menu(
        &self,
        entity: &Entity<Self>,
        doc: &Document,
        window: &Window,
        cx: &App,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let (a, items) = self.ed.slash(doc)?;
        let c = self.ed.laid.as_ref()?.caret(
            Pos {
                node: a.node,
                at: a.range.start,
            },
            false,
        )?;
        let th = Theme::get(cx);
        let pick = self.ed.slash_pick.min(items.len() - 1);
        if self.slash_shown.replace(Some((pick, items.len()))) != Some((pick, items.len())) {
            self.slash_scroll.scroll_to_item(pick);
        }
        let mut list = menu_list("slash-list", &self.slash_scroll, &th);
        for (i, item) in items.iter().enumerate() {
            let (choose, hover) = (entity.clone(), entity.clone());
            let detail = th
                .text(div().ml_auto().pl(px(12.0)), &th.recipes.menu.shortcut)
                .child(item.detail);
            list = list.child(
                ui::menu_item_with(item.title, div(), item.label.get(cx, &[]), &th, cx)
                    .gap_0()
                    .child(detail)
                    .when(i == pick, |d| d.bg(th.tokens.palette.hover))
                    .on_mouse_move(move |_, _, cx| {
                        hover.update(cx, |s, cx| {
                            if s.ed.slash_pick != i {
                                s.command(cx, |ed, _| ed.slash_pick = i)
                            }
                        });
                    })
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        window.prevent_default();
                        choose.update(cx, |s, cx| {
                            s.slash_pick(cx, Some(i));
                        });
                    }),
            );
        }
        let (above, below) = (self.to_window([c.x, c.y]), self.to_window([c.x, c.y + c.h]));
        Some(
            place(
                ui::menu(&th)
                    .id("slash-menu")
                    .w(px(240.0))
                    .text_size(th.tokens.text.small),
                window,
                self.shown,
                below.x.max(px(self.shown.min[0] + 8.0)),
                [above.y, below.y],
            )
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(list),
        )
    }

    /// Where the popover of the source the selection is on goes, in window pixels: left, top and width. A block's is under its picture and as wide, an inline formula's starts at the formula, a link's under its text.
    fn popover_frame(&self, n: &Nested) -> Option<(f32, f32, f32)> {
        const MIN_W: f32 = 240.0;
        let laid = self.ed.laid.as_ref()?;
        let rect = match n.kind {
            _ if let Some(cr) = self.ed.cell_ref() => {
                let k = laid.cell_caret(cr, n.at.unwrap_or(self.ed.cell_sel().start))?;
                let line = &laid.cells[k.line].line;
                [k.x, k.y, line.stops.last().map_or(0.0, |s| s.1), k.h]
            }
            NestKind::Link => {
                let c = laid.caret(self.ed.sel().0, false)?;
                [c.x, c.y, 0.0, c.h]
            }
            _ => {
                laid.objects
                    .iter()
                    .find(|o| o.node == n.node && o.at == n.at)?
                    .rect
            }
        };
        let (at, w) = (
            self.to_window([rect[0], rect[1] + rect[3]]),
            (rect[2] * self.zoom).max(MIN_W),
        );
        let Rect { min, max } = self.shown;
        Some((
            at.x.as_f32().min(max[0] - w - 8.0).max(min[0] + 8.0),
            (at.y.as_f32() + 6.0)
                .min(max[1] - POPOVER_H - 8.0)
                .max(min[1] + 8.0),
            w,
        ))
    }

    /// The source editor of the formula, diagram, figure or link the selection is on.
    fn popover(
        &self,
        entity: &Entity<Self>,
        doc: &Document,
        window: &mut Window,
        ink: Hsla,
        paper: Hsla,
        cx: &App,
    ) -> Option<gpui::Div> {
        let p = self.pop.as_ref()?;
        let n = self.ed.nested(doc)?;
        let (x, y, w) = self.popover_frame(&n)?;
        let me = entity.clone();
        let w_ = &*window;
        let pop = panel(ink, paper, 10.0)
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .p(px(POPOVER_PAD))
            .key_context(POPOVER_CONTEXT)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // The page's keys that the field would otherwise take.
            .capture_action(
                w_.listener_for(&me, |s: &mut PageEditor, _: &Enter, _, cx| {
                    if s.popover_do(cx, |ed, doc, t, sel| ed.nested_enter(doc, t, sel)) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                w_.listener_for(&me, |s: &mut PageEditor, _: &Escape, _, cx| {
                    cx.stop_propagation();
                    s.popover_do(cx, exit);
                }),
            )
            .capture_action(
                w_.listener_for(&me, |s: &mut PageEditor, _: &SoftBreak, _, cx| {
                    cx.stop_propagation();
                    s.popover_do(cx, exit);
                }),
            )
            .capture_action(
                w_.listener_for(&me, |s: &mut PageEditor, _: &ExitBlock, _, cx| {
                    cx.stop_propagation();
                    s.popover_do(cx, exit);
                }),
            )
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &Tab, _, cx| {
                if s.popover_do(cx, |ed, doc, t, sel| ed.nested_tab(doc, t, sel, false)) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(
                w_.listener_for(&me, |s: &mut PageEditor, _: &Outdent, _, cx| {
                    if s.popover_do(cx, |ed, doc, t, sel| ed.nested_tab(doc, t, sel, true)) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                w_.listener_for(&me, |s: &mut PageEditor, _: &NavLeft, _, cx| {
                    if s.popover_do(cx, |ed, doc, t, sel| {
                        ed.nested_arrow(doc, t, sel, Dir::Left)
                    }) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                w_.listener_for(&me, |s: &mut PageEditor, _: &NavRight, _, cx| {
                    if s.popover_do(cx, |ed, doc, t, sel| {
                        ed.nested_arrow(doc, t, sel, Dir::Right)
                    }) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                w_.listener_for(&me, |s: &mut PageEditor, _: &NavUp, _, cx| {
                    if s.popover_do(cx, |ed, doc, t, sel| ed.nested_arrow(doc, t, sel, Dir::Up))
                    {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                w_.listener_for(&me, |s: &mut PageEditor, _: &NavDown, _, cx| {
                    if s.popover_do(cx, |ed, doc, t, sel| {
                        ed.nested_arrow(doc, t, sel, Dir::Down)
                    }) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(w_.listener_for(
                &me,
                |s: &mut PageEditor, _: &DeleteLeft, _, cx| {
                    let gone = s.popover_do(cx, |ed, doc, t, _| {
                        let empty = t.is_empty();
                        if empty {
                            ed.nested_replace(doc, t);
                            ed.nested_delete(doc);
                        }
                        empty
                    });
                    if gone {
                        cx.stop_propagation();
                    }
                },
            ))
            // The page keeps the history, so the field's own is not used.
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &Undo, _, cx| {
                cx.stop_propagation();
                s.popover_do(cx, |ed, doc, t, _| history(ed, doc, t, false));
            }))
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &Redo, _, cx| {
                cx.stop_propagation();
                s.popover_do(cx, |ed, doc, t, _| history(ed, doc, t, true));
            }));
        let hint = match n.kind {
            NestKind::Mermaid => ui::t!(cx, canvas.popover.mermaid),
            NestKind::Figure => SharedString::from("![alt](source \"caption\")"),
            NestKind::Link => "https://".into(),
            NestKind::Display | NestKind::Inline => ui::t!(cx, canvas.insert.latex.label),
        };
        let field = ui::named(div(), Role::Group, "popover-field", hint.clone());
        Some(
            pop.child(
                field.child(
                    text_area("popover-source")
                        .state(p.state.downgrade())
                        .placeholder(hint)
                        .caret_color(ink)
                        .text_color(ink)
                        .font_family(super::MONO)
                        .text_size(px(13.0))
                        .w_full()
                        .max_h(px(POPOVER_H - 2.0 * POPOVER_PAD)),
                ),
            ),
        )
    }

    fn language_menu(
        &self,
        entity: &Entity<Self>,
        doc: &Document,
        window: &Window,
        cx: &App,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let (m, node, rows) = self.ed.language_menu(doc)?;
        let Kind::Code { lang: current, .. } = &self.ed.nodes(doc).get(node)?.kind else {
            return None;
        };
        let laid = self.ed.laid.as_ref()?;
        let chip = laid.chips.iter().find(|c| c.para == node)?;
        let th = Theme::get(cx);
        // Only a pick that moved (by key or by opening) scrolls the list, so the wheel stays free to scroll it.
        if self.lang_shown.replace(Some(m)) != Some(m) {
            self.lang_scroll.scroll_to_item(m.pick);
        }
        let (above, below) = (
            self.to_window([chip.rect[0], chip.rect[1]]),
            self.to_window([chip.rect[0], chip.rect[1] + chip.rect[3]]),
        );
        let mut list = menu_list("language-list", &self.lang_scroll, &th);
        for (i, (label, value)) in rows.iter().enumerate() {
            let check = ui::icon(
                icons::CHECK,
                th.tokens.space.icon_sm,
                th.recipes.menu.item.rest.text.color,
            )
            .when(value != current, |c| c.invisible());
            let (pick, hover) = (entity.clone(), entity.clone());
            list = list.child(
                ui::menu_item_with(("language-row", i), check, label.to_string(), &th, cx)
                    .when(i == m.pick, |d| d.bg(th.tokens.palette.hover))
                    .on_mouse_move(move |_, _, cx| {
                        hover.update(cx, |s, cx| {
                            if s.ed.lang_menu.is_some_and(|m| m.pick != i) {
                                s.command(cx, |ed, _| {
                                    ed.lang_menu.iter_mut().for_each(|m| m.pick = i)
                                })
                            }
                        });
                    })
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        // Keeps the page's focus, so the menu's keys stay the page's.
                        window.prevent_default();
                        pick.update(cx, |s, cx| {
                            s.lang_pick(cx, Some(i));
                        });
                    }),
            );
        }
        Some(
            place(
                ui::menu(&th)
                    .id("language-menu")
                    .w(px(200.0))
                    .text_size(th.tokens.text.small),
                window,
                self.shown,
                below.x.max(px(self.shown.min[0] + 8.0)),
                [above.y, below.y],
            )
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(list),
        )
    }

    /// A drag handle on every boundary between two columns.
    fn column_resizers(
        &self,
        entity: &Entity<Self>,
        cx: &App,
    ) -> Vec<gpui::Stateful<gpui::Div>> {
        let Some(laid) = self.ed.laid.as_ref() else {
            return Vec::new();
        };
        let z = self.zoom;
        let mut out = Vec::new();
        for tb in &laid.tables {
            let (Some(first), Some(last)) = (tb.rows.first(), tb.rows.last()) else {
                continue;
            };
            for index in 0..tb.cols().saturating_sub(1) {
                let at = self.to_window([tb.x + tb.edges[index + 1], first.1]);
                let (e, node) = (entity.clone(), tb.node);
                out.push(
                    ui::named(
                        div(),
                        Role::Splitter,
                        SharedString::from(format!("column-resize-{node}-{index}")),
                        ui::t!(cx, canvas.tableBar.resizeColumn),
                    )
                    .absolute()
                    .left(at.x - px(4.0))
                    .top(at.y)
                    .w(px(8.0))
                    .h(px((last.1 + last.2 - first.1) * z))
                    .cursor_col_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        move |ev, window, cx| {
                            cx.stop_propagation();
                            window.prevent_default();
                            e.update(cx, |s, cx| {
                                let x = s.to_frame(ev.position)[0];
                                s.dragging = true;
                                s.command(cx, |ed, doc| ed.start_resize(doc, node, index, x));
                            });
                        },
                    ),
                );
            }
        }
        out
    }

    /// Outlines each language chip as a button with a chevron while the page is edited; clicks go through to the page, which opens the menu.
    fn chips(&self, cx: &App) -> Vec<gpui::Stateful<gpui::Div>> {
        let Some(laid) = self.ed.laid.as_ref() else {
            return Vec::new();
        };
        let th = Theme::get(cx);
        let open = self.ed.lang_menu.map(|m| m.id);
        laid.chips
            .iter()
            .map(|c| {
                let at = self.to_window([c.rect[0], c.rect[1]]);
                let z = self.zoom;
                let hover = th.tokens.palette.hover;
                div()
                    .id(("language-chip", c.para))
                    .absolute()
                    .left(at.x)
                    .top(at.y)
                    .w(px(c.rect[2] * z))
                    .h(px(c.rect[3] * z))
                    .rounded(px(5.0 * z))
                    .border_1()
                    .border_color(th.tokens.palette.border_strong)
                    .cursor_pointer()
                    .when(open == laid.paras.get(c.para).map(|p| p.id), |d| {
                        d.bg(hover)
                    })
                    .hover_style(move |s| s.bg(hover))
                    .flex()
                    .items_center()
                    .justify_end()
                    .pr(px(4.0 * z))
                    .child(ui::icon(icons::DOWN, px(10.0 * z), th.tokens.palette.muted))
            })
            .collect()
    }

    fn table_bar(
        &self,
        entity: &Entity<Self>,
        doc: &Document,
        ink: Hsla,
        paper: Hsla,
        cx: &App,
    ) -> Option<gpui::Div> {
        let cr = self.ed.cell_ref()?;
        let laid = self.ed.laid.as_ref()?;
        let tb = laid.table_box(cr.node)?;
        let (_, y, _) = *tb.rows.first()?;
        let at = self.to_window([tb.x, y]);
        let Kind::Table(t) = &self.ed.nodes(doc).get(cr.node)?.kind else {
            return None;
        };
        let align = t.align.get(cr.col).copied().unwrap_or_default();
        let cmd = |c: TableCmd| {
            let e = entity.clone();
            move |_: &mut Window, cx: &mut App| {
                e.update(cx, |s, cx| {
                    s.command(cx, move |ed, doc| ed.table_cmd(doc, c))
                });
            }
        };
        let bar = panel(ink, paper, 8.0)
            .left(at.x.max(px(self.shown.min[0] + 8.0)))
            .top((at.y - px(40.0)).max(px(self.shown.min[1] + 4.0)))
            .p(px(4.0))
            .gap(px(2.0))
            .flex()
            .child(button(
                "+Row",
                ui::t!(cx, canvas.tableBar.addRow),
                false,
                ink,
                cmd(TableCmd::AddRow { below: true }),
            ))
            .child(button(
                "-Row",
                ui::t!(cx, canvas.tableBar.removeRow),
                false,
                ink,
                cmd(TableCmd::RemoveRow),
            ))
            .child(button(
                "Row up",
                ui::t!(cx, canvas.tableBar.rowUp),
                false,
                ink,
                cmd(TableCmd::MoveRow { down: false }),
            ))
            .child(button(
                "Row down",
                ui::t!(cx, canvas.tableBar.rowDown),
                false,
                ink,
                cmd(TableCmd::MoveRow { down: true }),
            ))
            .child(button(
                "+Col",
                ui::t!(cx, canvas.tableBar.addCol),
                false,
                ink,
                cmd(TableCmd::AddCol { right: true }),
            ))
            .child(button(
                "-Col",
                ui::t!(cx, canvas.tableBar.removeCol),
                false,
                ink,
                cmd(TableCmd::RemoveCol),
            ))
            .child(button(
                "Col left",
                ui::t!(cx, canvas.tableBar.colLeft),
                false,
                ink,
                cmd(TableCmd::MoveCol { right: false }),
            ))
            .child(button(
                "Col right",
                ui::t!(cx, canvas.tableBar.colRight),
                false,
                ink,
                cmd(TableCmd::MoveCol { right: true }),
            ))
            .child(button(
                "Left",
                ui::t!(cx, canvas.tableBar.alignLeft),
                align == Align::Left,
                ink,
                cmd(TableCmd::Align(Align::Left)),
            ))
            .child(button(
                "Center",
                ui::t!(cx, canvas.tableBar.alignCenter),
                align == Align::Center,
                ink,
                cmd(TableCmd::Align(Align::Center)),
            ))
            .child(button(
                "Right",
                ui::t!(cx, canvas.tableBar.alignRight),
                align == Align::Right,
                ink,
                cmd(TableCmd::Align(Align::Right)),
            ))
            .child(button(
                "Delete",
                ui::t!(cx, canvas.selectionToolbar.delete),
                false,
                ink,
                cmd(TableCmd::Delete),
            ));
        Some(bar)
    }

    fn run_style(&self, doc: &Document, ink: Hsla, paper: Hsla, cx: &App) -> Controls {
        let marks = self.ed.shown_marks(doc);
        let extra = marks.extra();
        let custom = ui::t!(cx, canvas.textFormatting.custom);
        let sans = ui::t!(cx, canvas.textFormatting.sans);
        let serif = ui::t!(cx, canvas.textFormatting.serif);
        let mono = ui::t!(cx, canvas.textFormatting.mono);
        let family = match extra.family.as_deref() {
            None => sans.clone(),
            Some(SERIF) => serif.clone(),
            Some(MONO_STACK) => mono.clone(),
            Some(_) => custom,
        };
        let ink_rgb = crate::palette::ink(&Theme::get(cx));
        let mut colors = vec![(None, srgb(ink_rgb))];
        let shown = extra
            .color
            .map_or(ink, |i| srgb(Palette::of(doc).rgb(i, ink_rgb)));
        let rgbs = PRESETS.into_iter().chain(self.saved_colors.iter().copied());
        colors.extend(rgbs.map(|c| (Some(c), srgb(c))));
        Controls {
            family,
            fonts: vec![
                (sans, None),
                (serif, Some(SERIF.into())),
                (mono, Some(MONO_STACK.into())),
            ],
            // Body text is 16 px, which is 12 pt.
            size: extra.size.unwrap_or(12),
            sizes: (6, 96, 1),
            color: shown,
            colors,
            menu: self.style_menu.clone(),
            ink,
            paper,
        }
    }

    fn restyle(&self, entity: &Entity<Self>) -> Rc<dyn Fn(TextEdit, &mut Window, &mut App)> {
        let entity = entity.clone();
        Rc::new(move |edit, _, cx| {
            entity.update(cx, |s, cx| {
                s.with_doc(cx, |ed, doc| {
                    let edit = match edit {
                        TextEdit::Bold(on) => MarkEdit::Bold(on),
                        TextEdit::Italic(on) => MarkEdit::Italic(on),
                        TextEdit::Underline(on) => MarkEdit::Underline(on),
                        TextEdit::Family(f) => {
                            MarkEdit::Family(f.map(|f| f.to_string().into()))
                        }
                        TextEdit::Size(s) => MarkEdit::Size(Some(s)),
                        TextEdit::Color(rgb) => {
                            let slot = rgb.map(|rgb| crate::palette::declare(doc, rgb));
                            MarkEdit::Color(slot)
                        }
                    };
                    ed.restyle(doc, edit);
                });
            });
        })
    }

    fn toolbar(
        &self,
        entity: &Entity<Self>,
        doc: &Document,
        ink: Hsla,
        paper: Hsla,
        cx: &App,
    ) -> Option<gpui::Div> {
        let (lo, hi) = self.ed.sel();
        let nodes = self.ed.nodes(doc);
        if self.dragging
            || self.ed.marked.is_some()
            || self.pop.is_some()
            || self.ed.slash(doc).is_some()
        {
            return None;
        }
        let cell = self.ed.cell_ref();
        let at = if let Some(cr) = cell {
            if self.ed.cell_sel().is_empty()
                && self.ed.cell.as_ref().is_none_or(|c| c.from.is_none())
            {
                return None;
            }
            // Below the cell, where the table's own bar is not.
            let tb = self.ed.laid.as_ref()?.table_box(cr.node)?;
            let [x, y, _, h] = tb.cell_box(cr.row, cr.col)?.1;
            let at = self.to_window([x, y + h]);
            point(at.x, at.y + px(4.0))
        } else {
            if self.ed.collapsed() || !nodes.get(lo.node)?.kind.is_rich() {
                return None;
            }
            let c = self.ed.laid.as_ref()?.caret(lo, false)?;
            let at = self.to_window([c.x, c.y]);
            point(at.x, (at.y - px(40.0)).max(px(self.shown.min[1] + 4.0)))
        };
        let on = |m: Mark| match cell {
            Some(_) => self.ed.all_cells_marked(doc, |x| m.get(x)),
            None => keys::all_marked(nodes, lo, hi, |x| m.get(x)),
        };
        let level = match nodes[lo.node].kind {
            Kind::Heading(l) => l,
            _ => 0,
        };
        let linked = match cell {
            Some(_) => self.ed.all_cells_marked(doc, |m| m.link().is_some()),
            None => keys::all_marked(nodes, lo, hi, |m| m.link().is_some()),
        };
        let cmd = |f: fn(&mut PageEdit, &mut Document)| {
            let e = entity.clone();
            move |_: &mut Window, cx: &mut App| {
                e.update(cx, |s, cx| s.command(cx, f));
            }
        };
        let bar = panel(ink, paper, 8.0)
            .left(at.x.max(px(self.shown.min[0] + 8.0)))
            .top(at.y)
            .p(px(4.0))
            .gap(px(2.0))
            .flex()
            .child(button(
                "B",
                "B",
                on(Mark::Bold),
                ink,
                cmd(|ed, doc| ed.toggle(doc, Mark::Bold)),
            ))
            .child(button(
                "I",
                "I",
                on(Mark::Italic),
                ink,
                cmd(|ed, doc| ed.toggle(doc, Mark::Italic)),
            ))
            .child(button(
                "U",
                "U",
                on(Mark::Underline),
                ink,
                cmd(|ed, doc| ed.toggle(doc, Mark::Underline)),
            ))
            .child(button(
                "S",
                "S",
                on(Mark::Strike),
                ink,
                cmd(|ed, doc| ed.toggle(doc, Mark::Strike)),
            ))
            .child(button(
                "Code",
                ui::t!(cx, canvas.textToolbar.code),
                on(Mark::Code),
                ink,
                cmd(|ed, doc| ed.toggle(doc, Mark::Code)),
            ))
            .child(button(
                "Link",
                ui::t!(cx, canvas.slashInsert.link.title),
                linked,
                ink,
                cmd(|ed, doc| ed.link(doc)),
            ))
            .when(cell.is_none(), |bar| {
                bar.child(button(
                    "H1",
                    "H1",
                    level == 1,
                    ink,
                    cmd(|ed, doc| ed.block(doc, Kind::Heading(1))),
                ))
                .child(button(
                    "H2",
                    "H2",
                    level == 2,
                    ink,
                    cmd(|ed, doc| ed.block(doc, Kind::Heading(2))),
                ))
                .child(button(
                    "H3",
                    "H3",
                    level == 3,
                    ink,
                    cmd(|ed, doc| ed.block(doc, Kind::Heading(3))),
                ))
            })
            .child(self.spacing_control(entity, doc, ink, paper, cx));
        Some(
            self.run_style(doc, ink, paper, cx)
                .append_to(bar, cx, self.restyle(entity)),
        )
    }
}
