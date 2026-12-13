use std::ops::Range;

use gpui::{
    Animation, AnimationExt, AnyElement, BoxShadow, Bounds, Context, Hsla, LineCap, PaintQuad, PathBuilder, PathStyle, Role, ScrollWheelEvent, SharedString, StrokeOptions, Window, canvas, div, font, point, prelude::*, px, size,
    uniform_list,
};
use myelin_core::{
    block::{BlockId, BlockKind},
    code::{RunItem, RunOutput, Stream, canonicalize},
    doc::{Document, ElementHandle},
};
use ui::Theme;

use super::{
    card::{self, FONT, HEADER_H, LINE_H, PAD, item_text},
    runs::{Card, Gate, code_box},
    store::Store,
};
use crate::{session::Tool, view::CanvasView};

const BUTTON: f32 = 20.0;
const BUTTON_INSET: f32 = 6.0;
const ANCHOR_INSET: f32 = 14.0;
const DASH_SPEED: f32 = 60.0;
const DASH: [f32; 2] = [6.0, 5.0];
const STICK_PX: f32 = 4.0;

type Spline = ([[f32; 2]; 4], Hsla, bool);

fn sgn(v: f32) -> f32 {
    if v < 0.0 { -1.0 } else { 1.0 }
}

/// The connector from a code block (`anchor`, world x/y/w/h) to its card, as bezier points in world space.
fn spline(anchor: [f32; 4], card: [f32; 4]) -> [[f32; 2]; 4] {
    let [ox, oy, w, h] = card;
    let (al, at, ar, ab) = (anchor[0], anchor[1], anchor[0] + anchor[2], anchor[1] + anchor[3]);
    let dx = w / 2.0 - ((al + ar) / 2.0 - ox);
    let dy = h / 2.0 - ((at + ab) / 2.0 - oy);
    let horizontal = dx.abs() >= dy.abs();
    let (p0, p3) = if horizontal {
        let right = dx >= 0.0;
        ([(if right { ar } else { al }) - ox, at - oy + ANCHOR_INSET], [if right { 0.0 } else { w }, ANCHOR_INSET.min(h / 2.0)])
    } else {
        let below = dy >= 0.0;
        ([al - ox + ANCHOR_INSET, (if below { ab } else { at }) - oy], [ANCHOR_INSET.min(w / 2.0), if below { 0.0 } else { h }])
    };
    let (d, span) = if horizontal { ([sgn(p3[0] - p0[0]), 0.0], (p3[0] - p0[0]).abs()) } else { ([0.0, sgn(p3[1] - p0[1])], (p3[1] - p0[1]).abs()) };
    let reach = (span * 0.5).clamp(16.0, 120.0);
    let c1 = [p0[0] + d[0] * reach, p0[1] + d[1] * reach];
    let c2 = [p3[0] - d[0] * reach, p3[1] - d[1] * reach];
    [p0, c1, c2, p3].map(|q| [q[0] + ox, q[1] + oy])
}

fn paint_spline(window: &mut Window, (p, color, running): &Spline, phase: f32) {
    let pt = |q: [f32; 2]| point(px(q[0]), px(q[1]));
    let opts = StrokeOptions::default().with_line_width(1.5).with_line_cap(LineCap::Round);
    let mut b = PathBuilder::stroke(px(1.5)).with_style(PathStyle::Stroke(opts));
    if *running {
        // The pattern shifted forward by `phase`, so dashes march from the block to the card.
        let len: f32 = p.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum();
        let period = DASH[0] + DASH[1];
        let mut arr = if phase <= DASH[0] - 1.0 { vec![0.01, phase.max(0.01)] } else { vec![period - phase, DASH[1]] };
        for _ in 0..(len / period) as usize + 2 {
            arr.extend(DASH);
        }
        b = b.dash_array(&arr.into_iter().map(px).collect::<Vec<_>>());
    }
    b.move_to(pt(p[0]));
    b.cubic_bezier_to(pt(p[3]), pt(p[1]), pt(p[2]));
    if let Ok(path) = b.build() {
        window.paint_path(path, *color);
    }
    for q in [p[0], p[3]] {
        let r = px(2.5);
        window.paint_quad(PaintQuad::new(Bounds::new(point(px(q[0]) - r, px(q[1]) - r), size(r * 2.0, r * 2.0))).background(*color).corner_radii(r));
    }
}

fn output<'a>(doc: &'a Document, store: &'a Store, card: BlockId) -> Option<(&'a RunOutput, bool)> {
    let (_, b) = doc.find_block(card)?;
    let BlockKind::CodeOutput { node, saved, .. } = &b.kind else { return None };
    match (saved, node.and_then(|n| store.get(n))) {
        (Some(o), _) => Some((o, false)),
        (None, Some(s)) => Some((&s.output, s.running())),
        _ => None,
    }
}

