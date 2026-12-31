use crate::blocks::{image::ImageFetcher, text::controls::TextDefaults};
use gpui_elements::editable_text::{EditableTextState, StringStorage};
use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, ClickEvent, ColorExt as _, Context, CursorStyle, Div, ElementId, Entity,
    Focusable as _, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, SharedString, Stateful,
    StyleRefinement, Window, anchored, canvas, div, point, prelude::*, px,
};
use ui::{Layout, Theme, color_picker::ColorPicker, controls::Lead, icons};

use gpui::Hsla;

mod embed;
mod eraser;
mod flag;
mod insert;
mod layers;
mod pen;
mod style;
mod transform;

pub use style::CanvasStyleEditor;

use super::{Area, CanvasEvent, CanvasView, NoteView};
use crate::blocks::page::PageRenderer;
use crate::canvas_style::{self, CanvasAppearance, DeviceCanvasStyle};
use crate::keybinds::{Action, Keybinds};
use crate::ruler::{self, Part, Ruler};
use crate::session::{AnchorUi, SELECT_PAD_PX, SelectMode, Tool};
use crate::{
    palette::{self, Palette, Swatches},
    session::THICKNESS,
};
use myelin_core::{block::BlockId, camera::Rect, doc::FIRST_CUSTOM};

const HANDLE_PX: f32 = 8.0;
const HANDLE_GRAB_PX: f32 = 20.0;
const OUTLINE_PX: f32 = 1.5;
const KNOB_CLEAR_PX: f32 = 28.0;
pub(super) const PANEL_WIDTH: f32 = 208.0;
const RAIL_EDGE_PX: f32 = 16.0;
// The shell's bar over the canvas, at its tallest.
const TOP_BAR_PX: f32 = 40.0;
const STATUS_EDGE_PX: f32 = 14.0;
const BAR_MARGIN_PX: f32 = 12.0;
const BAR_GAP_PX: f32 = 12.0;
// Height the ink colour menu needs to open above the bar.
const INK_MENU_ROOM_PX: f32 = 160.0;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Popover {
    /// The insert menu, and where on screen a double click on empty canvas opened it.
    Insert(Option<[f32; 2]>),
    Layers,
    Pen,
    Highlighter,
    Eraser,
    Select,
    Flag,
    Flags,
    Style,
    /// The web address composer, which like Tauri's stays open while the canvas is used.
    Embed(Option<[f32; 2]>),
}

const PANEL: &str = "popover-panel";
const INK_PANEL: &str = "ink-menu-panel";

impl Popover {
    /// The button that opens it; `None` when the canvas does.
    fn trigger(self) -> Option<ElementId> {
        Some(match self {
            Popover::Insert(Some(_)) => return None,
            Popover::Insert(None) | Popover::Embed(_) => "insert".into(),
            Popover::Layers => "layers-toggle".into(),
            Popover::Pen => ("tool", Tool::Pen as usize).into(),
            Popover::Highlighter => ("tool", Tool::Highlighter as usize).into(),
            Popover::Eraser => ("tool", Tool::Eraser as usize).into(),
            Popover::Select => ("tool", Tool::Select as usize).into(),
            Popover::Flag => ("tool", Tool::Flag as usize).into(),
            Popover::Flags => "flags-chip".into(),
            Popover::Style => style::TRIGGER.into(),
        })
    }
}

fn is_plain(e: &KeyDownEvent, key: &str) -> bool {
    e.keystroke.key == key && !e.keystroke.modifiers.modified()
}

/// Moves focus into a panel that has no first choice of its own: onto the panel, then on to its first tab stop once it has drawn.
fn focus_into(id: &'static str, window: &mut Window, cx: &mut App) {
    ui::focus(&id.into(), window, cx);
    window.on_next_frame(|window, cx| window.focus_next(cx));
}

pub(super) fn ruler_cursor(r: &Ruler, part: Part) -> CursorStyle {
    match part {
        Part::Body => CursorStyle::ClosedHand,
        Part::Rotate => CursorStyle::OpenHand,
        Part::Start | Part::End => {
            match ((r.angle / std::f32::consts::FRAC_PI_4).round() as i32).rem_euclid(4) {
                0 => CursorStyle::ResizeLeftRight,
                1 => CursorStyle::ResizeUpLeftDownRight,
                2 => CursorStyle::ResizeUpDown,
                _ => CursorStyle::ResizeUpRightDownLeft,
            }
        }
    }
}

/// The dashed box between two corners, in screen px.
fn dashed_rect(a: [f32; 2], b: [f32; 2], color: Hsla) -> Div {
    div()
        .absolute()
        .left(px(a[0].min(b[0])))
        .top(px(a[1].min(b[1])))
        .w(px((a[0] - b[0]).abs()))
        .h(px((a[1] - b[1]).abs()))
        .bg(color.opacity(0.08))
        .border(px(1.))
        .border_dashed()
        .border_color(color)
}

/// Root view: the canvas is cached so chrome animations repaint without re-running its render.
pub struct Editor {
    canvas: Entity<CanvasView>,
    chrome: Entity<Chrome>,
    /// The area as of the last render, which the cached canvas was drawn for.
    drawn_area: Option<Area>,
    _pressed: gpui::Subscription,
}

/// A press on the canvas, including pen and finger contacts that gpui never sees.
pub struct Pressed;

impl gpui::EventEmitter<Pressed> for Editor {}

/// A box over what shows, for things pinned to its edges.
fn over(shown: Rect) -> Div {
    let [w, h] = shown.size();
    div()
        .absolute()
        .left(px(shown.min[0]))
        .top(px(shown.min[1]))
        .w(px(w))
        .h(px(h))
}

fn presses(canvas: &Entity<CanvasView>, cx: &mut Context<Editor>) -> gpui::Subscription {
    cx.subscribe(canvas, |_, _, event, cx| {
        if matches!(event, CanvasEvent::Pressed) {
            cx.emit(Pressed);
        }
    })
}

fn chrome(
    canvas: &Entity<CanvasView>,
    window: &Window,
    cx: &mut Context<Editor>,
) -> Entity<Chrome> {
    let style = cx.new(|cx| CanvasStyleEditor::canvas(canvas.clone(), cx));
    let canvas = canvas.clone();
    cx.new(|cx| {
        cx.subscribe(&canvas, Chrome::on_canvas).detach();
        Chrome {
            flag: flag::State::new(&canvas, window, cx),
            style,
            style_trigger: Rc::default(),
            canvas,
            popover: None,
            picker: None,
            picker_open: false,
            picker_target: None,
            latex_edit: None,
            embed: None,
            ink_menu: Cell::new(false),
            last_bar: Cell::new(None),
            bar_size: Rc::default(),
        }
    })
}

