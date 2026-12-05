use std::{
    cell::{Ref, RefCell},
    rc::Rc,
};

use gpui::{
    AnyElement, App, BoxShadow, Context, Entity, FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent, Role, SharedString, Subscription, WeakEntity, Window, div, prelude::*, px,
    relative, svg,
};
use gpui_elements::editable_text::{
    EditableTextState, StringStorage,
    actions::{Enter, Escape},
    text_input,
};
use myelin_core::{
    block::{BlockId, BlockKind, Layout, Page, Preset},
    doc::Document,
};
use ui::{Theme, button, icons};

use super::search::{At, Find};
use crate::{session::Session, view::CanvasView};

const MENU_BTN: f32 = 32.0;
const MENU_W: f32 = 200.0;
const MENU_GAP: f32 = 6.0;
const VIEW_PAD: f32 = 12.0;
// ponytail: below this zoom frame names are unreadable, so the header is hidden; upgrade to a screen-space fixed-size name label above the card.
const MIN_HEADER_ZOOM: f32 = 0.35;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Pdf,
    Markdown,
}

struct Rename {
    id: BlockId,
    state: Entity<EditableTextState>,
    was_focused: bool,
    cancel: bool,
    _observe: Subscription,
}

struct Draft {
    id: BlockId,
    preset: Option<Preset>,
    numbers: bool,
    margin: Entity<EditableTextState>,
    _observe: Subscription,
}

struct FindInput {
    state: Entity<EditableTextState>,
    focus: bool,
    _observe: Subscription,
}

struct Menu {
    id: BlockId,
    cur: usize,
    // The highlight follows `cur` only after keyboard use, like :focus-visible.
    keyed: bool,
    focus: FocusHandle,
    // Focus to give back when the menu closes.
    prev: Option<FocusHandle>,
}

#[derive(Clone, Copy)]
enum Act {
    Rename,
    Layout(Layout),
    Setup,
    Export(Format),
}

struct Item {
    act: Act,
    icon: &'static str,
    label: SharedString,
    checked: bool,
    sep: bool,
}

#[derive(Default)]
struct State {
    menu: Option<Menu>,
    rename: Option<Rename>,
    setup: Option<Draft>,
    find: Find,
    input: Option<FindInput>,
    /// Frames spent waiting for the current hit's page to be laid out.
    tries: u32,
    export: Option<(BlockId, Format)>,
}

/// Frame headers, their menu and page setup panel, and the find bar. State is shared with the click handlers.
#[derive(Default)]
pub struct Chrome {
    st: Rc<RefCell<State>>,
}

fn inches(px: f32) -> String {
    (px / Page::PX_PER_INCH).to_string()
}

fn page_of(doc: &Document, id: BlockId) -> Option<Page> {
    match &doc.find_block(id)?.1.kind {
        BlockKind::Page(p) => Some(p.clone()),
        _ => None,
    }
}

fn edit_page(doc: &mut Document, id: BlockId, f: impl FnOnce(&mut Page)) {
    if let Some(mut p) = page_of(doc, id) {
        f(&mut p);
        doc.set_kind(id, BlockKind::Page(p));
    }
}

fn input_state(cx: &mut Context<CanvasView>, text: &str) -> (Entity<EditableTextState>, Subscription) {
    let state = cx.new(|cx| EditableTextState::new(StringStorage::from(text), cx));
    let observe = cx.observe(&state, |_, _, cx| cx.notify());
    (state, observe)
}

fn focus(state: &Entity<EditableTextState>, window: &mut Window, cx: &mut Context<CanvasView>) {
    let handle = state.read(cx).focus_handle(cx);
    window.focus(&handle, cx);
}

/// A handler that runs `f` on the shared state and the canvas view, then redraws.
fn on<E, F>(st: &Rc<RefCell<State>>, me: &WeakEntity<CanvasView>, f: F) -> impl Fn(&E, &mut Window, &mut App) + 'static
where
    F: Fn(&mut State, &mut CanvasView, &mut Window, &mut Context<CanvasView>) + 'static,
{
    let (st, me) = (st.clone(), me.clone());
    move |_, window, cx| {
        let _ = me.update(cx, |view, vcx| {
            f(&mut st.borrow_mut(), view, window, vcx);
            vcx.notify();
        });
    }
}

