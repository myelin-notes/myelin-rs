mod layout;

use layout::{CardInput, CardPlan, Viewport, VisibleUnit, layout_card};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, BoxShadow, Context, Hsla, LineCap, PaintQuad,
    PathBuilder, PathStyle, Role, ScrollWheelEvent, SharedString, StrokeOptions, Window,
    canvas, div, font, img, point, prelude::*, px, size,
};
use myelin_core::{
    block::{BlockId, BlockKind, OutputSource},
    code::{CodeAt, RunItem, RunOutput, Stream, canonicalize},
    doc::{Document, ElementHandle},
    node::{Kind as NodeKind, Node},
};
use ui::Theme;

use super::{
    card::{self, FONT, HEADER_H, LINE_H, PAD, item_text},
    html::Frames,
    media::{self, CELL_PAD, Kind, Media, TABLE_HEAD_H, TABLE_NOTE_H, TABLE_ROW_H, TableView},
    runs::{Card, Gate, cell_box, code_box},
    store::{OutputId, Store},
};
use crate::{
    blocks::{FRAME_RADIUS, page::layout::Laid},
    session::{Session, Tool},
    view::CanvasView,
};

const BUTTON: f32 = 20.0;
const BUTTON_INSET: f32 = 6.0;
const ANCHOR_INSET: f32 = 14.0;
const DASH_SPEED: f32 = 60.0;
const DASH: [f32; 2] = [6.0, 5.0];
const STICK_PX: f32 = 4.0;

struct Spline {
    points: [[f32; 2]; 4],
    highlighted: bool,
    running: bool,
}

struct RunButton {
    frame: BlockId,
    /// The code node, or the table holding the cell block.
    node: BlockId,
    cell: Option<(usize, usize, usize)>,
    /// The id its runs are kept under; a cell block that never ran has none.
    run: Option<BlockId>,
    bounds: [f32; 4],
}

fn sgn(v: f32) -> f32 {
    if v < 0.0 { -1.0 } else { 1.0 }
}

/// The connector from a code block (`anchor`, world x/y/w/h) to its card, as bezier points in world space.
fn spline(anchor: [f32; 4], card: [f32; 4]) -> [[f32; 2]; 4] {
    let [ox, oy, w, h] = card;
    let (al, at, ar, ab) = (
        anchor[0],
        anchor[1],
        anchor[0] + anchor[2],
        anchor[1] + anchor[3],
    );
    let dx = w / 2.0 - ((al + ar) / 2.0 - ox);
    let dy = h / 2.0 - ((at + ab) / 2.0 - oy);
    let horizontal = dx.abs() >= dy.abs();
    let (p0, p3) = if horizontal {
        let right = dx >= 0.0;
        (
            [(if right { ar } else { al }) - ox, at - oy + ANCHOR_INSET],
            [if right { 0.0 } else { w }, ANCHOR_INSET.min(h / 2.0)],
        )
    } else {
        let below = dy >= 0.0;
        (
            [al - ox + ANCHOR_INSET, (if below { ab } else { at }) - oy],
            [ANCHOR_INSET.min(w / 2.0), if below { 0.0 } else { h }],
        )
    };
    let (d, span) = if horizontal {
        ([sgn(p3[0] - p0[0]), 0.0], (p3[0] - p0[0]).abs())
    } else {
        ([0.0, sgn(p3[1] - p0[1])], (p3[1] - p0[1]).abs())
    };
    let reach = (span * 0.5).clamp(16.0, 120.0);
    let c1 = [p0[0] + d[0] * reach, p0[1] + d[1] * reach];
    let c2 = [p3[0] - d[0] * reach, p3[1] - d[1] * reach];
    [p0, c1, c2, p3].map(|q| [q[0] + ox, q[1] + oy])
}

