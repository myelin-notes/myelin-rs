use std::{cell::Cell, ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, AppContext, Bounds, ColorExt, Focusable, PaintQuad, ClipboardEntry, ClipboardItem, Context, ExternalPaths, DispatchPhase, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, FontWeight, Hsla, InteractiveElement, IntoElement, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Styled, UTF16Selection, WeakEntity, Window, canvas, div, point, px, size,
};
use gpui::prelude::FluentBuilder;
use gpui_elements::editable_text::{EditableTextState, StringStorage, actions::*, text_area};
use myelin_core::{doc::Document, table::Align};

use super::{
    layout::CellRef,
    input::{Dir, page, PageEdit, TableCmd, Unit, utf8_to_utf16, utf16_to_utf8},
    highlight,
    keys::{self, Mark},
    markdown::{NestKind, Nested},
    syntax::{Kind, row_at},
};
use crate::view::CanvasView;

pub const CONTEXT: &str = "PageEdit";

/// (file stem, bytes) of each readable file; non-images are rejected when inserted.
fn read_images(paths: &[std::path::PathBuf]) -> Vec<(String, Vec<u8>)> {
    paths.iter().filter_map(|p| Some((p.file_stem()?.to_string_lossy().into_owned(), std::fs::read(p).ok()?))).collect()
}

/// Gives the page the popover's text, then leaves the source.
fn exit(ed: &mut PageEdit, doc: &mut Document, text: &str, sel: Range<usize>) -> bool {
    ed.nested_replace(doc, text, sel);
    ed.nested_exit(doc);
    true
}

fn history(ed: &mut PageEdit, doc: &mut Document, text: &str, sel: Range<usize>, redo: bool) -> bool {
    ed.nested_replace(doc, text, sel);
    ed.undo(doc, redo);
    true
}

/// Selects `sel` in a text field.
fn select(s: &mut EditableTextState, sel: &Range<usize>, cx: &mut Context<EditableTextState>) {
    s.move_to(sel.start, cx);
    if !sel.is_empty() {
        s.select_to(sel.end, cx);
    }
}

gpui::actions!(page_edit, [SoftBreak, ExitBlock, Outdent, PageUp, PageDown, SelectPageUp, SelectPageDown, Bold, Italic, Code, Strike, Link]);

/// The popover that edits a formula's or diagram's source; the page's own key context does not reach it.
const POPOVER_CONTEXT: &str = "PagePopover";
const POPOVER_H: f32 = 330.0;
const POPOVER_PAD: f32 = 8.0;
const POPOVER_CHIP_H: f32 = 22.0;