impl State {
    fn close_menu(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(prev) = self.menu.take().and_then(|m| m.prev) {
            window.focus(&prev, cx);
        }
    }
}

impl Chrome {
    /// A text field has focus or is about to, so canvas shortcuts such as Delete must leave the keys alone.
    pub fn typing(&self) -> bool {
        let st = self.st.borrow();
        st.rename.is_some() || st.setup.is_some() || st.find.open
    }

    pub fn find(&self) -> Ref<'_, Find> {
        Ref::map(self.st.borrow(), |s| &s.find)
    }

    /// Runs the shortcut keys of the find bar that are not text input; `true` when the key was used.
    pub fn key(&self, e: &KeyDownEvent) -> bool {
        let mut st = self.st.borrow_mut();
        match e.keystroke.key.as_str() {
            "f" if e.keystroke.modifiers.secondary() => {
                st.find.open = true;
                st.input.take();
            }
            "enter" if st.find.open && e.keystroke.modifiers.shift => st.find.step(true),
            _ => return false,
        }
        true
    }

    /// The chrome elements for this frame, and an export the user asked for.
    pub fn view(&mut self, doc: &mut Document, session: &mut Session, window: &mut Window, cx: &mut Context<CanvasView>) -> (Option<AnyElement>, Option<(BlockId, Format)>) {
        let st_rc = self.st.clone();
        let me = cx.entity().downgrade();
        let th = Theme::get(cx);
        let mut guard = self.st.borrow_mut();
        let st = &mut *guard;

        // Blur ends a rename; Escape marks it cancelled first.
        if let Some(r) = st.rename.as_mut() {
            let focused = r.state.read(cx).focus_handle(cx).is_focused(window);
            r.was_focused |= focused;
            if !focused && r.was_focused || page_of(doc, r.id).is_none() {
                let (id, text, cancel) = (r.id, r.state.read(cx).as_str().to_owned(), r.cancel);
                st.rename = None;
                if !cancel {
                    edit_page(doc, id, |p| p.name = Page::clean_name(&text));
                }
            }
        }
        if st.setup.as_ref().is_some_and(|d| page_of(doc, d.id).is_none()) {
            st.setup = None;
        }
        if st.menu.as_ref().is_some_and(|m| page_of(doc, m.id).is_none()) {
            st.menu = None;
        }

        if st.find.open && st.input.is_none() {
            let (state, _observe) = input_state(cx, &st.find.query);
            st.input = Some(FindInput { state, focus: true, _observe });
        }
        if !st.find.open {
            st.input = None;
        }
        if let Some(i) = st.input.as_mut() {
            if std::mem::take(&mut i.focus) {
                focus(&i.state, window, cx);
                i.state.update(cx, |s, cx| s.select_document(cx));
            }
            let q = i.state.read(cx).as_str().to_owned();
            st.find.update(doc, &q);
        }
        if st.find.jump {
            jump(st, doc, session, window);
        }

        let (o, z) = (session.camera.offset, session.camera.zoom);
        let vp = window.viewport_size();
        let (vw, vh) = (vp.width.as_f32(), vp.height.as_f32());
        let [side, head, _] = BlockKind::CHROME;
        let show = z >= MIN_HEADER_ZOOM;
        if !show {
            st.menu = None;
        }
        let mut out = div().absolute().size_full();
        let mut any = false;
        let mut menu: Option<AnyElement> = None;
        let mut setup: Option<AnyElement> = None;
        for layer in doc.layers().iter().filter(|l| l.visible) {
            for b in doc.blocks(layer.id) {
                let (kind, title, page) = match &b.kind {
                    BlockKind::Page(p) => (ui::t!(cx, canvas.frame.noteKind), SharedString::from(p.name.clone()), Some(p)),
                    BlockKind::Pdf { name, .. } => (ui::t!(cx, canvas.frame.pdfKind), SharedString::from(name.clone()), None),
                    _ => continue,
                };
                let r = b.kind.outer(session.block_rect(b));
                let (x, y, w) = ((r[0] + o[0]) * z, (r[1] + o[1]) * z, r[2] * z);
                let open = st.menu.as_ref().is_some_and(|m| m.id == b.id) || st.setup.as_ref().is_some_and(|d| d.id == b.id);
                // An open menu or panel stays with its frame even when the header is off screen.
                if !show || !open && (x > vw || x + w < 0.0 || y > vh || y + head * z < 0.0) {
                    continue;
                }
                any = true;
                let items = page.map(|p| menu_items(p, cx)).unwrap_or_default();
                out = out.child(header(st, &st_rc, &me, &th, Head { id: b.id, at: [x, y], width: w, z, kind, title, menu: !items.is_empty() }, cx));
                // The menu button's right edge is the card's, less the side padding.
                let anchor = [x + w - side * z - MENU_BTN * z, y + (head - MENU_BTN) / 2.0 * z, MENU_BTN * z];
                if let Some(m) = st.menu.as_mut().filter(|m| m.id == b.id) {
                    m.cur = m.cur.min(items.len().saturating_sub(1));
                    menu = Some(menu_panel(&st_rc, &me, &th, &items, m, [anchor[0], anchor[1], anchor[2], vw, vh], cx));
                }
                if let (Some(d), Some(p)) = (st.setup.as_ref().filter(|d| d.id == b.id), page) {
                    setup = Some(setup_panel(&st_rc, &me, &th, d, p, [x + w - side * z - 260.0, anchor[1] + anchor[2] + MENU_GAP], cx));
                }
            }
        }
        let current = st.find.current().cloned().filter(|f| f.at == At::Block);
        if let Some(f) = current
            && let Some((_, b)) = doc.find_block(f.block)
        {
            let r = session.block_rect(b);
            out = out.child(div().absolute().left(px((r[0] + o[0]) * z - 3.0)).top(px((r[1] + o[1]) * z - 3.0)).w(px(r[2] * z + 6.0)).h(px(r[3] * z + 6.0)).border_2().border_color(th.tokens.palette.accent).rounded_md());
            any = true;
        }
        if menu.is_some() || setup.is_some() {
            let close = on(&st_rc, &me, |st: &mut State, _, window, cx| {
                st.close_menu(window, cx);
                st.setup = None;
            });
            out = out.child(div().absolute().size_full().occlude().on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, w, c| close(e, w, c)));
        }
        out = out.children(menu).children(setup);
        if let Some(bar) = find_bar(st, &st_rc, &me, &th, cx) {
            out = out.child(bar);
            any = true;
        }
        let export = st.export.take();
        if st.find.jump || st.rename.is_some() {
            window.request_animation_frame();
        }
        (any.then(|| out.into_any_element()), export)
    }
}