fn paint_spline(window: &mut Window, spline: &Spline, color: Hsla, phase: f32) {
    let p = &spline.points;
    let pt = |q: [f32; 2]| point(px(q[0]), px(q[1]));
    let opts = StrokeOptions::default()
        .with_line_width(1.5)
        .with_line_cap(LineCap::Round);
    let mut b = PathBuilder::stroke(px(1.5)).with_style(PathStyle::Stroke(opts));
    if spline.running {
        // The pattern shifted forward by `phase`, so dashes march from the block to the card.
        let len: f32 = p
            .windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum();
        let period = DASH[0] + DASH[1];
        let mut arr = if phase <= DASH[0] - 1.0 {
            vec![0.01, phase.max(0.01)]
        } else {
            vec![period - phase, DASH[1]]
        };
        for _ in 0..(len / period) as usize + 2 {
            arr.extend(DASH);
        }
        b = b.dash_array(&arr.into_iter().map(px).collect::<Vec<_>>());
    }
    b.move_to(pt(p[0]));
    b.cubic_bezier_to(pt(p[3]), pt(p[1]), pt(p[2]));
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
    for q in [p[0], p[3]] {
        let r = px(2.5);
        window.paint_quad(
            PaintQuad::new(Bounds::new(
                point(px(q[0]) - r, px(q[1]) - r),
                size(r * 2.0, r * 2.0),
            ))
            .background(color)
            .corner_radii(r),
        );
    }
}

fn output<'a>(
    source: &'a OutputSource,
    store: &'a Store,
) -> Option<(&'a RunOutput, bool, OutputId)> {
    match source {
        OutputSource::Empty { .. } => None,
        OutputSource::Snapshot(o) => Some((o, false, OutputId::Saved)),
        OutputSource::Live { node, .. } => {
            let s = store.get(*node)?;
            Some((&s.output, s.running(), OutputId::Live(s.generation)))
        }
    }
}

fn retain_media(
    card: &mut Card,
    id: OutputId,
    out: &RunOutput,
    freed: &mut Vec<Arc<gpui::RenderImage>>,
) {
    let same = card.output_id.replace(id) == Some(id);
    card.media.retain(|seq, media| {
        let keep = same
            && seq
                .checked_sub(out.dropped)
                .is_some_and(|i| i < out.items.len() as u64);
        if !keep && let Media::Image { img, .. } = media {
            freed.push(img.clone());
        }
        keep
    });
}

fn retain_cards(
    cards: &mut HashMap<BlockId, Card>,
    live: &HashSet<BlockId>,
    freed: &mut Vec<Arc<gpui::RenderImage>>,
) {
    cards.retain(|id, card| {
        if live.contains(id) {
            return true;
        }
        freed.extend(card.media.drain().filter_map(|(_, m)| {
            if let Media::Image { img, .. } = m {
                Some(img)
            } else {
                None
            }
        }));
        false
    });
}