pub fn bindings() -> Vec<KeyBinding> {
    let mut keys: Vec<KeyBinding> = default_bindings()
        .with::<SoftBreak>("shift-enter")
        .with::<ExitBlock>("secondary-enter")
        .with::<Outdent>("shift-tab")
        .with::<PageUp>("pageup")
        .with::<PageDown>("pagedown")
        .with::<SelectPageUp>("shift-pageup")
        .with::<SelectPageDown>("shift-pagedown")
        .with::<Bold>("secondary-b")
        .with::<Italic>("secondary-i")
        .with::<Code>("secondary-e")
        .with::<Strike>("secondary-shift-x")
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

/// The text field of a popover, and what it and the page last agreed on: the text and the selection in it.
struct Popover {
    state: Entity<EditableTextState>,
    agreed: (String, Range<usize>),
    was_focused: bool,
    _observe: gpui::Subscription,
}

/// Drives one page's edit session from input events; the renderer feeds it the layout each frame.
pub struct PageEditor {
    view: WeakEntity<CanvasView>,
    pub ed: PageEdit,
    pub focus: FocusHandle,
    /// Window position of the frame's top-left, and window pixels per frame unit.
    pub origin: [f32; 2],
    pub zoom: f32,
    dragging: bool,
    /// Selection mirrored for the renderer, which lays out revealed syntax around it.
    shared: Rc<Cell<(usize, usize)>>,
    /// Copy of the page text so input-method queries never reach into the canvas view.
    mirror: String,
    /// The cell being edited, for input-method geometry.
    cell_ref: Option<CellRef>,
    pop: Option<Popover>,
}

impl PageEditor {
    pub fn new(view: WeakEntity<CanvasView>, ed: PageEdit, focus: FocusHandle, shared: Rc<Cell<(usize, usize)>>, mirror: String) -> Self {
        shared.set((ed.anchor, ed.head));
        Self { view, ed, focus, origin: [0.0; 2], zoom: 1.0, dragging: false, shared, mirror, cell_ref: None, pop: None }
    }

    /// Runs `f` on the editing state and the document, then publishes the result.
    fn with_doc<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut PageEdit, &mut Document) -> R) -> Option<R> {
        let view = self.view.upgrade()?;
        let ed = &mut self.ed;
        let mut mirror = String::new();
        let mut cell_ref = None;
        let r = view.update(cx, |v, vcx| {
            ed.sync(&v.doc);
            let r = f(ed, &mut v.doc);
            mirror = ed.active_text(&v.doc).to_owned();
            cell_ref = ed.cell_ref(&v.doc);
            vcx.notify();
            r
        });
        (self.mirror, self.cell_ref) = (mirror, cell_ref);
        self.shared.set((self.ed.anchor, self.ed.head));
        cx.notify();
        Some(r)
    }

    pub fn publish(&mut self, doc: &Document) {
        self.ed.sync(doc);
        self.mirror = self.ed.active_text(doc).to_owned();
        self.cell_ref = self.ed.cell_ref(doc);
        self.shared.set((self.ed.anchor, self.ed.head));
    }

    fn to_frame(&self, p: Point<Pixels>) -> [f32; 2] {
        [(p.x.as_f32() - self.origin[0]) / self.zoom, (p.y.as_f32() - self.origin[1]) / self.zoom]
    }

    fn to_window(&self, p: [f32; 2]) -> Point<Pixels> {
        point(px(self.origin[0] + p[0] * self.zoom), px(self.origin[1] + p[1] * self.zoom))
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
        self.with_doc(cx, |ed, doc| ed.slash(doc).is_some()).unwrap_or(false)
    }

    fn slash_move(&mut self, cx: &mut Context<Self>, by: isize) {
        self.with_doc(cx, |ed, doc| {
            if let Some((_, items)) = ed.slash(doc) {
                ed.slash_pick = (ed.slash_pick as isize + by).rem_euclid(items.len() as isize) as usize;
            }
        });
    }

    fn slash_pick(&mut self, cx: &mut Context<Self>, at: Option<usize>) -> bool {
        self.with_doc(cx, |ed, doc| {
            let Some((a, items)) = ed.slash(doc) else { return false };
            let item = items[at.unwrap_or(ed.slash_pick).min(items.len() - 1)];
            ed.pick_slash(doc, &a, item);
            true
        })
        .unwrap_or(false)
    }

    /// Brings the popover in step with the page once a frame: it opens while the caret is in a formula's or diagram's source, follows the page when the text moved under it (undo, someone else's edit), and gives the page what was typed in it. `true` when the page changed.
    pub fn sync_popover(&mut self, doc: &mut Document, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(n) = self.ed.nested(doc) else {
            if self.pop.take().is_some() {
                window.focus(&self.focus, cx);
            }
            return false;
        };
        let body = self.ed.text(doc)[n.body.clone()].to_owned();
        let sel = self.ed.sel();
        let sel = sel.start - n.body.start..sel.end - n.body.start;
        let Some(m) = self.pop.as_mut() else {
            let state = cx.new(|cx| EditableTextState::new(StringStorage::from(body.as_str()), cx));
            // The page takes what is typed on its next frame.
            let observe = cx.observe(&state, |s, _, cx| {
                if let Some(v) = s.view.upgrade() {
                    v.update(cx, |_, vcx| vcx.notify());
                }
            });
            state.update(cx, |s, cx| select(s, &sel, cx));
            window.focus(&state.read(cx).focus_handle(cx), cx);
            self.pop = Some(Popover { state, agreed: (body, sel), was_focused: false, _observe: observe });
            return false;
        };
        let (text, typed) = (m.state.read(cx).as_str().to_owned(), m.state.read(cx).selected_byte_range());
        let mut changed = false;
        if (text.as_str(), &typed) != (m.agreed.0.as_str(), &m.agreed.1) {
            self.ed.nested_replace(doc, &text, typed.clone());
            m.agreed = (text, typed);
            changed = true;
        } else if body != m.agreed.0 || sel != m.agreed.1 {
            m.state.update(cx, |s, cx| {
                if s.as_str() != body {
                    s.emplace(&body, cx);
                }
                select(s, &sel, cx);
            });
            m.agreed = (body, sel);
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
    fn popover_do(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut PageEdit, &mut Document, &str, Range<usize>) -> bool) -> bool {
        let Some(m) = &self.pop else { return false };
        let (text, sel) = (m.state.read(cx).as_str().to_owned(), m.state.read(cx).selected_byte_range());
        self.with_doc(cx, |ed, doc| f(ed, doc, &text, sel)).unwrap_or(false)
    }

    fn lang_open(&mut self, cx: &mut Context<Self>) -> bool {
        self.with_doc(cx, |ed, _| ed.lang_menu.is_some()).unwrap_or(false)
    }

    fn lang_pick(&mut self, cx: &mut Context<Self>, at: Option<usize>) -> bool {
        self.with_doc(cx, |ed, doc| ed.pick_language(doc, at)).unwrap_or(false)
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
            let at = laid.paras[chip.para].src.start;
            self.with_doc(cx, |ed, doc| ed.toggle_language(doc, at));
            return;
        }
        self.dragging = self.with_doc(cx, |ed, doc| ed.click(doc, p, e.click_count, e.modifiers.shift)).unwrap_or(false);
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.dragging {
            let p = self.to_frame(e.position);
            self.with_doc(cx, |ed, doc| ed.drag(doc, p));
        }
    }

    fn command(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut PageEdit, &mut Document)) {
        self.with_doc(cx, f);
    }

    fn copy(&mut self, cx: &mut Context<Self>, cut: bool) {
        let Some(s) = self.with_doc(cx, |ed, doc| {
            let s = ed.selected(doc).to_owned();
            if cut && !s.is_empty() {
                ed.insert(doc, None, "");
                doc.page_undo_boundary(ed.id);
            }
            s
        }) else {
            return;
        };
        if !s.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(s));
        }
    }

    // ponytail: paste is plain text or images; converting rich clipboard HTML to markdown waits until it is needed.
    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        if let Some(s) = item.text() {
            self.with_doc(cx, |ed, doc| ed.paste(doc, &s));
            return;
        }
        let images = item.entries().iter().flat_map(|e| match e {
            ClipboardEntry::Image(i) => vec![("image".to_owned(), i.bytes.clone())],
            ClipboardEntry::ExternalPaths(p) => read_images(p.paths()),
            ClipboardEntry::String(_) => Vec::new(),
        });
        self.insert_images(cx, images.collect());
    }

    fn insert_images(&mut self, cx: &mut Context<Self>, images: Vec<(String, Vec<u8>)>) {
        if !images.is_empty() {
            self.with_doc(cx, |ed, doc| images.into_iter().for_each(|(name, bytes)| ed.paste_image(doc, &name, bytes.into())));
        }
    }
}

