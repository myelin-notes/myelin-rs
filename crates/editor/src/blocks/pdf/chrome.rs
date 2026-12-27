use std::{cell::Cell, collections::HashSet, rc::Rc};

use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, MouseButton, Role, SharedString,
    WeakEntity, Window, div, prelude::*, px, svg,
};
use myelin_core::{
    block::{BlobId, Block, BlockId, BlockKind, Id},
    doc::{Document, ElementHandle, PDF_PAGE_GAP, PaintRun, PdfFrame},
};
use ui::{Theme, button, icons};

use super::text;
use crate::{
    session::{Session, remove_all},
    view::CanvasView,
};

const LABEL_H: f32 = 24.0;
const LABEL_UP: f32 = 26.0;
const MENU_BTN: f32 = 22.0;
const MENU_W: f32 = 160.0;
const MENU_ID: &str = "pdf-frame-menu";
// World units, as the pinned app sizes its page buttons.
const BUTTON: f32 = 24.0;
const MIN_BUTTON_PX: f32 = 18.0;
const DELETE_INSET: f32 = 16.0;

/// PDF headers, page buttons and the text extraction of imported files.
#[derive(Default)]
pub struct PdfUi {
    menu: Rc<Cell<Option<BlockId>>>,
    extracted: HashSet<(BlockId, BlobId)>,
}

/// One undo step around an edit made from a button.
fn step(doc: &mut Document, f: impl FnOnce(&mut Document)) {
    doc.canvas_undo_boundary();
    f(doc);
    doc.canvas_undo_boundary();
}

/// Adds a blank page at `position`, sized like the page before it.
fn insert_blank(doc: &mut Document, id: BlockId, position: usize) {
    let Some(pages) = doc.pdf_pages(id) else {
        return;
    };
    let Some(reference) = pages.get(position.saturating_sub(1)) else {
        return;
    };
    step(doc, |doc| {
        doc.insert_pdf_blank(id, position, reference.size);
    });
}

/// Takes what is attached to the page along, or does nothing when any of that is locked.
fn delete_page(doc: &mut Document, id: BlockId, page: Id) {
    let last = doc.pdf_pages(id).is_none_or(|pages| pages.len() < 2);
    let attached = doc.attached(id, Some(page));
    let locked = |e: &ElementHandle| doc.is_locked(e);
    if last || locked(&ElementHandle::Block(id)) || attached.iter().any(locked) {
        return;
    }
    step(doc, |doc| {
        remove_all(doc, attached.into_iter());
        doc.remove_pdf_page(id, page);
    });
}

fn on<E>(
    me: &WeakEntity<CanvasView>,
    f: impl Fn(&mut CanvasView, &mut Window, &mut Context<CanvasView>) + 'static,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let me = me.clone();
    move |_, window, cx| {
        let _ = me.update(cx, |view, vcx| {
            f(view, window, vcx);
            vcx.notify();
        });
    }
}