fn group(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn at<E: Styled>(e: E, top: f32, u: &media::Unit, z: f32) -> E {
    e.absolute()
        .left(px(PAD[0] * z))
        .top(px(top * z))
        .w(px(u.w * z))
        .h(px(u.h * z))
}

struct Look {
    muted: Hsla,
    border: Hsla,
    strong: Hsla,
    card: Hsla,
    hover: Hsla,
}

/// A table card item: headers pinned over rows that scroll both ways, drawn only where visible.
fn table_el(
    (id, output_id, seq): (BlockId, OutputId, u64),
    view: &TableView,
    [w, h]: [f32; 2],
    s: f32,
    select: bool,
    l: &Look,
    cx: &mut Context<CanvasView>,
) -> AnyElement {
    let (vw, vh) = (w - 2.0, h - 2.0);
    let [sx, sy] = view.scroll;
    let (tw, mono) = (view.width(), 11.0 * s);
    let rows_h = vh - TABLE_HEAD_H;
    let first = (sy / TABLE_ROW_H).floor().max(0.0) as usize;
    let last = (((sy + rows_h) / TABLE_ROW_H).ceil() as usize).min(view.table.rows.len());
    let cell = |w: f32, text: SharedString, c: usize, right: bool, index: bool| {
        let d = div()
            .w(px(w * s))
            .h_full()
            .flex_none()
            .px(px(CELL_PAD / 2.0 * s))
            .flex()
            .items_center()
            .whitespace_nowrap()
            .overflow_hidden()
            .text_size(px(mono))
            .child(text);
        let d = if right { d.justify_end() } else { d };
        let _ = c;
        if index {
            d.text_color(l.muted)
                .font_weight(gpui::FontWeight::SEMIBOLD)
        } else {
            d
        }
    };
    let head = {
        let mut row = div()
            .absolute()
            .left(px(-sx * s))
            .top(px(0.0))
            .w(px(tw * s))
            .h(px(TABLE_HEAD_H * s))
            .flex()
            .bg(l.card)
            .border_b(px(s))
            .border_color(l.strong);
        for (c, col) in view.table.columns.iter().enumerate() {
            let arrow = match view.sort {
                Some((sc, desc)) if sc == c => {
                    if desc {
                        " ↓"
                    } else {
                        " ↑"
                    }
                }
                _ => "",
            };
            let b = ui::named(
                div(),
                Role::Button,
                SharedString::from(format!("code-sort-{id}-{seq}-{c}")),
                SharedString::from(col.name.clone()),
            )
            .w(px(view.widths[c] * s))
            .h_full()
            .flex_none()
            .px(px(CELL_PAD / 2.0 * s))
            .flex()
            .items_center()
            .whitespace_nowrap()
            .overflow_hidden()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_size(px(mono))
            .child(SharedString::from(format!("{}{arrow}", col.name)));
            let hover = l.hover;
            row = row.child(if select {
                b.occlude()
                    .cursor_pointer()
                    .hover_style(move |st| st.bg(hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(Media::Table(t)) = this
                            .runs
                            .cards
                            .get_mut(&id)
                            .filter(|c| c.output_id == Some(output_id))
                            .and_then(|c| c.media.get_mut(&seq))
                        {
                            t.cycle(c);
                        }
                        cx.notify();
                    }))
            } else {
                b
            });
        }
        row
    };
    let mut body = div()
        .absolute()
        .left(px(0.0))
        .top(px(TABLE_HEAD_H * s))
        .w(px(vw * s))
        .h(px(rows_h.max(0.0) * s))
        .overflow_hidden();
    for k in first..last {
        let r = &view.table.rows[view.order[k]];
        let mut row = div()
            .absolute()
            .left(px(-sx * s))
            .top(px((k as f32 * TABLE_ROW_H - sy) * s))
            .w(px(tw * s))
            .h(px(TABLE_ROW_H * s))
            .flex()
            .border_b(px(s))
            .border_color(l.border);
        for (c, col) in view.table.columns.iter().enumerate() {
            row = row.child(cell(
                view.widths[c],
                SharedString::from(r[c].text.clone()),
                c,
                col.numeric,
                col.index,
            ));
        }
        body = body.child(row);
    }
    if view.note() && last == view.table.rows.len() {
        let text = format!(
            "Showing first {} of {} rows",
            group(view.table.rows.len()),
            group(view.table.total)
        );
        body = body.child(
            div()
                .absolute()
                .left(px(0.0))
                .top(px((view.table.rows.len() as f32 * TABLE_ROW_H - sy) * s))
                .h(px(TABLE_NOTE_H * s))
                .px(px(8.0 * s))
                .flex()
                .items_center()
                .text_size(px(mono))
                .text_color(l.muted)
                .child(text),
        );
    }
    let d = ui::named(
        div(),
        Role::Group,
        SharedString::from(format!("code-table-{id}-{seq}")),
        SharedString::from("Table"),
    )
    .relative()
    .w(px(w * s))
    .h(px(h * s))
    .border(px(s))
    .border_color(l.border)
    .rounded(px(6.0 * s))
    .overflow_hidden()
    .child(head)
    .child(body);
    if select {
        return d
            .on_scroll_wheel(cx.listener(move |this, e: &ScrollWheelEvent, _, cx| {
                let Some(Media::Table(t)) = this
                    .runs
                    .cards
                    .get_mut(&id)
                    .filter(|c| c.output_id == Some(output_id))
                    .and_then(|c| c.media.get_mut(&seq))
                else {
                    return;
                };
                if e.modifiers.control {
                    return;
                }
                let d = e.delta.pixel_delta(px(TABLE_ROW_H * s));
                let old = t.scroll;
                let (dx, dy) = if e.modifiers.shift {
                    (d.y.as_f32() + d.x.as_f32(), 0.0)
                } else {
                    (d.x.as_f32(), d.y.as_f32())
                };
                t.scroll = [
                    (old[0] - dx / s).clamp(0.0, t.max[0]),
                    (old[1] - dy / s).clamp(0.0, t.max[1]),
                ];
                if t.scroll != old {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .into_any_element();
    }
    d.into_any_element()
}

struct Scene<'a> {
    cards: Vec<CardPlan<'a>>,
    splines: Vec<Spline>,
    buttons: Vec<RunButton>,
    freed: Vec<Arc<gpui::RenderImage>>,
}

struct Preparation<'a> {
    session: &'a Session,
    view: &'a Viewport,
    frames: &'a Frames,
    svg: &'a gpui::SvgRenderer,
    gate: bool,
}

fn prepare<'a>(
    doc: &'a Document,
    store: &'a Store,
    cache: &mut HashMap<BlockId, Card>,
    prep: Preparation<'_>,
) -> Scene<'a> {
    let Preparation {
        session,
        view,
        frames,
        svg,
        gate,
    } = prep;
    let (o, z) = (view.offset, view.zoom);
    let (mut live, mut freed) = (HashSet::new(), Vec::new());
    let (mut cards, mut splines, mut buttons) = (Vec::new(), Vec::new(), Vec::new());
    for l in doc.layers().iter().filter(|l| l.visible) {
        for b in doc.blocks(l.id) {
            let (r, (offset, zoom)) = (session.block_rect(b), session.block_view(b));
            let view = &Viewport {
                offset,
                zoom,
                ..*view
            };
            match &b.kind {
                BlockKind::CodeOutput { source, .. } => {
                    let Some((out, running, output_id)) = output(source, store) else {
                        continue;
                    };
                    live.insert(b.id);
                    if !view.visible(r) {
                        if let Some(c) = cache.get_mut(&b.id) {
                            retain_media(c, output_id, out, &mut freed);
                        }
                        continue;
                    }
                    let selected = session.selected == Some(ElementHandle::Block(b.id));
                    if let OutputSource::Live {
                        frame: f, node: n, ..
                    } = source
                        && let Some((_, bx)) = code_box(doc, session, *f, *n)
                    {
                        let card = session.block_affine(b).map_or(r, |a| a.bounds(r));
                        let q =
                            spline(bx, card).map(|q| [(q[0] + o[0]) * z, (q[1] + o[1]) * z]);
                        splines.push(Spline {
                            points: q,
                            highlighted: running || selected,
                            running,
                        });
                    }
                    let id = b.id;
                    let c = cache.entry(id).or_default();
                    retain_media(c, output_id, out, &mut freed);
                    for (i, item) in out.items.iter().enumerate() {
                        if let Some(mime) = media::mime(item) {
                            c.media
                                .entry(out.dropped + i as u64)
                                .or_insert_with(|| Media::build(item, mime, view.advance, svg));
                        }
                    }
                    let input = CardInput {
                        id,
                        node: source.node(),
                        rect: r,
                        output: out,
                        output_id,
                        running,
                    };
                    cards.push(layout_card(input, c, view, |key| frames.height(key)));
                }
                BlockKind::Page(page) if gate => {
                    let Some(laid) = session.flow.laid_of(doc, b.id) else {
                        continue;
                    };
                    for chip in &laid.chips {
                        let para = &laid.paras[chip.para];
                        if para.lang.as_deref().and_then(canonicalize).is_none() {
                            continue;
                        }
                        let bx = laid.code_box(chip);
                        let top = chip.rect[1] + (chip.rect[3] - BUTTON) / 2.0;
                        let at = [
                            r[0] + bx[0] + bx[2] - BUTTON_INSET - BUTTON,
                            r[1] + top,
                            BUTTON,
                            BUTTON,
                        ];
                        if view.visible(at) {
                            buttons.push(RunButton {
                                frame: b.id,
                                node: para.id,
                                cell: None,
                                run: Some(para.id),
                                bounds: view.screen(at),
                            });
                        }
                    }
                    cell_buttons(&page.nodes, &laid, b.id, r, view, &mut buttons);
                }
                _ => {}
            }
        }
    }

    retain_cards(cache, &live, &mut freed);
    Scene {
        cards,
        splines,
        buttons,
        freed,
    }
}