impl Editor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let canvas = cx.new(|cx| CanvasView::new(window, cx));
        canvas.update(cx, |c, cx| {
            window.focus(&c.focus, cx);
            c.take_input(cx);
        });
        Self {
            chrome: chrome(&canvas, window, cx),
            _pressed: presses(&canvas, cx),
            canvas,
            drawn_area: None,
        }
    }

    /// The part of the window this editor has, for the parent to call as it renders.
    pub fn set_area(&mut self, area: Area, cx: &mut App) {
        self.canvas.update(cx, |c, cx| {
            c.resume_input(cx);
            c.set_area(Some(area));
        });
    }

    /// For a parent that isn't rendering this editor: it stops hearing pen and touch.
    pub fn hide(&mut self, cx: &mut App) {
        self.canvas
            .update(cx, |c, cx| c.drop_input(cx.entity_id().as_u64()));
    }

    /// Carries over another pane's pen, style and selection preferences; the tool stays.
    pub fn take_preferences(&self, from: &Editor, cx: &mut App) {
        from.canvas.clone().update(cx, |from, cx| {
            self.canvas.update(cx, |to, cx| {
                to.session.take_preferences(&from.session);
                cx.notify();
            })
        });
    }

    /// The canvas on screen.
    pub fn view(&self) -> NoteView {
        NoteView(self.canvas.clone())
    }

    /// A canvas for `doc`, or a blank scratch one, to hand to `show`.
    pub fn new_view(
        &self,
        doc: Option<myelin_core::doc::Document>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> NoteView {
        NoteView(cx.new(|cx| {
            let mut view = CanvasView::new(window, cx);
            if let Some(doc) = doc {
                view.doc = doc;
            }
            view
        }))
    }

    /// Puts `view` on screen with the current tool choices, and returns the one it replaces.
    pub fn show(
        &mut self,
        view: NoteView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> NoteView {
        let previous = std::mem::replace(&mut self.canvas, view.0.clone());
        let owner = previous.entity_id().as_u64();
        previous.update(cx, |from, cx| {
            view.0
                .update(cx, |to, cx| to.adopt(from, window, owner, cx))
        });
        self.chrome = chrome(&self.canvas, window, cx);
        self._pressed = presses(&self.canvas, cx);
        cx.notify();
        NoteView(previous)
    }

    pub fn set_pen_barrel_immediate(&self, on: bool, cx: &mut App) {
        self.canvas
            .update(cx, |c, _| c.session.pen_barrel_immediate = on);
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let focus = self.canvas.read(cx).focus.clone();
        window.focus(&focus, cx);
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.canvas.read(cx).focus.is_focused(window)
    }

    pub fn pen_barrel_immediate(&self, cx: &App) -> bool {
        self.canvas.read(cx).session.pen_barrel_immediate
    }

    /// Whether a pen or finger contact starting at `p` goes to gpui rather than the canvas, as the platform routes it.
    pub fn on_hud(&self, window: &Window, cx: &App, p: [f32; 2]) -> bool {
        let capture = self.canvas.read(cx).capture.get();
        !capture.is_some_and(|id| {
            window
                .hovered_hitboxes(gpui::point(px(p[0]), px(p[1])))
                .contains(&id)
        })
    }

    /// The canvas style as resolved over the device and theme defaults.
    pub fn canvas_appearance(&self, cx: &App) -> CanvasAppearance {
        let c = self.canvas.read(cx);
        canvas_style::appearance(
            &c.doc.canvas_style(),
            &c.doc.blobs,
            &DeviceCanvasStyle::get(cx),
        )
    }

    pub fn canvas_renders(&self, cx: &App) -> u64 {
        self.canvas.read(cx).renders
    }

    /// Shows page frame and page text controls in a window without a GPU, for tests.
    pub fn use_headless_page_ui(&self, window: &Window, cx: &mut App) {
        let page = PageRenderer::with_text(window.text_system().clone(), true);
        self.canvas.update(cx, |c, cx| {
            c.headless_page = Some(page);
            cx.notify();
        });
    }

    /// The input open over a text box or formula, for tests that drive composition.
    pub fn text_input(&self, cx: &App) -> Option<Entity<EditableTextState>> {
        self.canvas.read(cx).edit.input()
    }

    /// Replaces the saved swatches with the repository's `colors` setting.
    pub fn set_swatches(&self, colors: serde_json::Value, cx: &mut App) {
        let swatches = Swatches(colors);
        self.canvas.update(cx, |c, cx| {
            if c.session.swatches != swatches {
                c.session.swatches = swatches;
                cx.notify();
            }
        });
    }

    /// Replaces the text tool's options with the stored preference.
    pub fn set_text_style(&self, stored: &serde_json::Value, cx: &mut App) {
        self.canvas.update(cx, |c, cx| {
            c.session.text_style = TextDefaults::from_json(stored);
            cx.notify();
        });
    }

    /// Runs `f` on the canvas's document and session, for tests to set a scene up.
    pub fn edit_canvas<R>(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut myelin_core::doc::Document, &mut crate::session::Session) -> R,
    ) -> R {
        self.canvas.update(cx, |c, cx| {
            cx.notify();
            f(&mut c.doc, &mut c.session)
        })
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        Layout::update(window, cx);
        let area = self.canvas.read(cx).area;
        let canvas = self.canvas.clone();
        // A cached canvas would keep drawing for the old area.
        let canvas = if std::mem::replace(&mut self.drawn_area, area) == area {
            canvas
                .cached(StyleRefinement::default().size_full())
                .into_any_element()
        } else {
            canvas.into_any_element()
        };
        div()
            .size_full()
            .relative()
            .child(canvas)
            .child(div().absolute().inset_0().child(self.chrome.clone()))
    }
}

/// The selection rect, then the anchor, fill and ink colour controls it shows.
type BarState = (
    [f32; 4],
    Option<AnchorUi>,
    Option<bool>,
    Option<u8>,
    [bool; 2],
);

/// Text being typed in the selection bar for one block, committed once the field loses focus.
struct BlockField {
    id: BlockId,
    state: Entity<EditableTextState>,
    was_focused: bool,
}

impl BlockField {
    fn open(id: BlockId, text: &str, window: &mut Window, cx: &mut App) -> Self {
        let state = cx.new(|cx| EditableTextState::new(StringStorage::from(text), cx));
        window.focus(&state.read(cx).focus_handle(cx), cx);
        Self {
            id,
            state,
            was_focused: false,
        }
    }