/// Moves the camera to the current hit; until its page has a layout, to the top of its frame.
fn jump(st: &mut State, doc: &Document, session: &mut Session, window: &Window) {
    let Some(found) = st.find.current().cloned() else { return (st.find.jump = false) };
    let Some((_, b)) = doc.find_block(found.block) else { return (st.find.jump = false) };
    let r = session.block_rect(b);
    let vp = window.viewport_size();
    let vp = [vp.width.as_f32(), vp.height.as_f32()];
    let hit = session.flow.laid_of(doc, found.block).and_then(|l| found.at.rects(&l).into_iter().next());
    let at = match (&found.at, hit) {
        (At::Block, _) => Some([r[0] + r[2] / 2.0, r[1] + r[3] / 2.0]),
        (_, Some((_, h))) => Some([r[0] + h[0] + h[2] / 2.0, r[1] + h[1] + h[3] / 2.0]),
        _ => None,
    };
    st.tries += 1;
    match at {
        Some(p) => session.camera.center_on(p, vp),
        None if st.tries < 60 => return session.camera.center_on([r[0] + r[2] / 2.0, r[1]], vp),
        None => {}
    }
    (st.find.jump, st.tries) = (false, 0);
}

/// Where a frame's header goes: the card's top-left and width in window pixels, and the zoom everything scales with.
struct Head {
    id: BlockId,
    at: [f32; 2],
    width: f32,
    z: f32,
    kind: SharedString,
    title: SharedString,
    menu: bool,
}