impl EntityInputHandler for PageEditor {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let t = &self.mirror;
        let r = utf16_to_utf8(t, range.start)..utf16_to_utf8(t, range.end);
        *adjusted = Some(utf8_to_utf16(t, r.start)..utf8_to_utf16(t, r.end));
        Some(t[r].to_owned())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let (t, s) = (&self.mirror, self.ed.input_sel());
        let reversed = self.ed.cell.as_ref().map_or(self.ed.head < self.ed.anchor, |c| c.head < c.anchor);
        Some(UTF16Selection { range: utf8_to_utf16(t, s.start)..utf8_to_utf16(t, s.end), reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let m = self.ed.marked.as_ref()?;
        Some(utf8_to_utf16(&self.mirror, m.start)..utf8_to_utf16(&self.mirror, m.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.ed.marked = None;
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, with: &str, _: &mut Window, cx: &mut Context<Self>) {
        let r = range.map(|r| utf16_to_utf8(&self.mirror, r.start)..utf16_to_utf8(&self.mirror, r.end));
        self.with_doc(cx, |ed, doc| ed.insert(doc, r, with));
    }

    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, with: &str, sel: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        let r = range.map(|r| utf16_to_utf8(&self.mirror, r.start)..utf16_to_utf8(&self.mirror, r.end));
        let sel = sel.map(|s| utf16_to_utf8(with, s.start)..utf16_to_utf8(with, s.end));
        self.with_doc(cx, |ed, doc| ed.mark(doc, r, with, sel));
    }

    fn bounds_for_range(&mut self, range: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let at = utf16_to_utf8(&self.mirror, range.start);
        let laid = self.ed.laid.as_ref()?;
        let c = match &self.cell_ref {
            Some(cr) => laid.cell_caret(*cr, at)?,
            None => laid.caret(at, false)?,
        };
        Some(Bounds::new(self.to_window([c.x, c.y]), size(px(1.0), px(c.h * self.zoom))))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let (laid, p) = (self.ed.laid.as_ref()?, self.to_frame(p));
        let off = match &self.cell_ref {
            Some(cr) => laid.cell_hit_in(*cr, p),
            None => laid.hit(p).off,
        };
        Some(utf8_to_utf16(&self.mirror, off))
    }
}

macro_rules! on {
    ($el:expr, $entity:expr, $window:expr, $ty:ty, |$s:ident, $w:ident, $cx:ident| $body:expr) => {
        $el.on_action($window.listener_for($entity, |$s: &mut PageEditor, _: &$ty, $w: &mut Window, $cx: &mut Context<PageEditor>| {
            let _ = (&$s, &$w, &$cx);
            $body
        }))
    };
}

fn button(label: &'static str, on: bool, ink: Hsla, run: impl Fn(&mut Window, &mut App) + 'static) -> gpui::Stateful<gpui::Div> {
    let b = div().id(label).px(px(7.0)).py(px(3.0)).rounded(px(5.0)).text_size(px(13.0)).text_color(ink).child(label);
    let b = if on { b.bg(ink.opacity(0.15)) } else { b };
    let b = match label {
        "B" => b.font_weight(FontWeight::BOLD),
        "I" => b.italic(),
        "S" => b.line_through(),
        _ => b,
    };
    b.on_mouse_down(MouseButton::Left, move |_, window, cx| {
        cx.stop_propagation();
        run(window, cx);
    })
}

impl PageEditor {
    /// The editing surface for the frame: selection and caret painting, pointer and input-method wiring, key actions, the slash menu and the selection toolbar.
    pub fn element(&self, entity: &Entity<Self>, doc: &Document, window: &mut Window, rect_px: [f32; 4], ink: Hsla, paper: Hsla) -> AnyElement {
        let (laid, sel, end, marked) = (self.ed.laid.clone(), self.ed.sel(), self.ed.end, self.ed.marked.clone());
        // The popover has the caret, not the page.
        let in_popover = self.pop.is_some();
        let cell = self.ed.cell_ref(doc).zip(self.ed.cell.clone());
        let (origin, zoom, focus) = (self.origin, self.zoom, self.focus.clone());
        let me = entity.clone();
        let paint_entity = entity.clone();
        let surface = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, paint_entity.clone()), cx);
                let to_px = |r: [f32; 4]| Bounds::new(point(px(origin[0] + r[0] * zoom), px(origin[1] + r[1] * zoom)), size(px(r[2] * zoom), px(r[3] * zoom)));
                if let (Some(laid), Some((cr, c))) = (&laid, &cell) {
                    let r = c.anchor.min(c.head)..c.anchor.max(c.head);
                    for (_, q) in laid.cell_rects(*cr, r.clone()) {
                        window.paint_quad(PaintQuad::new(to_px(q)).background(ink.opacity(0.25)));
                    }
                    if let Some(m) = &marked {
                        for (_, q) in laid.cell_rects(*cr, m.clone()) {
                            window.paint_quad(PaintQuad::new(to_px([q[0], q[1] + q[3] - 1.5, q[2], 1.5 / zoom])).background(ink));
                        }
                    }
                    if r.is_empty()
                        && let Some(k) = laid.cell_caret(*cr, c.head)
                    {
                        window.paint_quad(PaintQuad::new(to_px([k.x, k.y, 1.5 / zoom.max(0.5), k.h])).background(ink));
                    }
                } else if let Some(laid) = laid.as_ref().filter(|_| !in_popover) {
                    for (_, r) in laid.rects(sel.clone()) {
                        window.paint_quad(PaintQuad::new(to_px(r)).background(ink.opacity(0.25)));
                    }
                    if let Some(m) = &marked {
                        for (_, r) in laid.rects(m.clone()) {
                            window.paint_quad(PaintQuad::new(to_px([r[0], r[1] + r[3] - 1.5, r[2], 1.5 / zoom])).background(ink));
                        }
                    }
                    if sel.is_empty()
                        && let Some(c) = laid.caret(sel.start, end)
                    {
                        window.paint_quad(PaintQuad::new(to_px([c.x, c.y, 1.5 / zoom.max(0.5), c.h])).background(ink));
                    }
                }
                window.on_mouse_event({
                    let (e, focus) = (paint_entity.clone(), focus.clone());
                    move |ev: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left && bounds.contains(&ev.position) {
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
                            e.update(cx, |s, _| s.dragging = false);
                        }
                    }
                });
            },
        )
        .absolute()
        .size_full();

        let mut root = div().absolute().left(px(rect_px[0])).top(px(rect_px[1])).w(px(rect_px[2])).h(px(rect_px[3])).key_context(CONTEXT).track_focus(&self.focus).child(surface);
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
        root = on!(root, e, w, Enter, |s, w, cx| if !s.lang_pick(cx, None) && !s.slash_pick(cx, None) {
            s.command(cx, |ed, doc| ed.enter(doc, false));
        });
        root = on!(root, e, w, SoftBreak, |s, w, cx| s.command(cx, |ed, doc| ed.enter(doc, true)));
        root = on!(root, e, w, ExitBlock, |s, w, cx| s.command(cx, |ed, doc| ed.exit_block(doc)));
        root = on!(root, e, w, Tab, |s, w, cx| if !s.lang_pick(cx, None) && !s.slash_pick(cx, None) {
            s.command(cx, |ed, doc| ed.tab(doc, false));
        });
        root = on!(root, e, w, Outdent, |s, w, cx| s.command(cx, |ed, doc| ed.tab(doc, true)));
        root = on!(root, e, w, DeleteLeft, |s, w, cx| s.command(cx, |ed, doc| ed.delete(doc, true, Unit::Grapheme)));
        root = on!(root, e, w, DeleteRight, |s, w, cx| s.command(cx, |ed, doc| ed.delete(doc, false, Unit::Grapheme)));
        root = on!(root, e, w, DeleteWordLeft, |s, w, cx| s.command(cx, |ed, doc| ed.delete(doc, true, Unit::Word)));
        root = on!(root, e, w, DeleteWordRight, |s, w, cx| s.command(cx, |ed, doc| ed.delete(doc, false, Unit::Word)));
        root = on!(root, e, w, DeleteToLineStart, |s, w, cx| s.command(cx, |ed, doc| ed.delete(doc, true, Unit::Line)));
        root = on!(root, e, w, DeleteToLineEnd, |s, w, cx| s.command(cx, |ed, doc| ed.delete(doc, false, Unit::Line)));
        root = on!(root, e, w, NavLeft, |s, w, cx| s.go(cx, Dir::Left, false));
        root = on!(root, e, w, NavRight, |s, w, cx| s.go(cx, Dir::Right, false));
        root = on!(root, e, w, NavUp, |s, w, cx| if s.lang_open(cx) { s.command(cx, |ed, doc| ed.move_language(doc, -1)) } else if s.slash_open(cx) { s.slash_move(cx, -1) } else { s.go(cx, Dir::Up, false) });
        root = on!(root, e, w, NavDown, |s, w, cx| if s.lang_open(cx) { s.command(cx, |ed, doc| ed.move_language(doc, 1)) } else if s.slash_open(cx) { s.slash_move(cx, 1) } else { s.go(cx, Dir::Down, false) });
        root = on!(root, e, w, NavLineStart, |s, w, cx| s.go(cx, Dir::LineStart, w.modifiers().shift));
        root = on!(root, e, w, NavLineEnd, |s, w, cx| s.go(cx, Dir::LineEnd, w.modifiers().shift));
        root = on!(root, e, w, NavDocumentStart, |s, w, cx| s.go(cx, Dir::DocStart, false));
        root = on!(root, e, w, NavDocumentEnd, |s, w, cx| s.go(cx, Dir::DocEnd, false));
        root = on!(root, e, w, NavWordLeft, |s, w, cx| s.go(cx, Dir::WordLeft, false));
        root = on!(root, e, w, NavWordRight, |s, w, cx| s.go(cx, Dir::WordRight, false));
        root = on!(root, e, w, PageUp, |s, w, cx| s.go(cx, Dir::PageUp, false));
        root = on!(root, e, w, PageDown, |s, w, cx| s.go(cx, Dir::PageDown, false));
        root = on!(root, e, w, SelectLeft, |s, w, cx| s.go(cx, Dir::Left, true));
        root = on!(root, e, w, SelectRight, |s, w, cx| s.go(cx, Dir::Right, true));
        root = on!(root, e, w, SelectUp, |s, w, cx| s.go(cx, Dir::Up, true));
        root = on!(root, e, w, SelectDown, |s, w, cx| s.go(cx, Dir::Down, true));
        root = on!(root, e, w, SelectDocumentStart, |s, w, cx| s.go(cx, Dir::DocStart, true));
        root = on!(root, e, w, SelectDocumentEnd, |s, w, cx| s.go(cx, Dir::DocEnd, true));
        root = on!(root, e, w, SelectWordLeft, |s, w, cx| s.go(cx, Dir::WordLeft, true));
        root = on!(root, e, w, SelectWordRight, |s, w, cx| s.go(cx, Dir::WordRight, true));
        root = on!(root, e, w, SelectPageUp, |s, w, cx| s.go(cx, Dir::PageUp, true));
        root = on!(root, e, w, SelectPageDown, |s, w, cx| s.go(cx, Dir::PageDown, true));
        root = on!(root, e, w, SelectAll, |s, w, cx| s.command(cx, |ed, doc| ed.select_all(doc)));
        root = on!(root, e, w, Copy, |s, w, cx| s.copy(cx, false));
        root = on!(root, e, w, Cut, |s, w, cx| s.copy(cx, true));
        root = on!(root, e, w, Paste, |s, w, cx| s.paste(cx));
        root = on!(root, e, w, Undo, |s, w, cx| s.command(cx, |ed, doc| ed.undo(doc, false)));
        root = on!(root, e, w, Redo, |s, w, cx| s.command(cx, |ed, doc| ed.undo(doc, true)));
        root = on!(root, e, w, Bold, |s, w, cx| s.command(cx, |ed, doc| ed.toggle(doc, Mark::Bold)));
        root = on!(root, e, w, Italic, |s, w, cx| s.command(cx, |ed, doc| ed.toggle(doc, Mark::Italic)));
        root = on!(root, e, w, Code, |s, w, cx| s.command(cx, |ed, doc| ed.toggle(doc, Mark::Code)));
        root = on!(root, e, w, Strike, |s, w, cx| s.command(cx, |ed, doc| ed.toggle(doc, Mark::Strike)));
        root = on!(root, e, w, Link, |s, w, cx| s.command(cx, |ed, doc| ed.link(doc)));
        root = on!(root, e, w, ShowCharacterPalette, |s, w, cx| w.show_character_palette());

        root = root.on_drop::<ExternalPaths>({
            let e = me.clone();
            move |paths, _, cx| e.update(cx, |s, cx| s.insert_images(cx, read_images(paths.paths())))
        });
        let mut out = div().absolute().size_full().child(root);
        if let Some(menu) = self.slash_menu(entity, doc, ink, paper) {
            out = out.child(menu);
        }
        // The language menu of a diagram opens over its popover.
        if let Some(pop) = self.popover(entity, window, rect_px, ink, paper) {
            out = out.child(pop);
        }
        if let Some(menu) = self.language_menu(entity, doc, window, rect_px, ink, paper) {
            out = out.child(menu);
        }
        if let Some(bar) = self.toolbar(entity, doc, ink, paper) {
            out = out.child(bar);
        }
        if let Some(bar) = self.table_bar(entity, doc, ink, paper) {
            out = out.child(bar);
        }
        out.into_any_element()
    }

    fn slash_menu(&self, entity: &Entity<Self>, doc: &Document, ink: Hsla, paper: Hsla) -> Option<gpui::Div> {
        const SHOWN: usize = 8;
        let (a, items) = self.ed.slash(doc)?;
        let c = self.ed.laid.as_ref()?.caret(a.range.start, false)?;
        let at = self.to_window([c.x, c.y + c.h]);
        let pick = self.ed.slash_pick.min(items.len() - 1);
        let first = (pick + 1).saturating_sub(SHOWN);
        let mut menu = div()
            .absolute()
            .left(at.x)
            .top(at.y + px(4.0))
            .w(px(220.0))
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(paper)
            .border_1()
            .border_color(ink.opacity(0.2))
            .shadow_md()
            .flex()
            .flex_col();
        for (i, item) in items.iter().enumerate().skip(first).take(SHOWN) {
            let e = entity.clone();
            let row = div()
                .id(item.title)
                .flex()
                .justify_between()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .text_size(px(13.0))
                .text_color(ink)
                .when(i == pick, |d| d.bg(ink.opacity(0.12)))
                .child(item.title)
                .child(div().text_color(ink.opacity(0.5)).child(item.detail))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    e.update(cx, |s, cx| {
                        s.slash_pick(cx, Some(i));
                    });
                });
            menu = menu.child(row);
        }
        Some(menu)
    }

    /// Where the popover of the source the caret is in goes, in window pixels: left, top and width. A block's is under it and as wide, an inline formula's starts at the formula.
    fn popover_frame(&self, window: &Window, rect_px: [f32; 4]) -> Option<(Nested, f32, f32, f32)> {
        const MIN_W: f32 = 240.0;
        let laid = self.ed.laid.as_ref()?;
        let n = laid.nested(self.ed.sel())?;
        let obj = laid.objects.iter().find(|o| o.edit.as_ref() == Some(&n.body))?;
        let (left, width) = match laid.lines.iter().find(|l| l.src == n.body).filter(|_| n.block()) {
            Some(l) => (l.pos[0], rect_px[2] / self.zoom - 2.0 * l.pos[0]),
            None => (obj.rect[0], obj.rect[2]),
        };
        let (at, w) = (self.to_window([left, obj.rect[1] + obj.rect[3]]), (width * self.zoom).max(MIN_W));
        let vp = window.viewport_size();
        let (x, y) = (at.x.as_f32().min(vp.width.as_f32() - w - 8.0).max(8.0), (at.y.as_f32() + 6.0).min(vp.height.as_f32() - POPOVER_H - 8.0).max(8.0));
        Some((n, x, y, w))
    }

    /// The source editor of the formula or diagram the caret is in; a diagram's has its language chip above the text.
    fn popover(&self, entity: &Entity<Self>, window: &mut Window, rect_px: [f32; 4], ink: Hsla, paper: Hsla) -> Option<gpui::Div> {
        let p = self.pop.as_ref()?;
        let (n, x, y, w) = self.popover_frame(window, rect_px)?;
        let me = entity.clone();
        let w_ = &*window;
        let mut pop = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .p(px(POPOVER_PAD))
            .rounded(px(10.0))
            .bg(paper)
            .border_1()
            .border_color(ink.opacity(0.2))
            .shadow_md()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .key_context(POPOVER_CONTEXT)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // The page's keys that the field would otherwise take.
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &Enter, _, cx| {
                if s.lang_pick(cx, None) || s.popover_do(cx, |ed, doc, t, sel| ed.nested_enter(doc, t, sel)) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &Escape, _, cx| {
                cx.stop_propagation();
                if s.lang_open(cx) {
                    s.command(cx, |ed, _| ed.lang_menu = None);
                } else {
                    s.popover_do(cx, exit);
                }
            }))
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &SoftBreak, _, cx| {
                cx.stop_propagation();
                s.popover_do(cx, exit);
            }))
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &ExitBlock, _, cx| {
                cx.stop_propagation();
                s.popover_do(cx, exit);
            }))
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &Tab, _, cx| {
                if s.popover_do(cx, |ed, doc, t, sel| ed.nested_tab(doc, t, sel, false)) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &Outdent, _, cx| {
                if s.popover_do(cx, |ed, doc, t, sel| ed.nested_tab(doc, t, sel, true)) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &NavLeft, _, cx| {
                if s.popover_do(cx, |ed, doc, t, sel| ed.nested_arrow(doc, t, sel, Dir::Left)) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &NavRight, _, cx| {
                if s.popover_do(cx, |ed, doc, t, sel| ed.nested_arrow(doc, t, sel, Dir::Right)) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &NavUp, _, cx| {
                if s.lang_open(cx) {
                    s.command(cx, |ed, doc| ed.move_language(doc, -1));
                    cx.stop_propagation();
                } else if s.popover_do(cx, |ed, doc, t, sel| ed.nested_arrow(doc, t, sel, Dir::Up)) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &NavDown, _, cx| {
                if s.lang_open(cx) {
                    s.command(cx, |ed, doc| ed.move_language(doc, 1));
                    cx.stop_propagation();
                } else if s.popover_do(cx, |ed, doc, t, sel| ed.nested_arrow(doc, t, sel, Dir::Down)) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &DeleteLeft, _, cx| {
                let gone = s.popover_do(cx, |ed, doc, t, sel| {
                    let empty = t.is_empty();
                    if empty {
                        ed.nested_replace(doc, t, sel);
                        ed.nested_delete(doc);
                    }
                    empty
                });
                if gone {
                    cx.stop_propagation();
                }
            }))
            // The page keeps the history, so the field's own is not used.
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &Undo, _, cx| {
                cx.stop_propagation();
                s.popover_do(cx, |ed, doc, t, sel| history(ed, doc, t, sel, false));
            }))
            .capture_action(w_.listener_for(&me, |s: &mut PageEditor, _: &Redo, _, cx| {
                cx.stop_propagation();
                s.popover_do(cx, |ed, doc, t, sel| history(ed, doc, t, sel, true));
            }));
        if n.kind == NestKind::Mermaid {
            let e = me.clone();
            pop = pop.child(
                div()
                    .id("popover-language")
                    .h(px(POPOVER_CHIP_H))
                    .flex()
                    .items_center()
                    .self_start()
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .bg(ink.opacity(0.08))
                    .text_size(px(11.0))
                    .text_color(ink.opacity(0.7))
                    .child(format!("{} \u{25be}", highlight::label("mermaid")))
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        e.update(cx, |s, cx| s.command(cx, |ed, doc| ed.toggle_nested_language(doc)));
                    }),
            );
        }
        let hint = if n.kind == NestKind::Mermaid { "Mermaid diagram" } else { "LaTeX" };
        Some(pop.child(text_area("popover-source").state(p.state.downgrade()).placeholder(hint).caret_color(ink).text_color(ink).font_family(super::MONO).text_size(px(13.0)).w_full().max_h(px(POPOVER_H - 2.0 * POPOVER_PAD - POPOVER_CHIP_H - 4.0))))
    }

    fn language_menu(&self, entity: &Entity<Self>, doc: &Document, window: &Window, rect_px: [f32; 4], ink: Hsla, paper: Hsla) -> Option<gpui::Stateful<gpui::Div>> {
        const SHOWN: usize = 10;
        const WIDTH: f32 = 160.0;
        let (m, rows) = self.ed.language_menu(doc)?;
        let laid = self.ed.laid.as_ref()?;
        // Under the code block's chip, or under the chip in the popover of a diagram, which has none in the page.
        let (left, top) = match laid.chips.iter().find(|c| laid.paras[c.para].src.start == m.at) {
            Some(chip) => {
                let at = self.to_window([chip.rect[0] + chip.rect[2], chip.rect[1] + chip.rect[3]]);
                (at.x - px(WIDTH), at.y + px(4.0))
            }
            None => {
                let (_, x, y, _) = self.popover_frame(window, rect_px)?;
                (px(x + POPOVER_PAD), px(y + POPOVER_PAD + POPOVER_CHIP_H + 4.0))
            }
        };
        let first = (m.pick + 1).saturating_sub(SHOWN);
        let wheel = entity.clone();
        let mut menu = div()
            .id("language-menu")
            .absolute()
            .left(left)
            .top(top)
            .w(px(WIDTH))
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(paper)
            .border_1()
            .border_color(ink.opacity(0.2))
            .shadow_md()
            .flex()
            .flex_col()
            // The wheel moves the pick instead of panning the canvas under the menu.
            .on_scroll_wheel(move |e, _, cx| {
                cx.stop_propagation();
                let by = if e.delta.pixel_delta(px(20.0)).y.as_f32() < 0.0 { 1 } else { -1 };
                wheel.update(cx, |s, cx| s.command(cx, |ed, doc| ed.move_language(doc, by)));
            });
        for (i, (label, _)) in rows.iter().enumerate().skip(first).take(SHOWN) {
            let e = entity.clone();
            menu = menu.child(
                div()
                    .id(("language-row", i))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .text_size(px(13.0))
                    .text_color(ink)
                    .when(i == m.pick, |d| d.bg(ink.opacity(0.12)))
                    .child(label.to_string())
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        e.update(cx, |s, cx| {
                            s.lang_pick(cx, Some(i));
                        });
                    }),
            );
        }
        Some(menu)
    }

    fn table_bar(&self, entity: &Entity<Self>, doc: &Document, ink: Hsla, paper: Hsla) -> Option<gpui::Div> {
        let cr = self.ed.cell_ref(doc)?;
        let laid = self.ed.laid.as_ref()?;
        let tb = laid.table_box(cr.table)?;
        let (_, y, _) = *tb.rows.first()?;
        let at = self.to_window([tb.x, y]);
        let align = page(doc, self.ed.id)?.tables.get(cr.table)?.align.get(cr.col).copied().unwrap_or_default();
        let cmd = |c: TableCmd| {
            let e = entity.clone();
            move |_: &mut Window, cx: &mut App| {
                e.update(cx, |s, cx| s.command(cx, move |ed, doc| ed.table_cmd(doc, c)));
            }
        };
        let bar = div()
            .absolute()
            .left(at.x)
            .top((at.y - px(40.0)).max(px(4.0)))
            .p(px(4.0))
            .gap(px(2.0))
            .flex()
            .rounded(px(8.0))
            .bg(paper)
            .border_1()
            .border_color(ink.opacity(0.2))
            .shadow_md()
            .child(button("+Row", false, ink, cmd(TableCmd::AddRow { below: true })))
            .child(button("-Row", false, ink, cmd(TableCmd::RemoveRow)))
            .child(button("+Col", false, ink, cmd(TableCmd::AddCol { right: true })))
            .child(button("-Col", false, ink, cmd(TableCmd::RemoveCol)))
            .child(button("Left", align == Align::Left, ink, cmd(TableCmd::Align(Align::Left))))
            .child(button("Center", align == Align::Center, ink, cmd(TableCmd::Align(Align::Center))))
            .child(button("Right", align == Align::Right, ink, cmd(TableCmd::Align(Align::Right))))
            .child(button("Delete", false, ink, cmd(TableCmd::Delete)));
        Some(bar)
    }

    fn toolbar(&self, entity: &Entity<Self>, doc: &Document, ink: Hsla, paper: Hsla) -> Option<gpui::Div> {
        let sel = self.ed.sel();
        if sel.is_empty() || self.dragging || self.ed.marked.is_some() || self.ed.slash(doc).is_some() {
            return None;
        }
        let c = self.ed.laid.as_ref()?.caret(sel.start, false)?;
        let at = self.to_window([c.x, c.y]);
        let src = self.ed.text(doc);
        let on = |m| keys::is_on(src, sel.clone(), m);
        let level = {
            let p = row_at(src, sel.start).pre;
            if p.kind == Kind::Heading { p.level } else { 0 }
        };
        let cmd = |f: fn(&mut PageEdit, &mut Document)| {
            let e = entity.clone();
            move |_: &mut Window, cx: &mut App| {
                e.update(cx, |s, cx| s.command(cx, f));
            }
        };
        let bar = div()
            .absolute()
            .left(at.x)
            .top((at.y - px(40.0)).max(px(4.0)))
            .p(px(4.0))
            .gap(px(2.0))
            .flex()
            .rounded(px(8.0))
            .bg(paper)
            .border_1()
            .border_color(ink.opacity(0.2))
            .shadow_md()
            .child(button("B", on(Mark::Bold), ink, cmd(|ed, doc| ed.toggle(doc, Mark::Bold))))
            .child(button("I", on(Mark::Italic), ink, cmd(|ed, doc| ed.toggle(doc, Mark::Italic))))
            .child(button("S", on(Mark::Strike), ink, cmd(|ed, doc| ed.toggle(doc, Mark::Strike))))
            .child(button("Code", on(Mark::Code), ink, cmd(|ed, doc| ed.toggle(doc, Mark::Code))))
            .child(button("Link", false, ink, cmd(|ed, doc| ed.link(doc))))
            .child(button("H1", level == 1, ink, cmd(|ed, doc| ed.heading(doc, 1))))
            .child(button("H2", level == 2, ink, cmd(|ed, doc| ed.heading(doc, 2))))
            .child(button("H3", level == 3, ink, cmd(|ed, doc| ed.heading(doc, 3))));
        Some(bar)
    }
}