    /// Whether the field has lost focus or its block is gone.
    fn settled(&mut self, c: &CanvasView, window: &Window, cx: &App) -> bool {
        let focused = self.state.read(cx).focus_handle(cx).is_focused(window);
        self.was_focused |= focused;
        !focused && (self.was_focused || c.doc.find_block(self.id).is_none())
    }
}

/// Screen-fixed HUD; it reads the canvas, so it re-renders when the canvas notifies and not the other way round.
struct Chrome {
    canvas: Entity<CanvasView>,
    style: Entity<CanvasStyleEditor>,
    style_trigger: Rc<Cell<Bounds<Pixels>>>,
    popover: Option<Popover>,
    picker: Option<Entity<ColorPicker>>,
    picker_open: bool,
    picker_target: Option<pen::ColorTarget>,
    flag: flag::State,
    /// The formula whose font size is being typed.
    latex_edit: Option<BlockField>,
    embed: Option<embed::State>,
    ink_menu: Cell<bool>,
    last_bar: Cell<Option<BarState>>,
    bar_size: Rc<Cell<[f32; 2]>>,
}

impl Render for Chrome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (th, layout) = (Theme::get(cx), Layout::get(cx));
        self.settle_rename(window, cx);
        self.settle_latex(window, cx);
        self.settle_embed(cx);
        self.settle_types(cx);
        self.settle_style(cx);
        let c = self.canvas.read(cx);
        // On phones the press that closes a popover is swallowed rather than drawing.
        let scrim = (layout.phone()
            && self
                .popover
                .is_some_and(|p| !matches!(p, Popover::Embed(_))))
        .then(|| {
            div().absolute().size_full().occlude().on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.close_popover(window, cx)
                }),
            )
        });
        let shown = c.area(window).shown;
        let pinned = over(shown)
            .child(self.rail(c, &th, layout, window, cx))
            .child(self.status(c, &th, layout, window, cx))
            .children(self.flags_chip(c, &th, layout, window, cx));
        let color = self.color_modal(&th, layout, window, cx);
        let removal =
            crate::blocks::flag::removal_modal(&self.flag.types, &th, layout, window, cx);
        let modals = (color.is_some() || removal.is_some())
            .then(|| over(shown).children(color).children(removal));
        div()
            .size_full()
            .children(scrim)
            .children(self.selection_bar(c, &th, layout, window, cx))
            .child(pinned)
            .children(self.insert_here(c, &th, window, cx))
            .children(modals)
    }
}

impl Chrome {
    fn on_canvas(
        &mut self,
        _: Entity<CanvasView>,
        event: &CanvasEvent,
        cx: &mut Context<Self>,
    ) {
        match *event {
            CanvasEvent::Pressed | CanvasEvent::Dismiss
                if matches!(self.popover, Some(Popover::Embed(_))) =>
            {
                return;
            }
            CanvasEvent::Pressed | CanvasEvent::Dismiss => self.popover = None,
            CanvasEvent::Embed if !cx.has_global::<ImageFetcher>() => return,
            CanvasEvent::Embed => self.popover = Some(Popover::Embed(None)),
            CanvasEvent::Insert(at) => self.popover = Some(Popover::Insert(Some(at))),
        }
        cx.notify();
    }
}

impl CanvasView {
    pub(super) fn selection(&self, th: &Theme, cx: &App) -> Option<Div> {
        let sweep = self.sweep_overlay(th);
        let Some(outline) = self.session.outline(&self.doc) else {
            return sweep.map(|s| div().absolute().size_full().child(s));
        };
        Some(
            div()
                .absolute()
                .size_full()
                .children(sweep)
                .children(transform::selection(self, outline, th, cx)),
        )
    }