fn header(st: &State, st_rc: &Rc<RefCell<State>>, me: &WeakEntity<CanvasView>, th: &Theme, head: Head, cx: &App) -> AnyElement {
    let Head { id, at, width, z, kind, title, menu } = head;
    let n = id.counter as usize;
    let p = &th.tokens.palette;
    let title = match st.rename.as_ref().filter(|r| r.id == id) {
        Some(r) => {
            let (st2, me2, me3) = (st_rc.clone(), me.clone(), me.clone());
            div()
                .w_full()
                .capture_action(move |_: &Enter, window, cx| {
                    cx.stop_propagation();
                    let _ = me3.update(cx, |_, vcx| window.blur(vcx));
                })
                .capture_action(move |_: &Escape, window, cx| {
                    cx.stop_propagation();
                    if let Some(r) = st2.borrow_mut().rename.as_mut() {
                        r.cancel = true;
                    }
                    let _ = me2.update(cx, |_, vcx| window.blur(vcx));
                })
                .child(text_input(("rename", n)).state(r.state.downgrade()).caret_color(p.fg).w_full().pb(px(2.0 * z)).border_b(px(2.0 * z)).border_color(p.fg))
                .into_any_element()
        }
        None => div().truncate().child(title).into_any_element(),
    };
    let (fg, soft, hover) = (p.fg, p.fg_soft, p.hover);
    let menu_btn = ui::named(div(), Role::Button, ("page-menu", n), ui::t!(cx, canvas.frame.openMenu))
        .flex_none()
        .size(px(MENU_BTN * z))
        .rounded(px(10.0 * z))
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .cursor_pointer()
        .text_color(soft)
        .hover_style(move |s| s.bg(hover).text_color(fg))
        .child(svg().path(icons::MENU).size(px(MENU_BTN * 0.55 * z)).flex_none())
        .on_click(on(st_rc, me, move |st: &mut State, _, window, cx| {
            if st.menu.as_ref().is_some_and(|m| m.id == id) {
                return st.close_menu(window, cx);
            }
            let (focus, prev) = (cx.focus_handle(), window.focused(cx));
            window.focus(&focus, cx);
            st.menu = Some(Menu { id, cur: 0, keyed: false, focus, prev });
        }));
    div()
        .absolute()
        .left(px(at[0]))
        .top(px(at[1]))
        .w(px(width))
        .h(px(BlockKind::CHROME[1] * z))
        .px(px(BlockKind::CHROME[0] * z))
        .flex()
        .items_center()
        .gap(px(14.0 * z))
        .font_family(th.tokens.fonts.ui.clone())
        .text_color(p.fg)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(2.0 * z))
                .child(div().text_size(px(10.0 * z)).font_weight(gpui::FontWeight::SEMIBOLD).line_height(relative(1.0)).letter_spacing(px(1.2 * z)).text_color(p.muted).child(kind.to_uppercase()))
                .child(div().text_size(px(14.0 * z)).font_weight(gpui::FontWeight::MEDIUM).line_height(relative(1.2)).letter_spacing(px(-0.07 * z)).child(title)),
        )
        .when(menu, |d| d.child(menu_btn))
        .into_any_element()
}

fn page_panel(th: &Theme) -> gpui::Div {
    ui::controls::panel(th).gap_1().p_2().text_color(th.tokens.palette.fg).text_size(th.tokens.text.small)
}

fn start_rename(st: &mut State, doc: &Document, id: BlockId, window: &mut Window, cx: &mut Context<CanvasView>) {
    let Some(p) = page_of(doc, id) else { return };
    let (state, _observe) = input_state(cx, &p.name);
    focus(&state, window, cx);
    state.update(cx, |s, cx| s.select_document(cx));
    st.rename = Some(Rename { id, state, was_focused: false, cancel: false, _observe });
}

