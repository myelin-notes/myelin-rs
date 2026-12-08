use std::{cell::{Cell, RefCell}, rc::Rc};

use gpui::{App, Bounds, ColorExt as _, Context, CursorStyle, Div, Entity, Pixels, SharedString, Stateful, StyleRefinement, Window, canvas, div, prelude::*, px};
use ui::{Layout, Theme, color_picker::ColorPicker, icons};

use gpui::Hsla;

mod insert;
mod layers;
mod pen;

use super::CanvasView;
use crate::palette;
use crate::session::{AnchorUi, Handle, SELECT_PAD_PX, SelectMode, Tool};

const HANDLE_PX: f32 = 8.0;
const HANDLE_GRAB_PX: f32 = 20.0;
const OUTLINE_PX: f32 = 1.5;
pub(super) const PANEL_WIDTH: f32 = 208.0;
const RAIL_EDGE_PX: f32 = 16.0;
const STATUS_EDGE_PX: f32 = 14.0;
const BAR_MARGIN_PX: f32 = 12.0;
const BAR_GAP_PX: f32 = 12.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Popover {
    Insert,
    Layers,
    Pen,
    Select,
}

/// Screen rects of the HUD groups, so pen and touch samples that land on them don't draw.
#[derive(Clone, Default)]
pub(super) struct Rects(Rc<RefCell<Vec<Bounds<Pixels>>>>);

impl Rects {
    pub(super) fn begin_frame(&self) {
        self.0.borrow_mut().clear();
    }

    pub(super) fn hit(&self, p: [f32; 2]) -> bool {
        let at = gpui::point(px(p[0]), px(p[1]));
        self.0.borrow().iter().any(|b| b.contains(&at))
    }

    fn track<E: ParentElement>(&self, group: E) -> E {
        let rects = self.0.clone();
        group.child(canvas(move |bounds, _, _| rects.borrow_mut().push(bounds), |_, _, _, _| {}).absolute().size_full())
    }
}

fn cursor(h: Handle) -> CursorStyle {
    match h {
        Handle::TopLeft | Handle::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        Handle::TopRight | Handle::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
        Handle::Left | Handle::Right => CursorStyle::ResizeLeftRight,
        Handle::Top | Handle::Bottom => CursorStyle::ResizeUpDown,
    }
}

/// Root view: the canvas is cached so chrome animations repaint without re-running its render.
pub struct Editor {
    canvas: Entity<CanvasView>,
    chrome: Entity<Chrome>,
}

impl Editor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let canvas = cx.new(|cx| CanvasView::new(window, cx));
        let chrome = cx.new(|_| Chrome { canvas: canvas.clone(), popover: None, picker: None, picker_open: false, last_bar: Cell::new(None), bar_size: Rc::default() });
        Self { canvas, chrome }
    }

    pub fn canvas_renders(&self, cx: &App) -> u64 {
        self.canvas.read(cx).renders
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        Layout::update(window, cx);
        div().size_full().relative().child(self.canvas.clone().cached(StyleRefinement::default().size_full())).child(div().absolute().inset_0().child(self.chrome.clone()))
    }
}

/// Screen-fixed HUD; it reads the canvas, so it re-renders when the canvas notifies and not the other way round.
struct Chrome {
    canvas: Entity<CanvasView>,
    popover: Option<Popover>,
    picker: Option<Entity<ColorPicker>>,
    picker_open: bool,
    last_bar: Cell<Option<([f32; 4], Option<AnchorUi>)>>,
    bar_size: Rc<Cell<[f32; 2]>>,
}

impl Render for Chrome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (th, layout) = (Theme::get(cx), Layout::get(cx));
        let c = self.canvas.read(cx);
        c.hud.begin_frame();
        div()
            .size_full()
            .children(self.selection_bar(c, &th, layout, window, cx))
            .child(self.rail(c, &th, layout, window, cx))
            .child(self.status(c, &th, layout, window, cx))
            .children(self.color_modal(&th, layout, window, cx))
    }
}

