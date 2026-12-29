use std::{
    cell::{Ref, RefCell},
    rc::Rc,
};

use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, Focusable, KeyDownEvent,
    MouseButton, MouseDownEvent, Role, SharedString, Subscription, WeakEntity, Window, div,
    prelude::*, px, svg,
};
use gpui_elements::editable_text::{
    EditableTextState, StringStorage,
    actions::{Enter, Escape},
    text_input,
};
use myelin_core::{
    block::{BlockId, BlockKind, Layout, LineSpacing, Page, Preset},
    doc::{Document, ElementHandle},
};
use ui::{Theme, button, icons};

use super::{
    search::{At, Find},
    ui::spacing::{SPACINGS, label as line_spacing_label},
};
use crate::{session::Session, view::CanvasView};

const LABEL_H: f32 = 24.0;
const LABEL_UP: f32 = 26.0;
const MENU_BTN: f32 = 22.0;
const MENU_W: f32 = 200.0;
const MENU_ID: &str = "page-frame-menu";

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
    spacing: LineSpacing,
    margin: Entity<EditableTextState>,
    _observe: Subscription,
}

struct FindInput {
    state: Entity<EditableTextState>,
    focus: bool,
    _observe: Subscription,
}

#[derive(Default)]
struct State {
    menu: Option<BlockId>,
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

fn input_state(
    cx: &mut Context<CanvasView>,
    text: &str,
) -> (Entity<EditableTextState>, Subscription) {
    let state = cx.new(|cx| EditableTextState::new(StringStorage::from(text), cx));
    let observe = cx.observe(&state, |_, _, cx| cx.notify());
    (state, observe)
}

fn focus(state: &Entity<EditableTextState>, window: &mut Window, cx: &mut Context<CanvasView>) {
    let handle = state.read(cx).focus_handle(cx);
    window.focus(&handle, cx);
}

/// A handler that runs `f` on the shared state and the canvas view, then redraws.
fn on<E, F>(
    st: &Rc<RefCell<State>>,
    me: &WeakEntity<CanvasView>,
    f: F,
) -> impl Fn(&E, &mut Window, &mut App) + 'static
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
    pub fn view(
        &mut self,
        doc: &mut Document,
        session: &mut Session,
        window: &mut Window,
        cx: &mut Context<CanvasView>,
    ) -> (Option<AnyElement>, Option<(BlockId, Format)>) {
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
        if st
            .setup
            .as_ref()
            .is_some_and(|d| page_of(doc, d.id).is_none())
        {
            st.setup = None;
        }
        if st.menu.is_some_and(|id| page_of(doc, id).is_none()) {
            st.menu = None;
        }

        if st.find.open && st.input.is_none() {
            let (state, _observe) = input_state(cx, &st.find.query);
            st.input = Some(FindInput {
                state,
                focus: true,
                _observe,
            });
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

        let vp = window.viewport_size();
        let s = session.camera.zoom.clamp(0.7, 1.5);
        let mut out = div().absolute().size_full();
        let mut any = false;
        let mut menu: Option<AnyElement> = None;
        let mut setup: Option<AnyElement> = None;
        for layer in doc.layers().iter().filter(|l| l.visible) {
            for b in doc.blocks(layer.id) {
                let BlockKind::Page(p) = &b.kind else {
                    continue;
                };
                let (r, (o, z)) = (session.block_rect(b), session.block_view(b));
                let (x, y, w) = ((r[0] + o[0]) * z, (r[1] + o[1]) * z, r[2] * z);
                let (hw, hh) = (w.max(160.0), LABEL_H * s);
                if x > vp.width.as_f32()
                    || x + hw < 0.0
                    || y < 0.0
                    || y - LABEL_UP * s > vp.height.as_f32()
                {
                    // An open menu or panel stays with its frame even when the header is off screen.
                    if st.menu != Some(b.id) && st.setup.as_ref().is_none_or(|d| d.id != b.id) {
                        continue;
                    }
                }
                any = true;
                out = out.child(header(
                    st,
                    &st_rc,
                    &me,
                    &th,
                    p,
                    Head {
                        id: b.id,
                        at: [x, y - LABEL_UP * s],
                        size: [hw, hh],
                        s,
                    },
                    cx,
                ));
                if st.menu == Some(b.id) {
                    menu = Some(menu_panel(&st_rc, &me, &th, b.id, p, [x, y + 4.0], cx));
                }
                if let Some(d) = st.setup.as_ref().filter(|d| d.id == b.id) {
                    setup = Some(setup_panel(&st_rc, &me, &th, d, p, [x, y + 4.0], cx));
                }
            }
        }
        let current = st.find.current().cloned().filter(|f| f.at == At::Block);
        if let Some(f) = current
            && let Some((_, b)) = doc.find_block(f.block)
        {
            let (r, (o, z)) = (session.block_rect(b), session.block_view(b));
            out = out.child(
                div()
                    .absolute()
                    .left(px((r[0] + o[0]) * z - 3.0))
                    .top(px((r[1] + o[1]) * z - 3.0))
                    .w(px(r[2] * z + 6.0))
                    .h(px(r[3] * z + 6.0))
                    .border_2()
                    .border_color(th.tokens.palette.accent)
                    .rounded_md(),
            );
            any = true;
        }
        if menu.is_some() || setup.is_some() {
            let close = on(&st_rc, &me, |st: &mut State, _, _, _| {
                (st.menu, st.setup) = (None, None)
            });
            out = out.child(
                div()
                    .absolute()
                    .size_full()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, w, c| {
                        close(e, w, c)
                    }),
            );
        }
        out = out.children(menu).children(setup);
        let shown = session
            .visible
            .unwrap_or([[0.0; 2], [vp.width.as_f32(), vp.height.as_f32()]]);
        let under = vp.height.as_f32() - shown[1][1];
        if let Some(bar) = find_bar(st, &st_rc, &me, &th, (shown, under), cx) {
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
    let Some(found) = st.find.current().cloned() else {
        return (st.find.jump = false);
    };
    let Some((_, b)) = doc.find_block(found.block) else {
        return (st.find.jump = false);
    };
    let r = session.block_rect(b);
    let r = session.block_affine(b).map_or(r, |a| a.bounds(r));
    let vp = window.viewport_size();
    // Its middle is the middle of what shows.
    let vp = session
        .visible
        .map_or([vp.width.as_f32(), vp.height.as_f32()], |[min, max]| {
            [min[0] + max[0], min[1] + max[1]]
        });
    let hit = session
        .flow
        .laid_of(doc, found.block)
        .and_then(|l| found.at.rects(&l).into_iter().next());
    let at = match (&found.at, hit) {
        (At::Block, _) => Some([r[0] + r[2] / 2.0, r[1] + r[3] / 2.0]),
        (_, Some((_, h))) => Some([r[0] + h[0] + h[2] / 2.0, r[1] + h[1] + h[3] / 2.0]),
        _ => None,
    };
    st.tries += 1;
    match at {
        Some(p) => session.camera.center_on(p, vp),
        None if st.tries < 60 => {
            return session.camera.center_on([r[0] + r[2] / 2.0, r[1]], vp);
        }
        None => {}
    }
    (st.find.jump, st.tries) = (false, 0);
}

/// Where a frame's header goes: top-left and size in window pixels, and its scale.
struct Head {
    id: BlockId,
    at: [f32; 2],
    size: [f32; 2],
    s: f32,
}

fn header(
    st: &State,
    st_rc: &Rc<RefCell<State>>,
    me: &WeakEntity<CanvasView>,
    th: &Theme,
    p: &Page,
    head: Head,
    cx: &App,
) -> AnyElement {
    let Head { id, at, size, s } = head;
    let muted = th.tokens.palette.muted;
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
                .child(
                    text_input(format!("rename-{id}"))
                        .state(r.state.downgrade())
                        .caret_color(th.tokens.palette.fg)
                        .w_full()
                        .border_b_1()
                        .border_color(th.tokens.palette.fg),
                )
                .into_any_element()
        }
        None => div().truncate().child(p.name.clone()).into_any_element(),
    };
    let (fg, hover) = (th.tokens.palette.fg, th.tokens.palette.hover);
    // Enter, Space, Down and Up open the menu from its button; only then does focus move into it.
    let toggle = |keyboard: bool| {
        on::<(), _>(st_rc, me, move |st: &mut State, _, window, cx| {
            st.menu = if st.menu == Some(id) { None } else { Some(id) };
            if keyboard && st.menu.is_some() {
                ui::focus(&ElementId::from(("menu", 0usize)), window, cx);
            }
        })
    };
    let (by_key, by_pointer, by_arrow) = (toggle(true), toggle(false), toggle(true));
    let menu_id = ElementId::from(format!("page-menu-{id}"));
    let menu_btn = ui::focusable(
        ui::named(
            div(),
            Role::Button,
            menu_id.clone(),
            ui::t!(cx, canvas.frame.openMenu),
        )
        .track_focus(&ui::focus_handle(&menu_id, cx)),
        th,
    )
    .flex_none()
    .size(px(MENU_BTN * s))
    .rounded(px(6.0 * s))
    .flex()
    .items_center()
    .justify_center()
    .occlude()
    .cursor_pointer()
    .text_color(muted)
    .hover_style(move |h| h.bg(hover).text_color(fg))
    .child(
        svg()
            .path(icons::ELLIPSIS)
            .size(px(14.0 * s))
            .flex_none()
            .text_color(muted),
    )
    .on_key_down({
        let st = st_rc.clone();
        move |e: &KeyDownEvent, window, cx| {
            let plain = !e.keystroke.modifiers.modified();
            if plain
                && matches!(e.keystroke.key.as_str(), "down" | "up")
                && st.borrow().menu != Some(id)
            {
                cx.stop_propagation();
                by_arrow(&(), window, cx);
            }
        }
    })
    .on_click(move |e: &ClickEvent, window, cx| {
        if e.is_keyboard() {
            by_key(&(), window, cx)
        } else {
            by_pointer(&(), window, cx)
        }
    });
    div()
        .absolute()
        .left(px(at[0]))
        .top(px(at[1]))
        .max_w(px(size[0]))
        .h(px(size[1]))
        .flex()
        .items_center()
        .gap(px(4.0 * s))
        .text_color(muted)
        .text_size(px(11.5 * s))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(menu_btn)
        .child(div().min_w_0().child(title))
        .into_any_element()
}