fn menu_items(p: &Page, cx: &App) -> Vec<Item> {
    let item = |act, icon, label: SharedString, checked, sep| Item { act, icon, label, checked, sep };
    let mut v = vec![
        item(Act::Rename, icons::PENCIL, ui::t!(cx, canvas.frame.rename), false, false),
        item(Act::Layout(Layout::Vertical), icons::ROWS, ui::t!(cx, canvas.frame.pages), p.layout == Layout::Vertical, false),
        item(Act::Layout(Layout::Continuous), icons::CONTINUOUS, ui::t!(cx, canvas.frame.continuous), p.layout == Layout::Continuous, false),
    ];
    if p.layout == Layout::Vertical {
        v.push(item(Act::Setup, icons::PAGE, ui::t!(cx, canvas.frame.pageSetupMenu), false, true));
    }
    #[cfg(not(target_family = "wasm"))]
    {
        v.push(item(Act::Export(Format::Pdf), icons::DOWNLOAD, ui::t!(cx, canvas.frame.exportPdf), false, true));
        v.push(item(Act::Export(Format::Markdown), icons::DOWNLOAD, ui::t!(cx, canvas.frame.exportMarkdown), false, false));
    }
    v
}

fn run(act: Act, st: &mut State, view: &mut CanvasView, id: BlockId, window: &mut Window, cx: &mut Context<CanvasView>) {
    match act {
        Act::Rename => start_rename(st, &view.doc, id, window, cx),
        Act::Layout(l) => edit_page(&mut view.doc, id, |p| p.layout = l),
        Act::Setup => open_setup(st, &view.doc, id, cx),
        Act::Export(f) => st.export = Some((id, f)),
    }
}

/// The dropdown under a menu button, given as `place`: the button's x, y and size, then the window's size. Right-aligned, flipped above or kept inside the window as needed.
fn menu_panel(st_rc: &Rc<RefCell<State>>, me: &WeakEntity<CanvasView>, th: &Theme, items: &[Item], menu: &Menu, place: [f32; 5], cx: &App) -> AnyElement {
    let p = &th.tokens.palette;
    let [ax, ay, size, vw, vh] = place;
    let cur = menu.keyed.then_some(menu.cur);
    // Row: 8 + 8 padding around a 20-high line; a separator: 1 + 2 * 6 margin.
    let h = 12.0 + items.iter().map(|i| 36.0 + if i.sep { 13.0 } else { 0.0 }).sum::<f32>();
    let below = ay + size + MENU_GAP;
    let mut m = ui::named(div(), Role::Menu, "page-menu-list", ui::t!(cx, canvas.frame.menu))
        .track_focus(&menu.focus)
        .absolute()
        .occlude()
        .flex()
        .flex_col()
        .min_w(px(MENU_W))
        .p(px(6.0))
        .rounded(px(12.0))
        .bg(gpui::ColorExt::opacity(&p.card, 0.9))
        .shadow(vec![BoxShadow::new(px(0.), px(0.), gpui::rgba(0x191c1e0f)).blur_radius(px(32.))])
        .font_family(th.tokens.fonts.ui.clone())
        .text_size(px(14.0));
    m = if below + h > vh - VIEW_PAD { m.bottom(px(vh - (ay - MENU_GAP))) } else { m.top(px(below)) };
    m = if ax + size - MENU_W < VIEW_PAD { m.left(px(ax.max(VIEW_PAD))) } else { m.right(px((vw - ax - size).max(VIEW_PAD))) };
    let n = items.len();
    let acts: Vec<Act> = items.iter().map(|i| i.act).collect();
    let (st, key_me) = (st_rc.clone(), me.clone());
    m = m.on_key_down(move |e: &KeyDownEvent, window, cx| {
        let key = e.keystroke.key.as_str();
        if !matches!(key, "escape" | "down" | "up" | "home" | "end" | "tab" | "enter" | "space") {
            return;
        }
        cx.stop_propagation();
        let _ = key_me.update(cx, |view, vcx| {
            let mut st = st.borrow_mut();
            let Some(menu) = st.menu.as_mut() else { return };
            let back = key == "up" || key == "tab" && e.keystroke.modifiers.shift;
            menu.keyed = true;
            match key {
                "down" | "up" | "tab" => menu.cur = (menu.cur + if back { n - 1 } else { 1 }) % n,
                "home" => menu.cur = 0,
                "end" => menu.cur = n - 1,
                "escape" => st.close_menu(window, vcx),
                _ => {
                    let (id, act) = (menu.id, acts[menu.cur]);
                    st.close_menu(window, vcx);
                    run(act, &mut st, view, id, window, vcx);
                }
            }
            vcx.notify();
        });
    });
    for (i, it) in items.iter().enumerate() {
        if it.sep {
            m = m.child(div().h(px(1.0)).mx(px(-6.0)).my(px(6.0)).bg(p.border));
        }
        let (fg, hover, act) = (p.fg, p.hover, it.act);
        let row = ui::named(div(), Role::MenuItem, ("menu", i), it.label.clone())
            .flex()
            .items_center()
            .gap(px(10.0))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .text_color(p.fg_soft)
            .when(cur == Some(i), |d| d.bg(hover).text_color(fg))
            .hover_style(move |s| s.bg(hover).text_color(fg))
            .child(svg().path(it.icon).size(px(16.0)).flex_none().text_color(p.muted))
            .child(div().flex_1().truncate().child(it.label.clone()))
            .when(it.checked, |d| d.child(svg().path(icons::CHECK).size(px(16.0)).flex_none().text_color(fg)))
            .on_click(on(st_rc, me, move |st: &mut State, view, window, cx| {
                let Some(id) = st.menu.as_ref().map(|m| m.id) else { return };
                st.close_menu(window, cx);
                run(act, st, view, id, window, cx);
            }));
        m = m.child(row);
    }
    m.into_any_element()
}