impl CanvasView {
    pub(super) fn selection(&self, th: &Theme) -> Option<Div> {
        let sweep = self.sweep_overlay(th);
        let Some(r) = self.session.selected_rect(&self.doc).map(|(_, r)| r).or_else(|| self.session.group_rect(&self.doc)) else {
            return sweep.map(|s| div().absolute().size_full().child(s));
        };
        let (o, z) = (self.session.camera.offset, self.session.camera.zoom);
        let rect = [(r[0] + o[0]) * z, (r[1] + o[1]) * z, r[2] * z, r[3] * z];
        let p = &th.tokens.palette;
        let pad = SELECT_PAD_PX;
        let outline = div()
            .absolute()
            .left(px(rect[0] - pad))
            .top(px(rect[1] - pad))
            .w(px(rect[2] + 2.0 * pad))
            .h(px(rect[3] + 2.0 * pad))
            .rounded(px(6.))
            .border(px(OUTLINE_PX))
            .border_dashed()
            .border_color(p.selection);
        let handles = self.session.handles(&self.doc).iter().map(|&h| {
            let [x, y] = h.position(rect, pad);
            let grab = HANDLE_GRAB_PX;
            div().absolute().left(px(x - grab / 2.0)).top(px(y - grab / 2.0)).size(px(grab)).flex().items_center().justify_center().cursor(cursor(h)).child(
                div().size(px(HANDLE_PX)).rounded(px(2.)).bg(p.card).border(px(OUTLINE_PX)).border_color(p.selection),
            )
        });
        let points = self.session.point_handles(&self.doc).into_iter().map(|[x, y]| {
            let (x, y, grab) = ((x + o[0]) * z, (y + o[1]) * z, HANDLE_GRAB_PX);
            div().absolute().left(px(x - grab / 2.0)).top(px(y - grab / 2.0)).size(px(grab)).flex().items_center().justify_center().cursor(CursorStyle::PointingHand).child(
                div().size(px(HANDLE_PX)).rounded_full().bg(p.card).border(px(OUTLINE_PX)).border_color(p.selection),
            )
        });
        Some(div().absolute().size_full().children(sweep).child(outline).children(handles).children(points))
    }

    /// The marquee or lasso being dragged out.
    fn sweep_overlay(&self, th: &Theme) -> Option<gpui::AnyElement> {
        let (mode, path) = self.session.sweep()?;
        let (o, z) = (self.session.camera.offset, self.session.camera.zoom);
        let pts: Vec<[f32; 2]> = path.iter().map(|p| [(p[0] + o[0]) * z, (p[1] + o[1]) * z]).collect();
        let sel = th.tokens.palette.selection;
        if mode == SelectMode::Rect {
            let [a, b] = [pts[0], *pts.last()?];
            let rect = div().absolute().left(px(a[0].min(b[0]))).top(px(a[1].min(b[1]))).w(px((a[0] - b[0]).abs())).h(px((a[1] - b[1]).abs()));
            return Some(rect.rounded(px(3.)).bg(sel.opacity(0.08)).border(px(1.)).border_dashed().border_color(sel).into_any_element());
        }
        if pts.len() < 2 {
            return None;
        }
        let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            let at = |p: [f32; 2]| gpui::point(bounds.origin.x + px(p[0]), bounds.origin.y + px(p[1]));
            let build = |mut b: gpui::PathBuilder| {
                b.move_to(at(pts[0]));
                pts[1..].iter().for_each(|p| b.line_to(at(*p)));
                b.close();
                b.build().ok()
            };
            if let Some(fill) = build(gpui::PathBuilder::fill()) {
                window.paint_path(fill, sel.opacity(0.08));
            }
            if let Some(line) = build(gpui::PathBuilder::stroke(px(1.)).dash_array(&[px(6.), px(4.)])) {
                window.paint_path(line, sel);
            }
        };
        Some(canvas(|_, _, _| (), paint).absolute().size_full().into_any_element())
    }
}