/// Run buttons at the top right of runnable code blocks in cells.
fn cell_buttons(
    nodes: &[Node],
    laid: &Laid,
    frame: BlockId,
    r: [f32; 4],
    view: &Viewport,
    out: &mut Vec<RunButton>,
) {
    for (i, n) in nodes.iter().enumerate() {
        let NodeKind::Table(t) = &n.kind else {
            continue;
        };
        for c in t.code_blocks().filter(|c| canonicalize(c.lang).is_some()) {
            let cell = (c.row, c.column, c.at);
            let at = CodeAt {
                node: i,
                cell: Some(cell),
            };
            let Some(bx) = cell_box(laid, nodes, at) else {
                continue;
            };
            let at = [r[0] + bx[0] + bx[2] - BUTTON, r[1] + bx[1], BUTTON, BUTTON];
            if view.visible(at) {
                out.push(RunButton {
                    frame,
                    node: n.id,
                    cell: Some(cell),
                    run: c.id,
                    bounds: view.screen(at),
                });
            }
        }
    }
}

struct Style<'a> {
    theme: &'a Theme,
    look: Look,
    zoom: f32,
    select: bool,
}

fn render_items(
    plan: &CardPlan<'_>,
    c: &Card,
    style: &Style<'_>,
    cx: &mut Context<CanvasView>,
) -> Vec<AnyElement> {
    let CardInput {
        id,
        output: out,
        output_id,
        ..
    } = plan.input;
    let p = &style.theme.tokens.palette;
    let (fg, err, z) = (p.fg, p.destructive_text, style.zoom);
    let mut kids = Vec::with_capacity(plan.visible.len());
    for VisibleUnit {
        index: ix,
        top,
        unit: u,
    } in &plan.visible
    {
        let top = *top;
        let Kind::Item(i) = u.kind else {
            let (text, color) = match u.kind {
                Kind::Row(ri) => {
                    let row = &plan.rows[ri];
                    let item = &out.items[row.item];
                    (
                        SharedString::from(item_text(item)[row.start..row.end].to_owned()),
                        if matches!(
                            item,
                            RunItem::Line {
                                stream: Stream::Stderr,
                                ..
                            }
                        ) {
                            err
                        } else {
                            fg
                        },
                    )
                }
                _ => (
                    ui::t!(cx, canvas.codeOutput.droppedLines, count = out.dropped),
                    err,
                ),
            };
            kids.push(
                at(
                    ui::named(
                        div(),
                        Role::Label,
                        SharedString::from(format!("code-line-{id}-{ix}")),
                        text.clone(),
                    ),
                    top,
                    u,
                    z,
                )
                .whitespace_nowrap()
                .text_color(color)
                .child(text)
                .into_any_element(),
            );
            continue;
        };
        let seq = out.dropped + i as u64;
        let name = SharedString::from(format!("{id}-{ix}"));
        match c.media.get(&seq) {
            Some(Media::Image { img: im, .. }) => {
                let pic = img(im.clone()).size_full();
                kids.push(
                    at(
                        ui::named(
                            div(),
                            Role::Image,
                            SharedString::from(format!("code-image-{name}")),
                            ui::t!(cx, canvas.codeOutput.title),
                        ),
                        top,
                        u,
                        z,
                    )
                    .rounded(px(6.0 * z))
                    .overflow_hidden()
                    .bg(gpui::white())
                    .child(pic)
                    .into_any_element(),
                );
            }
            Some(Media::Table(t)) => {
                kids.push(
                    at(div(), top, u, z)
                        .child(table_el(
                            (id, output_id, seq),
                            t,
                            [u.w, u.h],
                            z,
                            style.select,
                            &style.look,
                            cx,
                        ))
                        .into_any_element(),
                );
            }
            Some(Media::Html) => {
                kids.push(
                    at(
                        ui::named(
                            div(),
                            Role::Group,
                            SharedString::from(format!("code-frame-{name}")),
                            ui::t!(cx, canvas.codeOutput.title),
                        ),
                        top,
                        u,
                        z,
                    )
                    .bg(gpui::white())
                    .border(px(z))
                    .border_color(p.border)
                    .rounded(px(6.0 * z))
                    .into_any_element(),
                );
            }
            Some(Media::Bad) | None => {
                let text = SharedString::from(item_text(&out.items[i]).to_owned());
                kids.push(
                    at(
                        ui::named(
                            div(),
                            Role::Label,
                            SharedString::from(format!("code-line-{name}")),
                            text.clone(),
                        ),
                        top,
                        u,
                        z,
                    )
                    .whitespace_nowrap()
                    .text_color(err)
                    .child(text)
                    .into_any_element(),
                );
            }
        }
    }
    kids
}