fn open_setup(st: &mut State, doc: &Document, id: BlockId, cx: &mut Context<CanvasView>) {
    let Some(p) = page_of(doc, id) else { return };
    let (margin, _observe) = input_state(cx, &inches(p.margin));
    st.setup = Some(Draft { id, preset: p.preset, numbers: p.page_numbers, margin, _observe });
}

fn setup_panel(st_rc: &Rc<RefCell<State>>, me: &WeakEntity<CanvasView>, th: &Theme, d: &Draft, p: &Page, at: [f32; 2], cx: &App) -> AnyElement {
    let id = d.id;
    let margin = d.margin.read(cx).as_str().trim().parse::<f32>().ok();
    let valid = margin.and_then(|m| p.setup(d.preset, m, d.numbers)).is_some();
    let pick = |n: usize, label: SharedString, preset: Option<Preset>| {
        button(("size", n), label, d.preset == preset, th)
            .on_click(on(st_rc, me, move |st: &mut State, view, _, cx| {
                let Some(d) = st.setup.as_mut() else { return };
                // Leaving a custom size for paper starts from the paper margin, as in the TS app.
                if d.preset.is_none()
                    && let Some(m) = page_of(&view.doc, id).filter(|p| preset.is_some() && p.preset.is_none()).map(|p| p.margin_for(preset))
                {
                    d.margin.update(cx, |s, cx| s.emplace(&inches(m), cx));
                }
                d.preset = preset;
            }))
    };
    page_panel(th)
        .absolute()
        .left(px(at[0]))
        .top(px(at[1]))
        .w(px(260.0))
        .child(ui::t!(cx, canvas.frame.pageSizeHeading))
        .child(div().flex().gap_1().child(pick(0, ui::t!(cx, canvas.frame.letterSize), Some(Preset::Letter))).child(pick(1, ui::t!(cx, canvas.frame.a4Size), Some(Preset::A4))).child(pick(2, ui::t!(cx, canvas.frame.customSize), None)))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(ui::t!(cx, canvas.frame.pageMargins))
                .child(Theme::surface(div(), &th.recipes.field.surface.rest).w(px(70.0)).px_1().child(text_input("setup-margin").state(d.margin.downgrade()).caret_color(th.tokens.palette.fg).w_full()))
                .child(ui::t!(cx, canvas.frame.inchesUnit)),
        )
        .child(
            button("setup-numbers", if d.numbers { ui::t!(cx, canvas.frame.pageNumbersOn) } else { ui::t!(cx, canvas.frame.pageNumbersOff) }, false, th).on_click(on(st_rc, me, |st: &mut State, _, _, _| {
                if let Some(d) = st.setup.as_mut() {
                    d.numbers = !d.numbers;
                }
            })),
        )
        .child(
            div()
                .flex()
                .gap_1()
                .child(button("setup-cancel", ui::t!(cx, common.cancel), false, th).on_click(on(st_rc, me, |st: &mut State, _, _, _| st.setup = None)))
                .child(
                    button("setup-done", ui::t!(cx, common.done), false, th).when(!valid, |b| b.opacity(0.4)).on_click(on(st_rc, me, move |st: &mut State, view, _, cx| {
                        let Some(d) = st.setup.as_ref() else { return };
                        let (preset, numbers) = (d.preset, d.numbers);
                        let m = d.margin.read(cx).as_str().trim().parse::<f32>().ok();
                        let (Some(m), Some(page), Some((_, b))) = (m, page_of(&view.doc, id), view.doc.find_block(id)) else { return };
                        let Some((page, width)) = page.setup(preset, m, numbers) else { return };
                        let mut rect = b.rect;
                        view.doc.set_kind(id, BlockKind::Page(page));
                        if let Some(w) = width {
                            rect[2] = w;
                            view.doc.set_block_rect(id, rect);
                        }
                        st.setup = None;
                    })),
                ),
        )
        .into_any_element()
}