impl Chrome {
    /// A handler that runs on the canvas and then notifies it.
    fn act<E>(&self, f: impl Fn(&mut CanvasView, &mut Window, &mut Context<CanvasView>) + 'static) -> impl Fn(&E, &mut Window, &mut App) + 'static {
        let canvas = self.canvas.clone();
        move |_, window, cx| {
            canvas.update(cx, |this, cx| {
                f(this, window, cx);
                cx.notify();
            })
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn bar_button(&self, th: &Theme, layout: Layout, id: &'static str, label: SharedString, glyph: &'static str, on: bool, disabled: bool, tint: Option<Hsla>, act: fn(&mut CanvasView)) -> Stateful<Div> {
        let b = ui::bar_button(id, label.clone(), glyph, on, disabled, tint, th, layout).tooltip(ui::tip(label, None));
        if disabled {
            return b;
        }
        b.on_click(self.act(move |this, _, _| act(this)))
    }

    fn selection_bar(&self, c: &CanvasView, th: &Theme, layout: Layout, window: &mut Window, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let shown = c.session.toolbar_rect(&c.doc).map(|r| {
            let (o, z, pad) = (c.session.camera.offset, c.session.camera.zoom, SELECT_PAD_PX);
            ([(r[0] + o[0]) * z - pad, (r[1] + o[1]) * z - pad, r[2] * z + 2.0 * pad, r[3] * z + 2.0 * pad], c.session.anchor_ui(&c.doc))
        });
        if shown.is_some() {
            self.last_bar.set(shown);
        }
        // The last shown bar is kept so it has something to draw while it fades out.
        let (target, anchor) = self.last_bar.get()?;
        let (v, insets) = (window.viewport_size(), c.insets.effective());
        let area = [insets.left.as_f32(), insets.top.as_f32(), (v.width - insets.left - insets.right).as_f32(), (v.height - insets.top - insets.bottom).as_f32()];
        ui::presence("selection-bar", shown.is_some(), th, window, cx, |phase| {
            let live = phase.live;
            let anchor = anchor.map(|ui| {
                let (label, glyph) = if ui.anchored { (ui::t!(cx, canvas.selectionToolbar.unanchor), icons::UNLINK) } else { (ui::t!(cx, canvas.selectionToolbar.anchor), icons::ANCHOR) };
                [
                    self.bar_button(th, layout, "anchor", label, glyph, ui.anchored, !live || (!ui.anchored && !ui.can_anchor), None, |t| t.session.toggle_anchor(&mut t.doc)),
                    self.bar_button(th, layout, "anchor-space", ui::t!(cx, canvas.selectionToolbar.makeSpace), icons::ROWS, ui.makes_space, !live || !ui.anchored, None, |t| t.session.toggle_space(&mut t.doc)),
                ]
            });
            let fill = c.session.fill_ui(&c.doc).map(|on| self.bar_button(th, layout, "fill", ui::t!(cx, canvas.selectionToolbar.fillShape), icons::FILL, on, !live, None, |t| t.session.toggle_fill(&mut t.doc)));
            let delete = self.bar_button(th, layout, "delete", ui::t!(cx, canvas.selectionToolbar.delete), icons::TRASH, false, !live, Some(th.tokens.palette.destructive_text), |t| t.session.delete_selected(&mut t.doc));
            let measured = self.bar_size.clone();
            // Placement needs the bar's size, which is only known after layout: re-place on the next frame whenever it changes.
            let measure = canvas(
                move |b, window, _| {
                    let size = [b.size.width.as_f32(), b.size.height.as_f32()];
                    if measured.replace(size) != size {
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            );
            let bar = ui::bar(th, false)
                .relative()
                .when_some(anchor, |b, a| b.children(a).child(ui::divider(th, false).mx(px(3.))))
                .when_some(fill, |b, f| b.child(f).child(ui::divider(th, false).mx(px(3.))))
                .child(delete)
                .child(measure.absolute().size_full());
            let size = self.bar_size.get();
            let [x, y] = ui::place_beside(target, area, size, BAR_MARGIN_PX, BAR_GAP_PX);
            phase.pop(div().absolute().left(px(x)).top(px(y))).when(size == [0.0; 2], |d| d.opacity(0.0)).child(c.hud.track(bar)).into_any_element()
        })
    }

    fn tool_button(&self, c: &CanvasView, th: &Theme, layout: Layout, tool: Tool, glyph: &'static str, label: SharedString, cx: &Context<Self>) -> Stateful<Div> {
        let selected = c.session.tool == tool;
        let p = &th.tokens.palette;
        let dot = (tool == Tool::Pen).then(|| {
            let color = pen::srgb(c.session.palette.rgb(u32::from(c.session.pen.color), palette::ink(th)));
            div().absolute().bottom(px(4.)).left_0().right_0().flex().justify_center().child(div().w(px(12.)).h(px(2.)).rounded_full().bg(color))
        });
        let options = match tool {
            Tool::Pen => Some(Popover::Pen),
            Tool::Select => Some(Popover::Select),
            _ => None,
        };
        let more = options.map(|_| div().absolute().right(px(5.)).bottom(px(5.)).child(ui::icon(icons::CORNER, px(6.), if selected { p.on_deep.opacity(0.85) } else { p.fg_soft.opacity(0.4) })));
        ui::tool_button(("tool", tool as usize), label.clone(), glyph, selected, th, layout)
            .children(dot)
            .children(more)
            .tooltip(ui::tip(label, None))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(p) = options.filter(|_| this.canvas.read(cx).session.tool == tool) {
                    return this.toggle_popover(p, cx);
                }
                this.popover = None;
                this.canvas.update(cx, |c, cx| {
                    c.session.set_tool(tool);
                    cx.notify();
                });
                cx.notify();
            }))
    }

    fn select_panel(&self, c: &CanvasView, th: &Theme, cx: &Context<Self>) -> Div {
        const MODES: [SelectMode; 2] = [SelectMode::Rect, SelectMode::Lasso];
        let items = [("select-rect", Some(icons::MARQUEE), ui::t!(cx, canvas.toolOptions.rectangle)), ("select-lasso", Some(icons::LASSO), ui::t!(cx, canvas.toolOptions.lasso))];
        let me = self.canvas.clone();
        let modes = ui::controls::segmented(th, &items, c.session.select_mode as usize, move |i, _, cx| {
            me.update(cx, |this, cx| {
                this.session.select_mode = MODES[i];
                cx.notify();
            })
        });
        ui::controls::panel(th).child(ui::controls::panel_section(th, ui::t!(cx, canvas.toolOptions.mode), modes))
    }

    fn toggle_popover(&mut self, p: Popover, cx: &mut Context<Self>) {
        self.popover = if self.popover == Some(p) { None } else { Some(p) };
        cx.notify();
    }

    /// The tool rail with its popovers: a column on the left, a row along the bottom on phones.
    fn rail(&self, c: &CanvasView, th: &Theme, layout: Layout, window: &mut Window, cx: &Context<Self>) -> Div {
        let vertical = !layout.phone();
        let insert = ui::tool_button("insert", ui::t!(cx, canvas.toolbar.insert), icons::PLUS, self.popover == Some(Popover::Insert), th, layout)
            .tooltip(ui::tip(ui::t!(cx, canvas.toolbar.insert), None))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_popover(Popover::Insert, cx)));
        let layers = ui::tool_button("layers-toggle", ui::t!(cx, canvas.layers.title), icons::LAYERS, self.popover == Some(Popover::Layers), th, layout)
            .tooltip(ui::tip(ui::t!(cx, canvas.layers.title), None))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_popover(Popover::Layers, cx)));
        let bar = ui::bar(th, vertical)
            .child(insert)
            .child(ui::divider(th, vertical))
            .child(self.tool_button(c, th, layout, Tool::Select, icons::POINTER, ui::t!(cx, canvas.tools.select), cx))
            .child(self.tool_button(c, th, layout, Tool::Pen, icons::PEN, ui::t!(cx, canvas.tools.pen), cx))
            .child(self.tool_button(c, th, layout, Tool::Text, icons::TEXT, ui::t!(cx, canvas.tools.text), cx))
            .child(self.tool_button(c, th, layout, Tool::Latex, icons::SIGMA, ui::t!(cx, canvas.insert.latex.label), cx))
            .child(self.tool_button(c, th, layout, Tool::Page, icons::PAGE, ui::t!(cx, canvas.tools.page), cx))
            .child(ui::divider(th, vertical))
            .child(layers);
        let panel = self.popover.map(|p| {
            let panel = match p {
                Popover::Insert => self.insert_menu(th, cx),
                Popover::Layers => self.layers_panel(c, th, layout, cx),
                Popover::Pen => div().child(self.pen_panel(c, th, layout, window, cx)),
                Popover::Select => self.select_panel(c, th, cx),
            };
            let (key, kind) = match p {
                Popover::Insert => ("popover-insert", ui::EnterAnimation::Pop),
                Popover::Layers => ("popover-layers", ui::EnterAnimation::Pop),
                Popover::Pen => ("popover-pen", ui::EnterAnimation::Slide(-8.)),
                Popover::Select => ("popover-select", ui::EnterAnimation::Pop),
            };
            let anchor = ui::enter(div().absolute(), key, kind, th, window, cx).child(c.hud.track(panel));
            if vertical { anchor.top_0().left_full().ml(px(12.)) } else { anchor.bottom_full().left_0().mb(px(12.)) }
        });
        let rail = ui::enter(div().relative(), "rail", ui::EnterAnimation::Fade, th, window, cx).child(c.hud.track(bar)).children(panel);
        let insets = c.insets.effective();
        if vertical {
            div().absolute().top(insets.top).bottom(insets.bottom).left(px(RAIL_EDGE_PX)).flex().items_center().child(rail)
        } else {
            div().absolute().left_0().right_0().bottom(insets.bottom + px(12.)).flex().justify_center().child(rail)
        }
    }

    fn status(&self, c: &CanvasView, th: &Theme, layout: Layout, window: &Window, cx: &Context<Self>) -> Div {
        let locked = c.session.zoom_locked;
        let zoom = th.text(div().min_w(px(50.)).h(px(28.)).flex().items_center().justify_center().px(px(4.)), &th.recipes.text.mono).text_size(px(11.5)).text_color(th.tokens.palette.fg_soft).child(format!("{:.0}%", c.session.camera.zoom * 100.0));
        let pill = ui::bar(th, false)
            .child(
                ui::mini_button("fit", ui::t!(cx, canvas.statusBar.fitContent), icons::CROSSHAIR, false, th, layout).tooltip(ui::tip(ui::t!(cx, canvas.statusBar.fitContent), None)).on_click(self.act(|this, window, _| {
                    let v = window.viewport_size();
                    this.session.fit_content(&this.doc, [v.width.as_f32(), v.height.as_f32()]);
                })),
            )
            .child(
                ui::mini_button("zoom-lock", if locked { ui::t!(cx, canvas.statusBar.unlockZoom) } else { ui::t!(cx, canvas.statusBar.lockZoom) }, if locked { icons::LOCK } else { icons::UNLOCK }, locked, th, layout)
                    .tooltip(ui::tip(if locked { ui::t!(cx, canvas.statusBar.unlockZoom) } else { ui::t!(cx, canvas.statusBar.lockZoom) }, None))
                    .on_click(self.act(|this, _, _| this.session.toggle_zoom_lock())),
            )
            .child(zoom.when(locked, |d| d.opacity(0.6)));
        let dev = cfg!(debug_assertions).then(|| {
            let mono = th.text(div(), &th.recipes.text.mono).text_size(th.tokens.text.caption);
            ui::float(th).px_3().py_2().max_w(px((window.viewport_size().width.as_f32() - 2.0 * STATUS_EDGE_PX).max(120.0))).child(mono.child(c.stats_text()))
        });
        // On phones the bottom edge is the rail's, so the status moves to the top corner.
        let col = div().flex().flex_col().items_end().gap_2().children(dev).child(c.hud.track(pill));
        let insets = c.insets.effective();
        let at = div().absolute().right(px(STATUS_EDGE_PX));
        if layout.phone() { at.top(insets.top + px(14.)).child(col) } else { at.bottom(insets.bottom + px(14.)).child(col) }
    }
}