fn render_card(
    plan: &CardPlan<'_>,
    card: &Card,
    style: &Style<'_>,
    cx: &mut Context<CanvasView>,
) -> AnyElement {
    let CardInput {
        id,
        node,
        output: out_data,
        running,
        ..
    } = plan.input;
    let [x, y, width, height] = plan.bounds;
    let (th, s, select) = (style.theme, style.zoom, style.select);
    let p = &th.tokens.palette;
    let status: SharedString = match (&out_data.result, running) {
        (_, true) => ui::t!(cx, canvas.codeOutput.running),
        (Some(res), _) if res.cancelled => ui::t!(cx, canvas.codeOutput.stopped),
        (Some(res), _) if res.error.is_some() => ui::t!(cx, canvas.codeOutput.failed),
        (Some(res), _) if res.exit_code != Some(0) => ui::t!(
            cx,
            canvas.codeOutput.exitCode,
            code = res.exit_code.map_or("null".into(), |c| c.to_string())
        ),
        (Some(res), _) => ui::t!(
            cx,
            canvas.codeOutput.doneIn,
            duration = card::format_duration(res.duration_ms)
        ),
        _ => SharedString::default(),
    };
    let dot = div()
        .size(px(6.0 * s))
        .rounded_full()
        .bg(p.primary)
        .with_animation(
            SharedString::from(format!("code-pulse-{id}")),
            Animation::new(std::time::Duration::from_millis(1200)).repeat(),
            |d, t| d.opacity(1.0 - 0.7 * (1.0 - (2.0 * t - 1.0).abs())),
        );
    let stop = node.filter(|_| running).map(|node| {
        let button = ui::named(
            div(),
            Role::Button,
            SharedString::from(format!("code-stop-{id}")),
            ui::t!(cx, canvas.codeOutput.stop),
        )
        .size(px(18.0 * s))
        .rounded(px(5.0 * s))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.0 * s))
        .child("■");
        let (hover, fg) = (p.hover, p.fg);
        if select {
            button
                .occlude()
                .cursor_pointer()
                .hover_style(move |st| st.bg(hover).text_color(fg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.runs.stop(node);
                    cx.notify();
                }))
        } else {
            button
        }
    });
    let header = div()
        .h(px(HEADER_H * s))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.0 * s))
        .px(px(PAD[0] * s))
        .border_b(px(s))
        .border_color(p.border)
        .text_size(px(11.0 * s))
        .text_color(p.muted)
        .child(
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(out_data.language.name()),
        )
        .child(
            ui::named(
                div(),
                Role::Label,
                SharedString::from(format!("code-status-{id}")),
                status.clone(),
            )
            .ml_auto()
            .flex()
            .items_center()
            .gap(px(5.0 * s))
            .when(running, |d| d.child(dot))
            .child(status),
        )
        .children(stop);
    let mono = th.tokens.fonts.mono.clone();
    let body = div()
        .relative()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .font_family(mono)
        .text_size(px(FONT * s))
        .text_color(p.fg);
    let body = if plan.empty && !running {
        body.px(px(PAD[0] * s))
            .py(px(PAD[1] * s))
            .text_color(p.muted)
            .child(
                ui::named(
                    div(),
                    Role::Label,
                    SharedString::from(format!("code-empty-{id}")),
                    ui::t!(cx, canvas.codeOutput.empty),
                )
                .child(ui::t!(cx, canvas.codeOutput.empty)),
            )
    } else {
        body.when(select, |b| {
            b.occlude().on_scroll_wheel(cx.listener(
                move |this, e: &ScrollWheelEvent, _, cx| {
                    if e.modifiers.control {
                        this.scroll(e, cx);
                        cx.stop_propagation();
                    } else if let Some(c) = this.runs.cards.get_mut(&id) {
                        let dy = e.delta.pixel_delta(px(LINE_H * s)).y.as_f32() / s;
                        c.scroll = (c.scroll - dy).clamp(0.0, c.max_scroll);
                        c.follow = c.scroll >= c.max_scroll - STICK_PX;
                        cx.notify();
                    }
                },
            ))
        })
        .children(render_items(plan, card, style, cx))
    };
    let shadow = BoxShadow::new(
        px(0.0),
        px(8.0 * s),
        gpui::hsla(0.0, 0.0, 0.0, if th.dark { 0.4 } else { 0.18 }),
    )
    .blur_radius(px(24.0 * s))
    .spread_radius(px(-8.0 * s));
    ui::named(
        div(),
        Role::Group,
        SharedString::from(format!("code-output-{id}")),
        ui::t!(cx, canvas.codeOutput.title),
    )
    .absolute()
    .left(px(x))
    .top(px(y))
    .w(px(width))
    .h(px(height))
    .flex()
    .flex_col()
    .overflow_hidden()
    .bg(p.card)
    .border(px(s))
    .border_color(p.border_strong)
    .rounded(px(FRAME_RADIUS * s))
    .shadow(vec![shadow])
    .child(header)
    .child(body)
    .into_any_element()
}