impl PdfUi {
    /// Extracts the text of every PDF that has none stored, off the main thread.
    pub fn extract(&mut self, doc: &Document, cx: &mut Context<CanvasView>) {
        for block in doc.layers().iter().flat_map(|l| doc.blocks(l.id)) {
            let BlockKind::Pdf { blob, .. } = &block.kind else {
                continue;
            };
            let key = (block.id, blob.clone());
            if self.extracted.contains(&key) {
                continue;
            }
            let id = block.id;
            let Some(originals) = doc.pdf_original_pages(id) else {
                continue;
            };
            let Some(first) = originals.first() else {
                continue;
            };
            if doc.pdf_extracted_text(id, first.id).is_some() {
                self.extracted.insert(key);
                continue;
            }
            // Not marked while the file is still on its way from a peer.
            let Some(bytes) = doc.blobs.get(blob) else {
                continue;
            };
            self.extracted.insert(key);
            let job = cx
                .background_executor()
                .spawn(async move { text::page_texts(&bytes) });
            cx.spawn(async move |this, cx| {
                let Some(texts) = job.await else {
                    return log::error!("PDF text extraction failed");
                };
                let pages: Vec<_> = originals.iter().map(|p| p.id).zip(texts).collect();
                let _ = this.update(cx, |view, cx| {
                    view.doc.set_pdf_extracted_text(id, &pages);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub fn view(
        &self,
        doc: &Document,
        session: &Session,
        window: &Window,
        cx: &mut Context<CanvasView>,
    ) -> Option<AnyElement> {
        let me = cx.entity().downgrade();
        let th = Theme::get(cx);
        let vp = window.viewport_size();
        let (vw, vh) = (vp.width.as_f32(), vp.height.as_f32());
        let s = session.camera.zoom.clamp(0.7, 1.5);
        let mut out = div().absolute().size_full();
        let mut any = false;
        let mut menu = None;
        for (l, layer) in doc.layers().iter().enumerate().filter(|l| l.1.visible) {
            for b in doc.blocks(layer.id) {
                if !matches!(b.kind, BlockKind::Pdf { .. }) {
                    continue;
                }
                let Some(frame) = doc.pdf_frame(b.id, session.block_rect(b)) else {
                    continue;
                };
                let Some([x, y, w, h]) = frame.bounds() else {
                    continue;
                };
                let (o, z) = session.block_view(b);
                let screen = |x: f32, y: f32| [(x + o[0]) * z, (y + o[1]) * z];
                let [left, top] = screen(x, y);
                let margin = 2.0 * PDF_PAGE_GAP;
                let open = self.menu.get() == Some(b.id);
                if !open
                    && (left > vw + margin * z
                        || left + w * z < -margin * z
                        || top - LABEL_UP * s > vh + margin * z
                        || top + h * z < -margin * z)
                {
                    continue;
                }
                any = true;
                let locked = doc.is_locked(&ElementHandle::Block(b.id));
                out = out.child(self.header(
                    b,
                    doc.pdf_file_name(b.id).unwrap_or_default(),
                    !locked,
                    [left, top - LABEL_UP * s],
                    (w * z).max(160.0),
                    s,
                    &me,
                    &th,
                    cx,
                ));
                if locked {
                    continue;
                }
                if open {
                    menu = Some(self.menu_panel(
                        b.id,
                        frame.horizontal,
                        [left, top + 4.0],
                        &me,
                        &th,
                        cx,
                    ));
                }
                let cover = covering(
                    doc,
                    l,
                    b.id,
                    [x - margin, y - margin, w + 2.0 * margin, h + 2.0 * margin],
                );
                let size = (BUTTON * z).max(MIN_BUTTON_PX);
                let place = |at: [f32; 2]| {
                    let [sx, sy] = screen(at[0], at[1]);
                    let world = size / z / 2.0;
                    let hit = |c: &[f32; 4]| {
                        at[0] - world < c[0] + c[2]
                            && at[0] + world > c[0]
                            && at[1] - world < c[1] + c[3]
                            && at[1] + world > c[1]
                    };
                    (sx > -size
                        && sx < vw + size
                        && sy > -size
                        && sy < vh + size
                        && !cover.iter().any(hit))
                    .then_some([sx - size / 2.0, sy - size / 2.0])
                };
                for (position, at) in gaps(&frame, [x, y, w, h]).into_iter().enumerate() {
                    let Some(at) = place(at) else { continue };
                    let id = b.id;
                    out = out.child(
                        page_button(
                            format!("pdf-add-{id}-{position}").into(),
                            ui::t!(cx, canvas.frame.addBlankPage),
                            icons::PLUS,
                            at,
                            size,
                            &th,
                        )
                        .on_click(on(&me, move |view, _, _| {
                            insert_blank(&mut view.doc, id, position)
                        })),
                    );
                }
                if frame.pages.len() < 2 {
                    continue;
                }
                for (position, (page, r)) in frame.pages.iter().zip(&frame.rects).enumerate() {
                    let inset = DELETE_INSET * frame.scale;
                    let Some(at) = place([r[0] + r[2] - inset, r[1] + inset]) else {
                        continue;
                    };
                    let (id, page) = (b.id, page.id);
                    out = out.child(
                        page_button(
                            format!("pdf-delete-{id}-{position}").into(),
                            ui::t!(cx, canvas.frame.deletePage),
                            icons::TRASH,
                            at,
                            size,
                            &th,
                        )
                        .on_click(on(&me, move |view, _, _| {
                            delete_page(&mut view.doc, id, page)
                        })),
                    );
                }
            }
        }
        if let Some(menu) = menu {
            let open = self.menu.clone();
            let close = on::<gpui::MouseDownEvent>(&me, move |_, _, _| open.set(None));
            out = out
                .child(
                    div()
                        .absolute()
                        .size_full()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, close),
                )
                .child(menu);
        }
        any.then(|| out.into_any_element())
    }

    #[allow(clippy::too_many_arguments)]
    fn header(
        &self,
        b: &Block,
        name: String,
        editable: bool,
        at: [f32; 2],
        width: f32,
        s: f32,
        me: &WeakEntity<CanvasView>,
        th: &Theme,
        cx: &App,
    ) -> AnyElement {
        let id = b.id;
        let muted = th.tokens.palette.muted;
        let (fg, hover) = (th.tokens.palette.fg, th.tokens.palette.hover);
        let menu_id = ElementId::from(format!("pdf-menu-{id}"));
        let open = self.menu.clone();
        let menu_btn = editable.then(|| {
            ui::focusable(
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
            .hover_style(move |h| h.bg(hover).text_color(fg))
            .child(
                svg()
                    .path(icons::ELLIPSIS)
                    .size(px(14.0 * s))
                    .flex_none()
                    .text_color(muted),
            )
            .on_click({
                let me = me.clone();
                move |e: &ClickEvent, window, cx| {
                    open.set((open.get() != Some(id)).then_some(id));
                    if e.is_keyboard() && open.get().is_some() {
                        ui::focus(&"pdf-layout-vertical".into(), window, cx);
                    }
                    let _ = me.update(cx, |_, vcx| vcx.notify());
                }
            })
        });
        let title = (!name.is_empty()).then(|| {
            ui::named(
                div(),
                Role::Label,
                ElementId::from(format!("pdf-name-{id}")),
                SharedString::from(name.clone()),
            )
            .min_w_0()
            .truncate()
            .child(name)
        });
        div()
            .absolute()
            .left(px(at[0]))
            .top(px(at[1]))
            .max_w(px(width))
            .h(px(LABEL_H * s))
            .flex()
            .items_center()
            .gap(px(4.0 * s))
            .text_color(muted)
            .text_size(px(11.5 * s))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .children(menu_btn)
            .children(title)
            .into_any_element()
    }

    fn menu_panel(
        &self,
        id: BlockId,
        horizontal: bool,
        at: [f32; 2],
        me: &WeakEntity<CanvasView>,
        th: &Theme,
        cx: &App,
    ) -> AnyElement {
        let trigger = ElementId::from(format!("pdf-menu-{id}"));
        let item = |item_id: &'static str, label: SharedString, row: bool| {
            let (open, trigger) = (self.menu.clone(), trigger.clone());
            button(item_id, label, row == horizontal, th)
                .aria_selected(row == horizontal)
                .track_focus(&ui::focus_handle(&item_id.into(), cx))
                .on_click(on(me, move |view, window, cx| {
                    open.set(None);
                    ui::focus(&trigger, window, cx);
                    step(&mut view.doc, |doc| {
                        doc.set_pdf_horizontal(id, row);
                    });
                }))
        };
        let entries = [
            ("pdf-layout-vertical", ui::t!(cx, canvas.frame.pages), false),
            (
                "pdf-layout-horizontal",
                ui::t!(cx, canvas.frame.columns),
                true,
            ),
        ];
        let mut menu = ui::menu(th)
            .id(MENU_ID)
            .text_color(th.tokens.palette.fg)
            .text_size(th.tokens.text.small)
            .absolute()
            .left(px(at[0]))
            .top(px(at[1]))
            .w(px(MENU_W));
        for (item_id, label, row) in entries.clone() {
            menu = menu.child(item(item_id, label, row));
        }
        let names = entries
            .into_iter()
            .map(|(item_id, label, _)| (ElementId::from(item_id), label))
            .collect();
        let close = on::<()>(me, {
            let open = self.menu.clone();
            move |_, window, cx| {
                open.set(None);
                ui::focus(&trigger, window, cx);
            }
        });
        ui::menu_nav(menu, MENU_ID.into(), names, cx, move |window, cx| {
            close(&(), window, cx)
        })
        .into_any_element()
    }
}

fn page_button(
    id: ElementId,
    label: SharedString,
    glyph: &'static str,
    at: [f32; 2],
    size: f32,
    th: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let p = &th.tokens.palette;
    let (fg, hover) = (p.fg, p.hover);
    ui::focusable(ui::named(div(), Role::Button, id, label), th)
        .absolute()
        .left(px(at[0]))
        .top(px(at[1]))
        .size(px(size))
        .rounded(px(size / 4.0))
        .bg(p.card)
        .border_1()
        .border_color(p.border)
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .cursor_pointer()
        .hover_style(move |h| h.bg(hover).text_color(fg))
        .child(
            svg()
                .path(glyph)
                .size(px(size * 0.6))
                .flex_none()
                .text_color(p.muted),
        )
}

/// Where a blank page can go: before each page and after the last, in the middle of the gap.
fn gaps(frame: &PdfFrame, [x, y, w, h]: [f32; 4]) -> Vec<[f32; 2]> {
    let half = PDF_PAGE_GAP / 2.0 * frame.scale;
    let at = |along: f32| {
        if frame.horizontal {
            [along, y + h / 2.0]
        } else {
            [x + w / 2.0, along]
        }
    };
    let axis = usize::from(!frame.horizontal);
    let mut out: Vec<_> = frame.rects.iter().map(|r| at(r[axis] - half)).collect();
    out.extend(frame.rects.last().map(|r| at(r[axis] + r[axis + 2] + half)));
    out
}

/// World bounds of whatever paints over the PDF within `area`, which hides the buttons beneath it.
fn covering(doc: &Document, layer: usize, pdf: BlockId, area: [f32; 4]) -> Vec<[f32; 4]> {
    let near = |[x, y, w, h]: &[f32; 4]| {
        *x < area[0] + area[2] && x + w > area[0] && *y < area[1] + area[3] && y + h > area[1]
    };
    let rect = |[x, y, right, bottom]: [f32; 4]| [x, y, right - x, bottom - y];
    let mut out: Vec<_> = doc
        .pdf_ink()
        .into_iter()
        .filter(|ink| ink.page == pdf)
        .map(|ink| rect(ink.bounds))
        .collect();
    for (i, l) in doc.layers().iter().enumerate().skip(layer) {
        if !l.visible {
            continue;
        }
        let runs = l.paint_order();
        let above = runs
            .iter()
            .position(|r| matches!(r, PaintRun::Block(id) if *id == pdf))
            .filter(|_| i == layer)
            .map_or(0, |at| at + 1);
        for run in &runs[above..] {
            match run {
                PaintRun::Block(id) => {
                    out.extend(doc.bounds(&ElementHandle::Block(*id)).filter(near));
                }
                // Ink lies on its own frame, which is listed or is this PDF, already covered.
                PaintRun::Ink(..) => {}
                // Cached bounds only: this runs every frame over all the ink above.
                PaintRun::Strokes(range) => out.extend(
                    l.stroke_bounds()[range.start as usize..range.end as usize]
                        .iter()
                        .map(|&b| rect(b))
                        .filter(near),
                ),
            }
        }
    }
    out
}