    pub(super) fn eraser_overlay(&self, th: &Theme) -> Option<Div> {
        let (at, radius) = self.session.eraser_cursor()?;
        let sel = th.tokens.palette.selection;
        let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            let ring = || {
                (0..48)
                    .map(|i| i as f32 / 48.0 * std::f32::consts::TAU)
                    .map(|a| {
                        gpui::point(
                            bounds.origin.x + px(at[0] + radius * a.cos()),
                            bounds.origin.y + px(at[1] + radius * a.sin()),
                        )
                    })
            };
            for (mut b, color) in [
                (gpui::PathBuilder::fill(), sel.opacity(0.15)),
                (gpui::PathBuilder::stroke(px(1.)), sel.opacity(0.5)),
            ] {
                for (i, p) in ring().enumerate() {
                    if i == 0 { b.move_to(p) } else { b.line_to(p) }
                }
                b.close();
                if let Ok(path) = b.build() {
                    window.paint_path(path, color);
                }
            }
        };
        Some(
            div()
                .absolute()
                .size_full()
                .child(canvas(|_, _, _| (), paint).absolute().size_full()),
        )
    }

    pub(super) fn ruler_overlay(&self, th: &Theme) -> Option<Div> {
        const MIN_TICK_GAP_PX: f32 = 4.0;
        const MIN_LABEL_GAP_PX: f32 = 28.0;
        let r = self.session.ruler;
        if !r.visible {
            return None;
        }
        let (o, z) = (self.session.camera.offset, self.session.camera.zoom);
        let screen = move |local: [f32; 2]| {
            let w = r.to_world(local);
            [(w[0] + o[0]) * z, (w[1] + o[1]) * z]
        };
        let (half, hw, w) = (r.length / 2.0, ruler::WIDTH / 2.0, ruler::WIDTH);
        let p = &th.tokens.palette;
        let (surface, border, muted) = (p.card, p.border_strong, p.fg_soft);

        let mut lines: Vec<[[f32; 2]; 2]> = Vec::new();
        let mm_px = ruler::PX_PER_MM * z;
        let step = if mm_px >= MIN_TICK_GAP_PX {
            1
        } else if mm_px * 5.0 >= MIN_TICK_GAP_PX {
            5
        } else {
            10
        };
        let mut mm = 0;
        while mm as f32 * ruler::PX_PER_MM <= r.length {
            let x = -half + mm as f32 * ruler::PX_PER_MM;
            let tick = w * if mm % 10 == 0 {
                0.25
            } else if mm % 5 == 0 {
                0.16
            } else {
                0.1
            };
            lines.push([screen([x, -hw]), screen([x, -hw + tick])]);
            lines.push([screen([x, hw]), screen([x, hw - tick])]);
            mm += step;
        }
        // End grips, in the band between the two tick rows.
        let grip = (3.0 / z).min(r.length / 40.0);
        for end in [-1.0, 1.0] {
            for inset in [grip, grip * 2.0] {
                let x = end * (half - inset);
                lines.push([screen([x, -hw * 0.3]), screen([x, hw * 0.3])]);
            }
        }
        let body = [[-half, -hw], [half, -hw], [half, hw], [-half, hw]].map(screen);
        let (knob_c, knob_r) = (screen([r.knob_x(), 0.0]), r.knob_radius(z) * z);
        let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            let at = |p: [f32; 2]| {
                gpui::point(bounds.origin.x + px(p[0]), bounds.origin.y + px(p[1]))
            };
            let poly = |mut b: gpui::PathBuilder, pts: &[[f32; 2]]| {
                b.move_to(at(pts[0]));
                pts[1..].iter().for_each(|p| b.line_to(at(*p)));
                b.close();
                b.build().ok()
            };
            let circle = |c: [f32; 2], r: f32| {
                (0..32)
                    .map(|i| (i as f32 / 32.0) * std::f32::consts::TAU)
                    .map(|a| [c[0] + r * a.cos(), c[1] + r * a.sin()])
                    .collect::<Vec<_>>()
            };
            let paint = |window: &mut Window, path: Option<gpui::Path<Pixels>>, color: Hsla| {
                if let Some(path) = path {
                    window.paint_path(path, color);
                }
            };
            paint(
                window,
                poly(gpui::PathBuilder::fill(), &body),
                surface.opacity(0.85),
            );
            paint(
                window,
                poly(gpui::PathBuilder::stroke(px(1.)), &body),
                border,
            );
            let mut ticks = gpui::PathBuilder::stroke(px(1.));
            for [a, b] in &lines {
                ticks.move_to(at(*a));
                ticks.line_to(at(*b));
            }
            paint(window, ticks.build().ok(), muted);
            let knob = circle(knob_c, knob_r);
            paint(window, poly(gpui::PathBuilder::fill(), &knob), surface);
            paint(
                window,
                poly(gpui::PathBuilder::stroke(px(1.)), &knob),
                muted,
            );
            paint(
                window,
                poly(gpui::PathBuilder::fill(), &circle(knob_c, knob_r * 0.3)),
                muted,
            );
        };

        // ponytail: labels stay upright instead of turning with the ruler; paint rotated glyphs if that reads badly at steep angles.
        let label = |at: [f32; 2], size: f32, text: String| {
            div()
                .absolute()
                .left(px(at[0] - 24.0))
                .top(px(at[1] - size * 0.7))
                .w(px(48.))
                .flex()
                .justify_center()
                .text_size(px(size))
                .line_height(px(size * 1.4))
                .text_color(muted)
                .child(text)
        };
        let cm_px = ruler::PX_PER_CM * z;
        let step = if cm_px >= MIN_LABEL_GAP_PX {
            1
        } else if cm_px * 5.0 >= MIN_LABEL_GAP_PX {
            5
        } else {
            10
        };
        let size = (11.0f32).min(w * 0.2 * z);
        let labels = (0..)
            .step_by(step)
            .take_while(|cm| *cm as f32 * ruler::PX_PER_CM <= r.length)
            .map(|cm| {
                label(
                    screen([
                        -half + cm as f32 * ruler::PX_PER_CM,
                        -hw + w * 0.28 + size * 0.5 / z,
                    ]),
                    size,
                    cm.to_string(),
                )
            });
        let degrees = label(
            screen([0.0, hw * 0.35]),
            (12.0f32).min(w * 0.22 * z),
            format!("{}°", r.degrees()),
        );
        Some(
            div()
                .absolute()
                .size_full()
                .child(canvas(|_, _, _| (), paint).absolute().size_full())
                .children(labels)
                .child(degrees),
        )
    }

    /// The outline under the pointer of what the next press places, or of the text box being drawn.
    pub(super) fn placement_overlay(&self, th: &Theme) -> Option<Div> {
        let sel = th.tokens.palette.selection;
        let Some([w, h]) = self.session.tool.placed_size() else {
            let [a, b] = self.session.drawn_box()?;
            return Some(dashed_rect(a, b, sel).rounded(px(3.)));
        };
        let ([x, y], z) = (self.hover?, self.session.camera.zoom);
        Some(dashed_rect([x, y], [x + w * z, y + h * z], sel).rounded(px(6.)))
    }

    /// The marquee or lasso being dragged out.
    fn sweep_overlay(&self, th: &Theme) -> Option<gpui::AnyElement> {
        let (mode, path) = self.session.sweep()?;
        let (o, z) = (self.session.camera.offset, self.session.camera.zoom);
        let pts: Vec<[f32; 2]> = path
            .iter()
            .map(|p| [(p[0] + o[0]) * z, (p[1] + o[1]) * z])
            .collect();
        let sel = th.tokens.palette.selection;
        if mode == SelectMode::Rect {
            let rect = dashed_rect(pts[0], *pts.last()?, sel);
            return Some(rect.rounded(px(3.)).into_any_element());
        }
        if pts.len() < 2 {
            return None;
        }
        let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            let at = |p: [f32; 2]| {
                gpui::point(bounds.origin.x + px(p[0]), bounds.origin.y + px(p[1]))
            };
            let build = |mut b: gpui::PathBuilder| {
                b.move_to(at(pts[0]));
                pts[1..].iter().for_each(|p| b.line_to(at(*p)));
                b.close();
                b.build().ok()
            };
            if let Some(fill) = build(gpui::PathBuilder::fill()) {
                window.paint_path(fill, sel.opacity(0.08));
            }
            if let Some(line) =
                build(gpui::PathBuilder::stroke(px(1.)).dash_array(&[px(6.), px(4.)]))
            {
                window.paint_path(line, sel);
            }
        };
        Some(
            canvas(|_, _, _| (), paint)
                .absolute()
                .size_full()
                .into_any_element(),
        )
    }
}