/// Run buttons over code blocks, output cards and their connectors, as real controls over the GPU page; the rest stays click-through.
pub fn overlay(
    v: &mut CanvasView,
    window: &mut Window,
    th: &Theme,
    cx: &mut Context<CanvasView>,
) -> Option<AnyElement> {
    let p = &th.tokens.palette;
    let (o, z) = (v.session.camera.offset, v.session.camera.zoom);
    let vp = window.viewport_size();
    let select = v.session.selected_tool() == Tool::Select;
    let gate = cx.has_global::<Gate>();
    let adv = {
        let ts = window.text_system();
        ts.advance(
            ts.resolve_font(&font(th.tokens.fonts.mono.clone())),
            px(FONT),
            'm',
        )
        .map_or(7.2, |s| s.width.as_f32())
    };
    let phase = (v.runs.t0.elapsed().as_secs_f32() * DASH_SPEED) % (DASH[0] + DASH[1]);
    let svg = cx.svg_renderer();
    let view = Viewport {
        offset: o,
        zoom: z,
        size: [vp.width.as_f32(), vp.height.as_f32()],
        advance: adv,
    };
    let prep = Preparation {
        session: &v.session,
        view: &view,
        frames: &v.runs.frames,
        svg: &svg,
        gate,
    };
    let Scene {
        cards,
        splines,
        buttons,
        freed,
    } = prepare(&v.doc, &v.runs.store, &mut v.runs.cards, prep);
    let look = Look {
        muted: p.muted,
        border: p.border,
        strong: p.border_strong,
        card: p.card,
        hover: p.hover,
    };
    let mut style = Style {
        theme: th,
        zoom: z,
        select,
        look,
    };
    let mut out = div().absolute().size_full();
    if !splines.is_empty() {
        let (active, idle) = (p.selection, p.border);
        out = out.child(
            canvas(
                |_, _, _| (),
                move |_, (), window, _| {
                    for spline in &splines {
                        paint_spline(
                            window,
                            spline,
                            if spline.highlighted { active } else { idle },
                            phase,
                        );
                    }
                },
            )
            .absolute()
            .size_full(),
        );
    }
    for plan in &cards {
        style.zoom = plan.zoom;
        out = out.child(render_card(plan, &v.runs.cards[&plan.input.id], &style, cx));
    }
    if cards.iter().any(|plan| !plan.frames.is_empty()) {
        // Cached canvas hitboxes retain their IDs while the HUD above them changes.
        let marker = v.runs.frames.marker();
        out = out.child(
            canvas(
                move |_, window, _| {
                    marker.set(Some(
                        window
                            .insert_hitbox(Bounds::default(), gpui::HitboxBehavior::Normal)
                            .id,
                    ));
                },
                |_, _, _, _| {},
            )
            .absolute(),
        );
    }
    let mut plans = cards.iter();
    while let Some(plan) = plans.next() {
        for frame in &plan.frames {
            let above = plans.as_slice().iter().map(|p| p.bounds);
            v.runs.frames.show(
                window,
                frame.key,
                frame.html,
                frame.placement,
                plan.zoom,
                above,
                cx,
            );
        }
    }
    v.runs.frames.sweep(|(id, output, seq)| {
        v.runs.cards.get(&id).is_some_and(|c| {
            c.output_id == Some(output) && matches!(c.media.get(&seq), Some(Media::Html))
        })
    });
    for img in freed {
        cx.drop_image(img, Some(window));
    }
    let any = !cards.is_empty() || !buttons.is_empty();
    for RunButton {
        frame,
        node,
        cell,
        run,
        bounds: [x, y, width, _],
    } in buttons
    {
        let running = run.is_some_and(|id| v.runs.running(id));
        let s = width / BUTTON;
        let label = if running {
            ui::t!(cx, canvas.codeOutput.stop)
        } else {
            ui::t!(cx, canvas.codeOutput.run)
        };
        let (muted, primary) = (p.muted, p.primary);
        out = out.child(
            ui::named(
                div(),
                Role::Button,
                SharedString::from(match cell {
                    None => format!("code-run-{node}"),
                    Some((row, col, at)) => format!("code-run-{node}-{row}-{col}-{at}"),
                }),
                label,
            )
            .absolute()
            .left(px(x))
            .top(px(y))
            .size(px(width))
            .rounded(px(6.0 * s))
            .bg(p.surface)
            .text_color(muted)
            .hover_style(move |st| st.text_color(primary))
            .text_size(px(11.0 * s))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .cursor_pointer()
            .child(if running { "■" } else { "▶" })
            .on_click(
                cx.listener(move |this, _, _, cx| this.toggle_run(frame, node, cell, cx)),
            ),
        );
    }
    any.then(|| out.into_any_element())
}