fn page_panel(th: &Theme) -> gpui::Div {
    ui::controls::panel(th)
        .gap_1()
        .p_2()
        .text_color(th.tokens.palette.fg)
        .text_size(th.tokens.text.small)
}

fn start_rename(
    st: &mut State,
    doc: &Document,
    id: BlockId,
    window: &mut Window,
    cx: &mut Context<CanvasView>,
) {
    let Some(p) = page_of(doc, id) else { return };
    let (state, _observe) = input_state(cx, &p.name);
    focus(&state, window, cx);
    state.update(cx, |s, cx| s.select_document(cx));
    st.rename = Some(Rename {
        id,
        state,
        was_focused: false,
        cancel: false,
        _observe,
    });
}

fn menu_panel(
    st_rc: &Rc<RefCell<State>>,
    me: &WeakEntity<CanvasView>,
    th: &Theme,
    id: BlockId,
    p: &Page,
    at: [f32; 2],
    cx: &App,
) -> AnyElement {
    let trigger = ElementId::from(format!("page-menu-{id}"));
    let mut entries: Vec<(ElementId, SharedString)> = Vec::new();
    let mut item = |n: usize,
                    label: SharedString,
                    checked: bool,
                    f: fn(
        &mut State,
        &mut CanvasView,
        BlockId,
        &mut Window,
        &mut Context<CanvasView>,
    )| {
        let item_id = ElementId::from(("menu", n));
        entries.push((item_id.clone(), label.clone()));
        let trigger = trigger.clone();
        button(item_id.clone(), label, checked, th)
            .track_focus(&ui::focus_handle(&item_id, cx))
            .on_click(on(st_rc, me, move |st: &mut State, view, window, cx| {
                st.menu = None;
                // An item that takes focus itself, like rename, does so after this.
                if ui::focus_handle(&MENU_ID.into(), cx).contains_focused(window, cx) {
                    ui::focus(&trigger, window, cx);
                }
                f(st, view, id, window, cx);
            }))
    };
    let mut m = ui::menu(th)
        .id(MENU_ID)
        .text_color(th.tokens.palette.fg)
        .text_size(th.tokens.text.small)
        .absolute()
        .left(px(at[0]))
        .top(px(at[1]))
        .w(px(MENU_W));
    m = m.child(item(
        0,
        ui::t!(cx, canvas.frame.rename),
        false,
        |st, view, id, w, cx| start_rename(st, &view.doc, id, w, cx),
    ));
    m = m.child(item(
        1,
        ui::t!(cx, canvas.frame.pages),
        p.layout == Layout::Vertical,
        |_, view, id, _, _| edit_page(&mut view.doc, id, |p| p.layout = Layout::Vertical),
    ));
    m = m.child(item(
        2,
        ui::t!(cx, canvas.frame.continuous),
        p.layout == Layout::Continuous,
        |_, view, id, _, _| edit_page(&mut view.doc, id, |p| p.layout = Layout::Continuous),
    ));
    m = m.child(item(
        3,
        ui::t!(cx, canvas.frame.pageSetupMenu),
        false,
        |st, view, id, _, cx| open_setup(st, &view.doc, id, cx),
    ));
    #[cfg(not(target_family = "wasm"))]
    {
        m = m.child(item(
            4,
            ui::t!(cx, canvas.frame.exportPdf),
            false,
            |st, _, id, _, _| st.export = Some((id, Format::Pdf)),
        ));
        m = m.child(item(
            5,
            ui::t!(cx, canvas.frame.exportMarkdown),
            false,
            |st, _, id, _, _| st.export = Some((id, Format::Markdown)),
        ));
    }
    let close = on(st_rc, me, move |st: &mut State, _, window, cx| {
        st.menu = None;
        ui::focus(&trigger, window, cx);
    });
    ui::menu_nav(m, MENU_ID.into(), entries, cx, move |window, cx| {
        close(&(), window, cx)
    })
    .into_any_element()
}