fn find_bar(st: &State, st_rc: &Rc<RefCell<State>>, me: &WeakEntity<CanvasView>, th: &Theme, cx: &App) -> Option<AnyElement> {
    let input = st.input.as_ref()?;
    let f = &st.find;
    let count = if f.query.trim().is_empty() {
        String::new()
    } else if f.hits.is_empty() {
        ui::t!(cx, canvas.search.noResults).to_string()
    } else {
        format!("{} / {}", f.cur + 1, f.hits.len())
    };
    let (enter, esc) = ((st_rc.clone(), me.clone()), (st_rc.clone(), me.clone()));
    let bar = page_panel(th)
        .w_auto()
        .flex_row()
        .items_center()
        .gap_2()
        .capture_action(move |_: &Enter, _, cx| {
            cx.stop_propagation();
            enter.0.borrow_mut().find.step(false);
            let _ = enter.1.update(cx, |_, vcx| vcx.notify());
        })
        .capture_action(move |_: &Escape, _, cx| {
            cx.stop_propagation();
            esc.0.borrow_mut().find.close();
            let _ = esc.1.update(cx, |_, vcx| vcx.notify());
        })
        .child(Theme::surface(div(), &th.recipes.field.surface.rest).w(px(200.0)).px_1().child(text_input("find-query").state(input.state.downgrade()).placeholder(ui::t!(cx, canvas.search.find)).caret_color(th.tokens.palette.fg).w_full()))
        .child(div().min_w(px(64.0)).child(count))
        .child(button("find-prev", ui::t!(cx, canvas.search.prevShort), false, th).on_click(on(st_rc, me, |st: &mut State, _, _, _| st.find.step(true))))
        .child(button("find-next", ui::t!(cx, canvas.search.nextShort), false, th).on_click(on(st_rc, me, |st: &mut State, _, _, _| st.find.step(false))))
        .child(button("find-close", ui::t!(cx, common.close), false, th).on_click(on(st_rc, me, |st: &mut State, _, _, _| st.find.close())));
    Some(div().absolute().bottom(px(16.0)).w_full().flex().justify_center().child(bar).into_any_element())
}