#[test]
fn rerun_and_saved_snapshot_do_not_reuse_the_first_html_frame() {
    use myelin_core::code::Lang;

    let node = BlockId::from_u128(1);
    let card = BlockId::from_u128(2);
    let live = OutputSource::Live {
        frame: card,
        node,
        placement: myelin_core::block::OutputPlacement::Attached,
    };
    let key = |kind: &OutputSource, store: &Store| -> super::html::Key {
        let (out, _, id) = output(kind, store).unwrap();
        (card, id, out.dropped)
    };
    let mut store = Store::default();
    store.start(node, Lang::Python);
    let first = key(&live, &store);
    store.append(
        node,
        [RunItem::Display {
            data: [("text/html".into(), "<p>first</p>".into())]
                .into_iter()
                .collect(),
            metadata: Default::default(),
        }],
    );
    assert_eq!(key(&live, &store), first);
    let snapshot = OutputSource::Snapshot(store.get(node).unwrap().output.clone());
    store.start(node, Lang::Python);
    let second = key(&live, &store);
    assert_ne!(first, second);
    assert_ne!(key(&snapshot, &store), first);
    assert_ne!(key(&snapshot, &store), second);
}

#[test]
fn offscreen_eviction_and_card_removal_release_cached_media() {
    let id = BlockId::from_u128(1);
    let output = OutputId::Live(1);
    let mut card = Card {
        output_id: Some(output),
        ..Default::default()
    };
    let image = || Media::Image {
        img: Arc::new(gpui::RenderImage::new(Vec::new())),
        width: 1.0,
        ratio: 1.0,
    };
    card.media
        .extend([(0, Media::Html), (1, image()), (2, image())]);
    let mut freed = Vec::new();
    let out = RunOutput {
        language: myelin_core::code::Lang::Python,
        items: vec![RunItem::Display {
            data: Default::default(),
            metadata: Default::default(),
        }],
        dropped: 2,
        result: None,
    };
    retain_media(&mut card, output, &out, &mut freed);
    assert_eq!(card.media.len(), 1);
    assert!(card.media.contains_key(&2));
    assert_eq!(freed.len(), 1);

    let mut cards = HashMap::from([(id, card)]);
    retain_cards(&mut cards, &HashSet::new(), &mut freed);
    assert!(cards.is_empty());
    assert_eq!(freed.len(), 2);
}