impl Chrome {
    /// A handler that runs on the canvas and then notifies it.
    fn act<E>(
        &self,
        f: impl Fn(&mut CanvasView, &mut Window, &mut Context<CanvasView>) + 'static,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static {
        let canvas = self.canvas.clone();
        move |_, window, cx| {
            canvas.update(cx, |this, cx| {
                f(this, window, cx);
                cx.notify();
            })
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn bar_button(
        &self,
        th: &Theme,
        layout: Layout,
        id: &'static str,
        label: SharedString,
        glyph: &'static str,
        on: bool,
        disabled: bool,
        tint: Option<Hsla>,
        act: fn(&mut CanvasView),
    ) -> Stateful<Div> {
        let b = ui::bar_button(
            id,
            label.clone(),
            Some(glyph),
            on,
            disabled,
            tint,
            th,
            layout,
        )
        .tooltip(ui::tip(label, None));
        if disabled {
            return b;
        }
        b.on_click(self.act(move |this, _, _| act(this)))
    }

    fn selection_bar(
        &self,
        c: &CanvasView,
        th: &Theme,
        layout: Layout,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let shown = c.session.toolbar_rect(&c.doc).map(|r| {
            let (o, z, pad) = (
                c.session.camera.offset,
                c.session.camera.zoom,
                SELECT_PAD_PX,
            );
            // The bar clears the rotate knob standing above the box.
            let knob = c.session.rotate_knob(&c.doc).map_or(0.0, |_| KNOB_CLEAR_PX);
            let rect = [
                (r[0] + o[0]) * z - pad,
                (r[1] + o[1]) * z - pad - knob,
                r[2] * z + 2.0 * pad,
                r[3] * z + 2.0 * pad + knob,
            ];
            // The buttons can't change mid-drag, and checking them walks the whole group.
            match self.last_bar.get().filter(|_| c.session.group_moving()) {
                Some((_, anchor, fill, ink, order)) => (rect, anchor, fill, ink, order),
                None => (
                    rect,
                    c.session.anchor_ui(&c.doc),
                    c.session.fill_ui(&c.doc),
                    c.session.ink_color(&c.doc),
                    c.session.can_reorder(&c.doc),
                ),
            }
        });
        if shown.is_some() {
            self.last_bar.set(shown);
        }
        if shown.is_none_or(|s| s.3.is_none()) {
            self.ink_menu.set(false);
        }
        // The last shown bar is kept so it has something to draw while it fades out.
        let (target, anchor, fill, ink, [can_lower, can_raise]) = self.last_bar.get()?;
        let lock = c.session.selected_lock(&c.doc);
        let can_delete = c.session.can_delete_selected(&c.doc);
        let (shown_area, insets) = (c.area(window).shown, c.insets(window, cx));
        let [w, h] = shown_area.size();
        let area = [
            shown_area.min[0] + insets.left.as_f32(),
            shown_area.min[1] + insets.top.as_f32(),
            w - (insets.left + insets.right).as_f32(),
            h - (insets.top + insets.bottom).as_f32(),
        ];
        ui::presence("selection-bar", shown.is_some(), th, window, cx, |phase| {
            let live = phase.live;
            let anchor = anchor.map(|ui| {
                let (label, glyph) = if ui.anchored {
                    (ui::t!(cx, canvas.selectionToolbar.unanchor), icons::UNLINK)
                } else {
                    (ui::t!(cx, canvas.selectionToolbar.anchor), icons::ANCHOR)
                };
                let space = ui.spaceable.then(|| {
                    self.bar_button(
                        th,
                        layout,
                        "anchor-space",
                        ui::t!(cx, canvas.selectionToolbar.makeSpace),
                        icons::ROWS,
                        ui.makes_space,
                        !live || !ui.anchored,
                        None,
                        |t| t.session.toggle_space(&mut t.doc),
                    )
                });
                [
                    Some(self.bar_button(
                        th,
                        layout,
                        "anchor",
                        label,
                        glyph,
                        ui.anchored,
                        !live || (!ui.anchored && !ui.can_anchor),
                        None,
                        |t| t.session.toggle_anchor(&mut t.doc),
                    )),
                    space,
                ]
            });
            let fill = fill.map(|on| {
                self.bar_button(
                    th,
                    layout,
                    "fill",
                    ui::t!(cx, canvas.selectionToolbar.fillShape),
                    icons::FILL,
                    on,
                    !live,
                    None,
                    |t| t.session.toggle_fill(&mut t.doc),
                )
            });
            let ink_color = ink
                .map(|i| ui::color_picker::srgb(Palette::of(&c.doc).rgb(i, palette::ink(th))));
            let ink_button = ink_color.map(|color| {
                let open = self.ink_menu.get();
                let label = ui::t!(cx, canvas.toolOptions.color);
                let dot = div()
                    .size(th.space(layout).icon)
                    .rounded_full()
                    .bg(color)
                    .border_1()
                    .border_color(th.tokens.palette.border);
                let b = ui::bar_button(
                    "ink-color",
                    label.clone(),
                    None,
                    open,
                    !live,
                    None,
                    th,
                    layout,
                )
                .child(dot)
                .tooltip(ui::tip(label, None));
                if !live {
                    return b;
                }
                b.track_focus(&ui::focus_handle(&"ink-color".into(), cx))
                    .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                        this.ink_menu.set(!this.ink_menu.get());
                        if e.is_keyboard() && this.ink_menu.get() {
                            focus_into(INK_PANEL, window, cx);
                        }
                        cx.notify();
                    }))
            });
            let kind = self.kind_controls(c, th, layout, live, cx);
            let latex = self.latex_controls(c, th, layout, live, cx);
            let detach = c.detach_ui().map(|running| {
                self.bar_button(
                    th,
                    layout,
                    "detach",
                    ui::t!(cx, canvas.codeOutput.detach),
                    icons::UNLINK,
                    false,
                    !live || running,
                    None,
                    |t| t.detach_card(),
                )
            });
            let lock = lock.as_ref().map(|(_, locked)| {
                let locked = *locked;
                let (label, glyph) = if locked {
                    (ui::t!(cx, canvas.selectionToolbar.unlock), icons::LOCK)
                } else {
                    (ui::t!(cx, canvas.selectionToolbar.lock), icons::UNLOCK)
                };
                self.bar_button(
                    th,
                    layout,
                    "element-lock",
                    label,
                    glyph,
                    locked,
                    !live,
                    None,
                    |t| {
                        if let Some((element, locked)) = t.session.selected_lock(&t.doc) {
                            t.doc.set_locked(&element, !locked);
                        }
                    },
                )
            });
            let raise = self.bar_button(
                th,
                layout,
                "move-higher",
                ui::t!(cx, canvas.selectionToolbar.moveHigher),
                icons::ARROW_UP,
                false,
                !live || !can_raise,
                None,
                |t| t.session.reorder(&mut t.doc, true),
            );
            let lower = self.bar_button(
                th,
                layout,
                "move-lower",
                ui::t!(cx, canvas.selectionToolbar.moveLower),
                icons::ARROW_DOWN,
                false,
                !live || !can_lower,
                None,
                |t| t.session.reorder(&mut t.doc, false),
            );
            let clipboard = [
                (
                    "copy",
                    ui::t!(cx, canvas.selectionToolbar.copy),
                    icons::COPY,
                ),
                ("cut", ui::t!(cx, canvas.selectionToolbar.cut), icons::CUT),
            ]
            .map(|(id, label, glyph)| {
                let b = ui::bar_button(
                    id,
                    label.clone(),
                    Some(glyph),
                    false,
                    !live,
                    None,
                    th,
                    layout,
                )
                .tooltip(ui::tip(label, None));
                if !live {
                    return b;
                }
                b.on_click(self.act(move |this, _, cx| this.copy(id == "cut", cx)))
            });
            let delete = self.bar_button(
                th,
                layout,
                "delete",
                ui::t!(cx, canvas.selectionToolbar.delete),
                icons::TRASH,
                false,
                !live || !can_delete,
                Some(th.tokens.palette.destructive_text),
                |t| t.session.delete_selected(&mut t.doc),
            );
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
            // Wraps on narrow windows, as Tauri's toolbar does.
            let bar = ui::bar(th, false)
                .relative()
                .flex_wrap()
                .max_w(px(area[2] - 2.0 * BAR_MARGIN_PX))
                .when_some(anchor, |b, a| {
                    b.children(a.into_iter().flatten())
                        .child(ui::divider(th, false).mx(px(3.)))
                })
                .when_some(fill, |b, f| {
                    b.child(f).child(ui::divider(th, false).mx(px(3.)))
                })
                .when_some(ink_button, |b, i| {
                    b.child(i).child(ui::divider(th, false).mx(px(3.)))
                })
                .when(!kind.is_empty(), |b| {
                    b.children(kind).child(ui::divider(th, false).mx(px(3.)))
                })
                .when_some(latex, |b, l| {
                    b.children(l).child(ui::divider(th, false).mx(px(3.)))
                })
                .when_some(detach, |b, d| {
                    b.child(d).child(ui::divider(th, false).mx(px(3.)))
                })
                .when_some(lock, |b, lock| {
                    b.child(lock).child(ui::divider(th, false).mx(px(3.)))
                })
                .child(raise)
                .child(ui::divider(th, false).mx(px(3.)))
                .child(lower)
                .child(ui::divider(th, false).mx(px(3.)))
                .children(clipboard)
                .child(delete)
                .child(measure.absolute().size_full());
            let size = self.bar_size.get();
            let [x, y] = ui::place_beside(target, area, size, BAR_MARGIN_PX, BAR_GAP_PX);
            // Opens away from the selection when it fits, so the ink being recoloured stays in view.
            let menu = ink.filter(|_| live && self.ink_menu.get()).map(|i| {
                let rgb = Palette::of(&c.doc).rgb(i, palette::ink(th));
                let row = self.color_row(
                    c,
                    th,
                    layout,
                    cx,
                    "ink-color",
                    (i, (i >= FIRST_CUSTOM).then_some(rgb)),
                    pen::ColorTarget {
                        swatches: c.session.selection_swatches(&c.doc),
                        selection: true,
                    },
                    true,
                );
                let thickness = c.session.thickness_ui(&c.doc).map(|width| {
                    let me = self.canvas.clone();
                    let slider = ui::controls::slider(
                        "shape-thickness",
                        ui::t!(cx, canvas.toolOptions.stroke),
                        width,
                        *THICKNESS.start(),
                        *THICKNESS.end(),
                        1.,
                        th,
                        layout,
                        move |v, _, cx| {
                            me.update(cx, |c, cx| {
                                c.session.set_thickness(&mut c.doc, v);
                                cx.notify();
                            })
                        },
                    );
                    div()
                        .flex()
                        .items_center()
                        .gap(th.tokens.space.md)
                        .min_w(px(220.))
                        .child(div().flex_1().child(slider))
                        .child(ui::controls::value_readout(th, format!("{width:.0}")))
                });
                // The thickness slider adds a line to the menu.
                let room = INK_MENU_ROOM_PX + thickness.as_ref().map_or(0.0, |_| 44.0);
                let handle = ui::focus_handle(&INK_PANEL.into(), cx).tab_stop(false);
                let escape = cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if is_plain(e, "escape") {
                        cx.stop_propagation();
                        this.ink_menu.set(false);
                        ui::focus(&"ink-color".into(), window, cx);
                        cx.notify();
                    }
                });
                let panel = ui::controls::panel(th)
                    .track_focus(&handle)
                    .on_key_down(escape)
                    .child(row)
                    .children(thickness);
                let at = div().absolute().left_0();
                if y < target[1] && y - area[1] >= room {
                    at.bottom_full().mb(px(6.))
                } else {
                    at.top_full().mt(px(6.))
                }
                .child(panel)
            });
            phase
                .pop(div().absolute().left(px(x)).top(px(y)))
                .when(size == [0.0; 2], |d| d.opacity(0.0))
                .child(bar)
                .children(menu)
                .into_any_element()
        })
    }

    fn tool_button(
        &self,
        c: &CanvasView,
        th: &Theme,
        layout: Layout,
        tool: Tool,
        glyph: &'static str,
        label: SharedString,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let selected = c.session.selected_tool() == tool;
        let p = &th.tokens.palette;
        let dot = tool.ink_profile().is_some().then(|| {
            let ink = c.session.ink(tool);
            let color = ui::color_picker::srgb(
                ink.custom
                    .unwrap_or_else(|| Palette::of(&c.doc).rgb(ink.color, palette::ink(th))),
            );
            div()
                .absolute()
                .bottom(px(4.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(div().w(px(12.)).h(px(2.)).rounded_full().bg(color))
        });
        let key = Action::for_tool(tool).map(|a| Keybinds::get(cx).combo(a).label());
        let options = match tool {
            Tool::Pen => Some(Popover::Pen),
            Tool::Highlighter => Some(Popover::Highlighter),
            Tool::Eraser => Some(Popover::Eraser),
            Tool::Select => Some(Popover::Select),
            Tool::Flag => Some(Popover::Flag),
            _ => None,
        };
        let more = options.map(|_| {
            div()
                .absolute()
                .right(px(5.))
                .bottom(px(5.))
                .child(ui::icon(
                    icons::CORNER,
                    px(6.),
                    if selected {
                        p.on_deep.opacity(0.85)
                    } else {
                        p.fg_soft.opacity(0.4)
                    },
                ))
        });
        ui::tool_button(
            ("tool", tool as usize),
            label.clone(),
            glyph,
            selected,
            th,
            layout,
        )
        .children(dot)
        .children(more)
        .track_focus(&ui::focus_handle(&("tool", tool as usize).into(), cx))
        .tooltip(ui::tip(label, key))
        .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
            if let Some(p) =
                options.filter(|_| this.canvas.read(cx).session.selected_tool() == tool)
            {
                return this.toggle_popover(p, e.is_keyboard(), window, cx);
            }
            this.popover = None;
            this.canvas.update(cx, |c, cx| {
                c.session.pick_tool(&mut c.doc, tool);
                cx.notify();
            });
            cx.notify();
        }))
    }

    fn select_panel(&self, c: &CanvasView, th: &Theme, cx: &Context<Self>) -> Div {
        const MODES: [SelectMode; 2] = [SelectMode::Rect, SelectMode::Lasso];
        let items = [
            (
                "select-rect",
                Some(Lead::Icon(icons::MARQUEE)),
                ui::t!(cx, canvas.toolOptions.rectangle),
            ),
            (
                "select-lasso",
                Some(Lead::Icon(icons::LASSO)),
                ui::t!(cx, canvas.toolOptions.lasso),
            ),
        ];
        let me = self.canvas.clone();
        let modes = ui::controls::segmented(
            th,
            &items,
            c.session.select_mode as usize,
            cx,
            move |i, _, cx| {
                me.update(cx, |this, cx| {
                    this.session.select_mode = MODES[i];
                    cx.notify();
                })
            },
        );
        ui::controls::panel(th).child(ui::controls::panel_section(
            th,
            ui::t!(cx, canvas.toolOptions.mode),
            modes,
        ))
    }

    // A pointer click leaves focus on the canvas; only a key press moves it into the panel.
    fn toggle_popover(
        &mut self,
        p: Popover,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.popover == Some(p) {
            return self.close_popover(window, cx);
        }
        self.popover = Some(p);
        if p == Popover::Insert(None) {
            self.canvas.update(cx, |c, cx| {
                c.session.cancel_placement();
                cx.notify();
            });
        }
        if keyboard {
            self.focus_popover(p, window, cx);
        }
        cx.notify();
    }

    fn focus_popover(&self, p: Popover, window: &mut Window, cx: &mut App) {
        let first: Option<ElementId> = match p {
            Popover::Insert(_) => Some("insert-paste".into()),
            Popover::Layers => {
                let c = self.canvas.read(cx);
                let active = c.session.active_layer(&c.doc);
                Some(
                    c.doc
                        .layers()
                        .iter()
                        .position(|l| Some(l.id) == active)
                        .map_or_else(|| "add-layer".into(), |i| ("layer", i).into()),
                )
            }
            Popover::Style => Some(self.style.read(cx).current(cx).into()),
            _ => None,
        };
        match first {
            Some(id) => ui::focus(&id, window, cx),
            None => focus_into(PANEL, window, cx),
        }
    }

    /// Closes the open popover; focus goes back to what opened it only if it was inside, so a pointer close leaves the canvas its keys.
    fn close_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.popover.take()
            && ui::focus_handle(&PANEL.into(), cx).contains_focused(window, cx)
        {
            match p.trigger() {
                Some(id) => ui::focus(&id, window, cx),
                None => {
                    let canvas = self.canvas.read(cx).focus.clone();
                    window.focus(&canvas, cx);
                }
            }
        }
        cx.notify();
    }

    fn popover_root(&self, root: Div, cx: &Context<Self>) -> Div {
        root.track_focus(&ui::focus_handle(&PANEL.into(), cx).tab_stop(false))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if is_plain(e, "escape") {
                    cx.stop_propagation();
                    this.close_popover(window, cx);
                }
            }))
    }

    /// The insert menu with its corner where the canvas was double-clicked, nudged to stay in the area.
    fn insert_here(
        &self,
        c: &CanvasView,
        th: &Theme,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement> {
        let Some(Popover::Insert(at @ Some([x, y]))) = self.popover else {
            return None;
        };
        let pop = ui::EnterAnimation::Pop;
        let root = ui::enter(div(), "popover-insert-here", pop, th, window, cx);
        let (area, v) = (c.area(window).shown, window.viewport_size());
        let insets = c.insets(window, cx);
        let margin = gpui::Edges {
            top: insets.top + px(area.min[1] + 8.),
            left: insets.left + px(area.min[0] + 8.),
            right: insets.right + v.width - px(area.max[0] - 8.),
            bottom: insets.bottom + v.height - px(area.max[1] - 8.),
        };
        Some(
            anchored()
                .position(point(px(x), px(y)))
                .snap_to_window_with_margin(margin)
                .child(
                    self.popover_root(root, cx)
                        .child(self.insert_menu(at, th, cx)),
                ),
        )
    }

    /// The tool rail with its popovers: a column on the left, a row along the bottom on phones.
    fn rail(
        &self,
        c: &CanvasView,
        th: &Theme,
        layout: Layout,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Div {
        let vertical = !layout.phone();
        // Down and Up open the menus from their buttons, as Enter and Space do by clicking.
        let opener = |id: &'static str,
                      p: Popover,
                      label: SharedString,
                      glyph: &'static str| {
            // Something waiting to be placed has no button of its own.
            let placing = p == Popover::Insert(None) && c.session.tool.placed_size().is_some();
            ui::tool_button(
                id,
                label.clone(),
                glyph,
                self.popover == Some(p) || placing,
                th,
                layout,
            )
            .track_focus(&ui::focus_handle(&id.into(), cx))
            .tooltip(ui::tip(label, None))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                if (is_plain(e, "down") || is_plain(e, "up")) && this.popover != Some(p) {
                    cx.stop_propagation();
                    this.toggle_popover(p, true, window, cx);
                }
            }))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                this.toggle_popover(p, e.is_keyboard(), window, cx)
            }))
        };
        let insert = opener(
            "insert",
            Popover::Insert(None),
            ui::t!(cx, canvas.toolbar.insert),
            icons::PLUS,
        );
        let layers = opener(
            "layers-toggle",
            Popover::Layers,
            ui::t!(cx, canvas.layers.title),
            icons::LAYERS,
        );
        let ruler = ui::tool_button(
            "ruler",
            ui::t!(cx, canvas.toolbar.ruler),
            icons::RULER,
            c.session.ruler.visible,
            th,
            layout,
        )
        .tooltip(ui::tip(ui::t!(cx, canvas.toolbar.ruler), None))
        .on_click(self.act(|this, _, _| this.session.toggle_ruler()));
        let bar = ui::bar(th, vertical)
            .id("rail-tools")
            // Shorter than its tools in a short pane.
            .when(vertical, |d| d.min_h_0().overflow_y_scroll())
            .child(insert)
            .child(ui::divider(th, vertical))
            .child(self.tool_button(
                c,
                th,
                layout,
                Tool::Select,
                icons::POINTER,
                ui::t!(cx, canvas.tools.select),
                cx,
            ))
            .child(self.tool_button(
                c,
                th,
                layout,
                Tool::Pen,
                icons::PEN,
                ui::t!(cx, canvas.tools.pen),
                cx,
            ))
            .child(self.tool_button(
                c,
                th,
                layout,
                Tool::Highlighter,
                icons::HIGHLIGHTER,
                ui::t!(cx, canvas.tools.highlighter),
                cx,
            ))
            .child(self.tool_button(
                c,
                th,
                layout,
                Tool::Eraser,
                icons::ERASER,
                ui::t!(cx, canvas.tools.eraser),
                cx,
            ))
            .child(self.tool_button(
                c,
                th,
                layout,
                Tool::Text,
                icons::TEXT,
                ui::t!(cx, canvas.tools.text),
                cx,
            ))
            .child(self.tool_button(
                c,
                th,
                layout,
                Tool::Flag,
                icons::FLAG,
                ui::t!(cx, canvas.tools.flag),
                cx,
            ))
            .child(ui::divider(th, vertical))
            .child(ruler)
            .child(layers);
        let panel = self.popover.and_then(|p| {
            let (pop, slide) = (ui::EnterAnimation::Pop, ui::EnterAnimation::Slide(-8.));
            let (key, kind, panel) = match p {
                Popover::Insert(None) => (
                    "popover-insert",
                    pop,
                    div().child(self.insert_menu(None, th, cx)),
                ),
                Popover::Layers => {
                    ("popover-layers", pop, self.layers_panel(c, th, layout, cx))
                }
                Popover::Pen => {
                    let panel = self.pen_panel(c, th, layout, window, cx, Tool::Pen);
                    ("popover-pen", slide, div().child(panel))
                }
                Popover::Highlighter => {
                    let panel = self.pen_panel(c, th, layout, window, cx, Tool::Highlighter);
                    ("popover-highlighter", slide, div().child(panel))
                }
                Popover::Eraser => {
                    let panel = self.eraser_panel(c, th, layout, cx);
                    ("popover-eraser", slide, div().child(panel))
                }
                Popover::Select => ("popover-select", pop, self.select_panel(c, th, cx)),
                Popover::Flag => ("popover-flag", pop, self.flag_tool_panel(c, th, layout, cx)),
                Popover::Embed(_) => ("popover-embed", pop, self.embed_panel(th, layout, cx)),
                // Drawn where they were opened, outside the rail.
                Popover::Insert(Some(_)) | Popover::Flags | Popover::Style => return None,
            };
            let anchor = ui::enter(div().absolute(), key, kind, th, window, cx);
            let anchor = self.popover_root(anchor, cx).child(panel);
            Some(if vertical {
                anchor.top_0().left_full().ml(px(12.))
            } else {
                anchor.bottom_full().left_0().mb(px(12.))
            })
        });
        let rail = ui::enter(
            div().relative().flex().flex_col().max_h_full(),
            "rail",
            ui::EnterAnimation::Fade,
            th,
            window,
            cx,
        )
        .child(bar)
        .children(panel);
        let insets = c.insets(window, cx);
        if vertical {
            div()
                .absolute()
                .top(insets.top + px(TOP_BAR_PX))
                .bottom(insets.bottom)
                .left(px(RAIL_EDGE_PX))
                .py(px(16.))
                .flex()
                .items_center()
                .child(rail)
        } else {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(insets.bottom + px(12.))
                .flex()
                .justify_center()
                .child(rail)
        }
    }

    fn status(
        &self,
        c: &CanvasView,
        th: &Theme,
        layout: Layout,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Div {
        let locked = c.session.zoom_locked;
        let zoom = th
            .text(
                div()
                    .min_w(px(50.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(4.)),
                &th.recipes.text.mono,
            )
            .text_size(px(11.5))
            .text_color(th.tokens.palette.fg_soft)
            .child(format!("{:.0}%", c.session.camera.zoom * 100.0));
        let pill = ui::bar(th, false)
            .child(
                ui::mini_button(
                    "fit",
                    ui::t!(cx, canvas.statusBar.fitContent),
                    icons::CROSSHAIR,
                    false,
                    th,
                    layout,
                )
                .tooltip(ui::tip(ui::t!(cx, canvas.statusBar.fitContent), None))
                .on_click(self.act(|this, _, _| this.session.fit_content(&this.doc))),
            )
            .child(
                ui::mini_button(
                    "zoom-lock",
                    if locked {
                        ui::t!(cx, canvas.statusBar.unlockZoom)
                    } else {
                        ui::t!(cx, canvas.statusBar.lockZoom)
                    },
                    if locked { icons::LOCK } else { icons::UNLOCK },
                    locked,
                    th,
                    layout,
                )
                .tooltip(ui::tip(
                    if locked {
                        ui::t!(cx, canvas.statusBar.unlockZoom)
                    } else {
                        ui::t!(cx, canvas.statusBar.lockZoom)
                    },
                    None,
                ))
                .on_click(self.act(|this, _, _| this.session.toggle_zoom_lock())),
            )
            .child(zoom.when(locked, |d| d.opacity(0.6)))
            .child(
                div()
                    .relative()
                    .child(self.style_button(th, layout, cx))
                    .children(self.style_popover(
                        th,
                        layout,
                        c.area(window).shown.size(),
                        window,
                        cx,
                    )),
            );
        let dev = cfg!(debug_assertions).then(|| {
            let mono = th
                .text(div(), &th.recipes.text.mono)
                .text_size(th.tokens.text.caption);
            ui::float(th)
                .px_3()
                .py_2()
                .max_w(px(
                    (c.area(window).shown.size()[0] - 2.0 * STATUS_EDGE_PX).max(120.0)
                ))
                .child(mono.child(c.stats_text()))
        });
        // On phones the bottom edge is the rail's, so the status moves to the top corner.
        let col = div()
            .flex()
            .flex_col()
            .items_end()
            .gap_2()
            .children(dev)
            .child(pill);
        let insets = c.insets(window, cx);
        let at = div().absolute().right(px(STATUS_EDGE_PX));
        if layout.phone() {
            // Clear of the shell's top bar, 40px on phones.
            at.top(insets.top + px(54.)).child(col)
        } else {
            at.bottom(insets.bottom + px(14.)).child(col)
        }
    }
}