/// Run buttons over code blocks, output cards and their connectors, as real controls over the GPU page; the rest stays click-through.
pub fn overlay(v: &mut CanvasView, window: &mut Window, th: &Theme, cx: &mut Context<CanvasView>) -> Option<AnyElement> {
    let p = &th.tokens.palette;
    let (o, z) = (v.session.camera.offset, v.session.camera.zoom);
    let vp = window.viewport_size();
    let seen = |r: [f32; 4]| {
        let (x, y) = ((r[0] + o[0]) * z, (r[1] + o[1]) * z);
        x <= vp.width.as_f32() && y <= vp.height.as_f32() && x + r[2] * z >= 0.0 && y + r[3] * z >= 0.0
    };
    let select = v.session.selected_tool() == Tool::Select;
    let gate = cx.has_global::<Gate>();
    let adv = {
        let ts = window.text_system();
        ts.advance(ts.resolve_font(&font(th.tokens.fonts.mono.clone())), px(FONT), 'm').map_or(7.2, |s| s.width.as_f32())
    };
    let phase = (v.runs.t0.elapsed().as_secs_f32() * DASH_SPEED) % (DASH[0] + DASH[1]);
    let mut splines: Vec<Spline> = Vec::new();
    let mut cards = Vec::new();
    let mut buttons = Vec::new();
    let doc = &v.doc;
    for l in doc.layers().iter().filter(|l| l.visible) {
        for b in doc.blocks(l.id) {
            let r = v.session.block_rect(b);
            match &b.kind {
                BlockKind::CodeOutput { frame, node, detached, .. } => {
                    if !seen(r) {
                        continue;
                    }
                    let Some((out, running)) = output(doc, &v.runs.store, b.id) else { continue };
                    let selected = v.session.selected == Some(ElementHandle::Block(b.id));
                    if let (false, Some(f), Some(n)) = (*detached, frame, node)
                        && let Some((_, bx)) = code_box(doc, &v.session, *f, *n)
                    {
                        let q = spline(bx, r).map(|q| [(q[0] + o[0]) * z, (q[1] + o[1]) * z]);
                        splines.push((q, if running || selected { p.selection } else { p.border }, running));
                    }
                    let c = v.runs.cards.entry(b.id).or_insert_with(|| Card { scroll: Default::default(), rows: Vec::new(), follow: true, scrolled: false, content_h: None, zoom: z });
                    let cols = ((r[2] - 2.0 - 2.0 * PAD[0]) / adv).floor().max(1.0) as usize;
                    c.rows = card::rows(&out.items, cols);
                    let n = c.rows.len() + usize::from(out.dropped > 0);
                    c.content_h = Some(card::content_height(n));
                    if std::mem::take(&mut c.scrolled) {
                        let st = c.scroll.0.borrow();
                        let (off, max) = (st.base_handle.offset(), st.base_handle.max_offset());
                        c.follow = max.y <= px(0.0) || -off.y >= max.y - px(STICK_PX * z);
                    }
                    if c.zoom != z {
                        c.zoom = z;
                        if !c.follow {
                            let top = c.scroll.0.borrow().base_handle.logical_scroll_top().0;
                            c.scroll.scroll_to_item(top, gpui::ScrollStrategy::Top);
                        }
                    }
                    if c.follow && n > 0 {
                        c.scroll.scroll_to_bottom();
                    }
                    cards.push((b.id, *node, r, out, running, n, c.scroll.clone()));
                }
                BlockKind::Page(_) if gate => {
                    let Some(laid) = v.session.flow.laid_of(doc, b.id) else { continue };
                    for chip in &laid.chips {
                        let para = &laid.paras[chip.para];
                        if para.lang.as_deref().and_then(canonicalize).is_none() {
                            continue;
                        }
                        let bx = laid.code_box(chip);
                        let at = [r[0] + bx[0] + bx[2] - BUTTON_INSET - BUTTON, r[1] + bx[1] + BUTTON_INSET, BUTTON, BUTTON];
                        if seen(at) {
                            buttons.push((b.id, para.id, at));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let mut out = div().absolute().size_full();
    let mut any = false;
    if !splines.is_empty() {
        out = out.child(canvas(|_, _, _| (), move |_, (), window, _| splines.iter().for_each(|s| paint_spline(window, s, phase))).absolute().size_full());
        any = true;
    }
    let err = p.destructive_text;
    for (id, node, r, out_data, running, n, scroll) in cards {
        let (x, y, s) = ((r[0] + o[0]) * z, (r[1] + o[1]) * z, z);
        let status: SharedString = match (&out_data.result, running) {
            (_, true) => ui::t!(cx, canvas.codeOutput.running),
            (Some(res), _) if res.cancelled => ui::t!(cx, canvas.codeOutput.stopped),
            (Some(res), _) if res.error.is_some() => ui::t!(cx, canvas.codeOutput.failed),
            (Some(res), _) if res.exit_code != Some(0) => ui::t!(cx, canvas.codeOutput.exitCode, code = res.exit_code.map_or("null".into(), |c| c.to_string())),
            (Some(res), _) => ui::t!(cx, canvas.codeOutput.doneIn, duration = card::format_duration(res.duration_ms)),
            _ => SharedString::default(),
        };
        let dot = div().size(px(6.0 * s)).rounded_full().bg(p.primary).with_animation(SharedString::from(format!("code-pulse-{id}")), Animation::new(std::time::Duration::from_millis(1200)).repeat(), |d, t| d.opacity(1.0 - 0.7 * (1.0 - (2.0 * t - 1.0).abs())));
        let stop = (running && node.is_some()).then(|| {
            let node = node.expect("checked");
            let button = ui::named(div(), Role::Button, SharedString::from(format!("code-stop-{id}")), ui::t!(cx, canvas.codeOutput.stop))
                .size(px(18.0 * s))
                .rounded(px(5.0 * s))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.0 * s))
                .child("■");
            let (hover, fg) = (p.hover, p.fg);
            if select {
                button.occlude().cursor_pointer().hover_style(move |st| st.bg(hover).text_color(fg)).on_click(cx.listener(move |this, _, _, cx| {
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
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(out_data.language.name()))
            .child(ui::named(div(), Role::Label, SharedString::from(format!("code-status-{id}")), status.clone()).ml_auto().flex().items_center().gap(px(5.0 * s)).when(running, |d| d.child(dot)).child(status))
            .children(stop);
        let (fg, mono) = (p.fg, th.tokens.fonts.mono.clone());
        let body = div().flex_1().min_h_0().px(px(PAD[0] * s)).py(px(PAD[1] * s)).font_family(mono).text_size(px(FONT * s)).text_color(fg);
        let body = if n == 0 && !running {
            body.text_color(p.muted).child(ui::named(div(), Role::Label, SharedString::from(format!("code-empty-{id}")), ui::t!(cx, canvas.codeOutput.empty)).child(ui::t!(cx, canvas.codeOutput.empty)))
        } else {
            let list = uniform_list(
                SharedString::from(format!("code-rows-{id}")),
                n,
                cx.processor(move |this: &mut CanvasView, range: Range<usize>, _, cx| {
                    let (Some(c), Some((o, _))) = (this.runs.cards.get(&id), output(&this.doc, &this.runs.store, id)) else { return Vec::new() };
                    let d = usize::from(o.dropped > 0);
                    range
                        .map(|ix| {
                            let (text, color) = if ix < d {
                                (ui::t!(cx, canvas.codeOutput.droppedLines, count = o.dropped), err)
                            } else {
                                let Some(row) = c.rows.get(ix - d) else { return div().into_any_element() };
                                let item = &o.items[row.item];
                                let color = if matches!(item, RunItem::Line { stream: Stream::Stderr, .. }) { err } else { fg };
                                (SharedString::from(item_text(item)[row.start..row.end].to_owned()), color)
                            };
                            ui::named(div(), Role::Label, SharedString::from(format!("code-line-{id}-{ix}")), text.clone()).h(px(LINE_H * s)).flex_none().whitespace_nowrap().text_color(color).child(text).into_any_element()
                        })
                        .collect()
                }),
            )
            .track_scroll(&scroll)
            .size_full();
            // ponytail: output text is not selectable; needs a selectable-text element.
            body.when(select, |b| {
                b.occlude().on_scroll_wheel(cx.listener(move |this, e: &ScrollWheelEvent, _, cx| {
                    if e.modifiers.control {
                        this.scroll(e, cx);
                        cx.stop_propagation();
                    } else if let Some(c) = this.runs.cards.get_mut(&id) {
                        c.scrolled = true;
                    }
                }))
            })
            .child(list)
        };
        let shadow = BoxShadow::new(px(0.0), px(8.0 * s), gpui::hsla(0.0, 0.0, 0.0, if th.dark { 0.4 } else { 0.18 })).blur_radius(px(24.0 * s)).spread_radius(px(-8.0 * s));
        out = out.child(
            ui::named(div(), Role::Group, SharedString::from(format!("code-output-{id}")), ui::t!(cx, canvas.codeOutput.title))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(r[2] * s))
                .h(px(r[3] * s))
                .flex()
                .flex_col()
                .overflow_hidden()
                .bg(p.card)
                .border(px(s))
                .border_color(p.border_strong)
                .rounded(px(12.0 * s))
                .shadow(vec![shadow])
                .child(header)
                .child(body),
        );
        any = true;
    }
    for (frame, node, at) in buttons {
        let running = v.runs.running(node);
        let (x, y, s) = ((at[0] + o[0]) * z, (at[1] + o[1]) * z, z);
        let label = if running { ui::t!(cx, canvas.codeOutput.stop) } else { ui::t!(cx, canvas.codeOutput.run) };
        let (muted, primary) = (p.muted, p.primary);
        out = out.child(
            ui::named(div(), Role::Button, SharedString::from(format!("code-run-{node}")), label)
                .absolute()
                .left(px(x))
                .top(px(y))
                .size(px(BUTTON * s))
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
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_run(frame, node, cx))),
        );
        any = true;
    }
    any.then(|| out.into_any_element())
}