fn open_setup(st: &mut State, doc: &Document, id: BlockId, cx: &mut Context<CanvasView>) {
    let Some(p) = page_of(doc, id) else { return };
    let (margin, _observe) = input_state(cx, &inches(p.margin));
    st.setup = Some(Draft {
        id,
        preset: p.preset,
        numbers: p.page_numbers,
        spacing: p.line_spacing,
        margin,
        _observe,
    });
}

fn setup_panel(
    st_rc: &Rc<RefCell<State>>,
    me: &WeakEntity<CanvasView>,
    th: &Theme,
    d: &Draft,
    p: &Page,
    at: [f32; 2],
    cx: &App,
) -> AnyElement {
    let id = d.id;
    let margin = d.margin.read(cx).as_str().trim().parse::<f32>().ok();
    let valid = margin
        .and_then(|m| p.setup(d.preset, m, d.numbers))
        .is_some();
    let pick = |n: usize, label: SharedString, preset: Option<Preset>| {
        button(("size", n), label, d.preset == preset, th).on_click(on(
            st_rc,
            me,
            move |st: &mut State, view, _, cx| {
                let Some(d) = st.setup.as_mut() else { return };
                // Leaving a custom size for paper starts from the paper margin, as in the TS app.
                if d.preset.is_none()
                    && let Some(m) = page_of(&view.doc, id)
                        .filter(|p| preset.is_some() && p.preset.is_none())
                        .map(|p| p.margin_for(preset))
                {
                    d.margin.update(cx, |s, cx| s.emplace(&inches(m), cx));
                }
                d.preset = preset;
            },
        ))
    };
    let close = on::<(), _>(st_rc, me, |st: &mut State, _, _, _| st.setup = None);
    page_panel(th)
        .absolute()
        .left(px(at[0]))
        .top(px(at[1]))
        .w(px(260.0))
        .on_key_down(move |e: &KeyDownEvent, window, cx| {
            if e.keystroke.key == "escape" {
                cx.stop_propagation();
                close(&(), window, cx);
            }
        })
        .child(ui::t!(cx, canvas.frame.pageSizeHeading))
        .child(
            div()
                .flex()
                .gap_1()
                .child(pick(
                    0,
                    ui::t!(cx, canvas.frame.letterSize),
                    Some(Preset::Letter),
                ))
                .child(pick(1, ui::t!(cx, canvas.frame.a4Size), Some(Preset::A4)))
                .child(pick(2, ui::t!(cx, canvas.frame.customSize), None)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(ui::t!(cx, canvas.frame.pageMargins))
                .child(
                    Theme::surface(div(), &th.recipes.field.surface.rest)
                        .w(px(70.0))
                        .px_1()
                        .child(
                            text_input("setup-margin")
                                .state(d.margin.downgrade())
                                .caret_color(th.tokens.palette.fg)
                                .w_full(),
                        ),
                )
                .child(ui::t!(cx, canvas.frame.inchesUnit)),
        )
        .child(ui::t!(cx, canvas.textFormatting.lineSpacing))
        .child(div().flex().gap_1().children(SPACINGS.map(|spacing| {
            button(
                format!("setup-spacing-{}", spacing.as_str()),
                line_spacing_label(spacing, cx),
                d.spacing == spacing,
                th,
            )
            .aria_selected(d.spacing == spacing)
            .on_click(on(st_rc, me, move |st: &mut State, _, _, _| {
                if let Some(d) = st.setup.as_mut() {
                    d.spacing = spacing;
                }
            }))
        })))
        .children((p.layout != Layout::Continuous).then(|| {
            button(
                "setup-numbers",
                if d.numbers {
                    ui::t!(cx, canvas.frame.pageNumbersOn)
                } else {
                    ui::t!(cx, canvas.frame.pageNumbersOff)
                },
                false,
                th,
            )
            .on_click(on(st_rc, me, |st: &mut State, _, _, _| {
                if let Some(d) = st.setup.as_mut() {
                    d.numbers = !d.numbers;
                }
            }))
        }))
        .child(
            div()
                .flex()
                .gap_1()
                .child(
                    button("setup-cancel", ui::t!(cx, common.cancel), false, th).on_click(on(
                        st_rc,
                        me,
                        |st: &mut State, _, _, _| st.setup = None,
                    )),
                )
                .child(
                    button("setup-done", ui::t!(cx, common.done), false, th)
                        .when(!valid, |b| b.opacity(0.4))
                        .on_click(on(st_rc, me, move |st: &mut State, view, _, cx| {
                            let Some(d) = st.setup.as_ref() else { return };
                            let (preset, numbers) = (d.preset, d.numbers);
                            let m = d.margin.read(cx).as_str().trim().parse::<f32>().ok();
                            let (Some(m), Some(page), Some((_, b))) =
                                (m, page_of(&view.doc, id), view.doc.find_block(id))
                            else {
                                return;
                            };
                            let spacing = d.spacing;
                            let Some((mut page, width)) = page.setup(preset, m, numbers) else {
                                return;
                            };
                            page.line_spacing = spacing;
                            let mut rect = b.rect;
                            view.doc.set_kind(id, BlockKind::Page(page));
                            if let Some(w) = width {
                                rect[2] = w;
                                view.doc.set_rect(&ElementHandle::Block(id), rect);
                            }
                            st.setup = None;
                        })),
                ),
        )
        .into_any_element()
}

fn find_bar(
    st: &State,
    st_rc: &Rc<RefCell<State>>,
    me: &WeakEntity<CanvasView>,
    th: &Theme,
    ([min, max], under): ([[f32; 2]; 2], f32),
    cx: &App,
) -> Option<AnyElement> {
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
    let bar =
        page_panel(th)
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
            .child(
                Theme::surface(div(), &th.recipes.field.surface.rest)
                    .w(px(200.0))
                    .px_1()
                    .child(
                        text_input("find-query")
                            .state(input.state.downgrade())
                            .placeholder(ui::t!(cx, canvas.search.find))
                            .caret_color(th.tokens.palette.fg)
                            .w_full(),
                    ),
            )
            .child(div().min_w(px(64.0)).child(count))
            .child(
                button("find-prev", ui::t!(cx, canvas.search.prevShort), false, th)
                    .on_click(on(st_rc, me, |st: &mut State, _, _, _| st.find.step(true))),
            )
            .child(
                button("find-next", ui::t!(cx, canvas.search.nextShort), false, th)
                    .on_click(on(st_rc, me, |st: &mut State, _, _, _| st.find.step(false))),
            )
            .child(
                button("find-close", ui::t!(cx, common.close), false, th).on_click(on(
                    st_rc,
                    me,
                    |st: &mut State, _, _, _| st.find.close(),
                )),
            );
    Some(
        div()
            .absolute()
            .bottom(px(under + 16.0))
            .left(px(min[0]))
            .w(px(max[0] - min[0]))
            .flex()
            .justify_center()
            .child(bar)
            .into_any_element(),
    )
}
