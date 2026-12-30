use std::path::Path;

use gpui::{
    AnyElement, App, ClickEvent, Context, Deferred, Div, Entity, FontWeight, Hsla,
    MouseDownEvent, PathPromptOptions, Role, SharedString, Stateful, Window, div, point,
    prelude::*, px,
};
use myelin_core::{
    block::Blobs,
    doc::{CanvasColorMode, CanvasPattern, CanvasStyle, CanvasStyleEdit, CanvasTile},
};
use ui::{
    Layout, Theme, color_picker,
    color_picker::{ColorPicker, srgb},
    controls,
    controls::Lead,
    icons,
};

use super::{
    super::{CanvasView, over_window},
    Chrome, Popover,
};
use crate::{
    Gate,
    canvas_style::{
        CanvasImage, CanvasTileSource, ColorChoice, DeviceCanvasStyle, Resolved, overlay, tile,
    },
};
use swatch::TilePreview;

mod swatch;

pub(super) const TRIGGER: &str = "canvas-style";
const PANEL_WIDTH: f32 = 448.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColorField {
    Background,
    Pattern,
}

impl ColorField {
    fn id(self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Pattern => "pattern-color",
        }
    }

    fn label(self, cx: &App) -> SharedString {
        match self {
            Self::Background => ui::t!(cx, settings.canvasStyle.backgroundColor.label),
            Self::Pattern => ui::t!(cx, settings.canvasStyle.patternColor.label),
        }
    }

    fn mode_edit(self, mode: CanvasColorMode) -> CanvasStyleEdit {
        match self {
            Self::Background => CanvasStyleEdit::BackgroundMode(Some(mode)),
            Self::Pattern => CanvasStyleEdit::PatternMode(Some(mode)),
        }
    }

    fn color_edit(self, hex: String) -> CanvasStyleEdit {
        match self {
            Self::Background => CanvasStyleEdit::Background(Some(hex)),
            Self::Pattern => CanvasStyleEdit::PatternColor(Some(hex)),
        }
    }

    fn of<'a, 'b>(self, look: &'b Resolved<'a>) -> &'b ColorChoice<'a> {
        match self {
            Self::Background => &look.background,
            Self::Pattern => &look.pattern_color,
        }
    }

    fn inherited(self, th: &Theme) -> Hsla {
        match self {
            Self::Background => th.tokens.palette.page,
            Self::Pattern => th.tokens.palette.canvas_grid,
        }
    }
}

/// Edits one canvas's own style, or the device defaults when there is no canvas.
pub struct CanvasStyleEditor {
    canvas: Option<Entity<CanvasView>>,
    prefix: &'static str,
    /// Outlives its close so the dialog has content to fade out.
    picker: Option<(ColorField, Entity<ColorPicker>)>,
    picker_open: bool,
    /// The message shown under the patterns after a refused choice.
    notice: Option<SharedString>,
    preview: TilePreview,
}

impl CanvasStyleEditor {
    /// The editor for the device defaults, shown in settings.
    pub fn device(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<DeviceCanvasStyle>(|_, cx| cx.notify())
            .detach();
        Self::new(None, "settings-canvas-style", cx)
    }

    /// The editor for one canvas, shown in its popover.
    pub(super) fn canvas(canvas: Entity<CanvasView>, cx: &mut Context<Self>) -> Self {
        cx.observe(&canvas, |_, _, cx| cx.notify()).detach();
        Self::new(Some(canvas), "canvas-style", cx)
    }

    fn new(
        canvas: Option<Entity<CanvasView>>,
        prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|this, cx| this.preview.release(cx)).detach();
        Self {
            canvas,
            prefix,
            picker: None,
            picker_open: false,
            notice: None,
            preview: TilePreview::default(),
        }
    }

    /// The swatch of the pattern in use, where keyboard focus starts.
    pub(super) fn current(&self, cx: &App) -> SharedString {
        let (doc, device) = self.styles(cx);
        self.pattern_id(overlay(&doc, &device).pattern)
    }

    fn pattern_id(&self, pattern: CanvasPattern) -> SharedString {
        self.id(&format!("pattern-{}", pattern.name()))
    }

    fn id(&self, part: &str) -> SharedString {
        format!("{}-{part}", self.prefix).into()
    }

    fn styles(&self, cx: &App) -> (CanvasStyle, DeviceCanvasStyle) {
        (
            self.canvas
                .as_ref()
                .map(|c| c.read(cx).doc.canvas_style())
                .unwrap_or_default(),
            DeviceCanvasStyle::get(cx),
        )
    }

    fn tile(&self, cx: &App) -> Option<CanvasTileSource> {
        let (doc, device) = self.styles(cx);
        match &self.canvas {
            Some(canvas) => tile(&doc, &canvas.read(cx).doc.blobs, &device),
            None => tile(&doc, &Blobs::default(), &device),
        }
    }

    fn write(
        &mut self,
        edits: impl IntoIterator<Item = CanvasStyleEdit>,
        cx: &mut Context<Self>,
    ) {
        match &self.canvas {
            Some(canvas) => canvas.update(cx, |c, cx| {
                c.doc.edit_canvas_styles(edits);
                cx.notify();
            }),
            None => {
                let device = cx.default_global::<DeviceCanvasStyle>();
                for edit in edits {
                    match edit {
                        CanvasStyleEdit::Pattern(v) => device.pattern = v,
                        CanvasStyleEdit::BackgroundMode(v) => device.background_mode = v,
                        CanvasStyleEdit::Background(v) => device.background = v,
                        CanvasStyleEdit::PatternMode(v) => device.pattern_mode = v,
                        CanvasStyleEdit::PatternColor(v) => device.pattern_color = v,
                        // The device tile is an image, set by `set_image`.
                        CanvasStyleEdit::Tile(_) => {}
                    }
                }
            }
        }
        cx.notify();
    }

    fn set_image(&mut self, image: CanvasImage, cx: &mut Context<Self>) {
        let pattern = CanvasStyleEdit::Pattern(Some(CanvasPattern::Image));
        match &self.canvas {
            Some(canvas) => {
                let tile = canvas.update(cx, |c, _| CanvasTile {
                    blob: c.doc.blobs.insert(image.png),
                    world_size: image.world_size,
                });
                self.write([pattern, CanvasStyleEdit::Tile(Some(Some(tile)))], cx);
            }
            None => {
                cx.default_global::<DeviceCanvasStyle>().image = Some(image);
                self.write([pattern], cx);
            }
        }
    }

    fn choose_image(&mut self, cx: &mut Context<Self>) {
        // ponytail: as for transcription models, a short notice stands in for Tauri's upgrade dialog; builds without a gate allow it.
        if cx.try_global::<Gate>().is_some_and(|g| !(g.0)(cx)) {
            self.notice = Some(ui::t!(cx, plan.features.canvasImage.title));
            return cx.notify();
        }
        self.notice = None;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let image = cx
                .background_executor()
                .spawn(async move { read_image(&path) })
                .await;
            let _ = this.update(cx, |this, cx| match image {
                Some(image) => this.set_image(image, cx),
                None => ui::toast_error(ui::t!(cx, settings.canvasStyle.image.failed), cx),
            });
        })
        .detach();
    }

    fn pick_pattern(&mut self, pattern: CanvasPattern, cx: &mut Context<Self>) {
        if pattern == CanvasPattern::Image && self.tile(cx).is_none() {
            return self.choose_image(cx);
        }
        self.notice = None;
        self.write([CanvasStyleEdit::Pattern(Some(pattern))], cx);
    }

    fn open_picker(&mut self, field: ColorField, cx: &mut Context<Self>) {
        let (doc, device) = self.styles(cx);
        let rgb = field.of(&overlay(&doc, &device)).stored();
        let picker = ColorPicker::new(self.id("picker"), color_picker::rgb_to_hsv(rgb), cx);
        (self.picker, self.picker_open) = (Some((field, picker)), true);
        cx.notify();
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.picker_open {
            return;
        }
        self.picker_open = false;
        // The hex field held focus; without handing it back the canvas would stop receiving keys.
        if let Some(canvas) = &self.canvas {
            let focus = canvas.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn apply_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((field, picker)) = self.picker.as_ref().filter(|_| self.picker_open) else {
            return;
        };
        let edit = field.color_edit(color_picker::to_hex(picker.read(cx).rgb()));
        self.close_picker(window, cx);
        self.write([edit], cx);
    }

    fn color_dialog(
        &self,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let (field, picker) = self.picker.clone()?;
        let (me, by) = (cx.entity(), cx.entity());
        let dialog = controls::confirm_modal(
            th,
            Layout::get(cx),
            &self.id("picker"),
            self.picker_open,
            field.label(cx),
            ui::t!(cx, settings.canvasStyle.backgroundColor.confirm),
            picker,
            move |window, cx| me.update(cx, |this, cx| this.close_picker(window, cx)),
            move |window, cx| by.update(cx, |this, cx| this.apply_picker(window, cx)),
            window,
            cx,
        )?;
        // The editor sits inside a scroller or a popover, and the dialog covers the window.
        Some(over_window(dialog, window, cx).priority(1))
    }

    fn color_mode(
        &self,
        field: ColorField,
        look: &Resolved,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let choice = field.of(look);
        let items = [
            (
                "theme",
                field.inherited(th),
                ui::t!(cx, settings.canvasStyle.backgroundColor.options.theme),
            ),
            (
                "custom",
                srgb(choice.stored()),
                ui::t!(cx, settings.canvasStyle.backgroundColor.options.custom),
            ),
        ]
        .map(|(part, color, label)| {
            let id = self.id(&format!("{}-{part}", field.id()));
            (id, Some(Lead::Color(color)), label)
        });
        let me = cx.entity();
        let selected = usize::from(choice.mode == CanvasColorMode::Custom);
        controls::segmented(th, &items, selected, cx, move |i, window, cx| {
            me.update(cx, |this, cx| {
                let mode = [CanvasColorMode::Theme, CanvasColorMode::Custom][i];
                this.write([field.mode_edit(mode)], cx);
                match mode {
                    CanvasColorMode::Theme => this.close_picker(window, cx),
                    CanvasColorMode::Custom => this.open_picker(field, cx),
                }
            })
        })
    }

    /// The patterns, then a label, description and control for each setting that applies to the picked one.
    fn parts(
        &self,
        th: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Div, Vec<StyleRow>) {
        let (doc, device) = self.styles(cx);
        let look = overlay(&doc, &device);
        let swatches = [
            CanvasPattern::Grid,
            CanvasPattern::Dots,
            CanvasPattern::Lines,
            CanvasPattern::Blank,
            CanvasPattern::Image,
        ]
        .map(|pattern| self.pattern_swatch(pattern, &look, th, window, cx));
        let notice = self.notice.clone().map(|n| {
            th.text(
                ui::named(div(), Role::Status, self.id("notice"), n.clone()),
                &th.recipes.text.muted,
            )
            .child(n)
        });
        let patterns = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().grid().grid_cols(5).gap(px(10.)).children(swatches))
            .children(notice);
        let mut rows = vec![StyleRow {
            label: ColorField::Background.label(cx),
            description: ui::t!(cx, settings.canvasStyle.backgroundColor.description),
            control: self
                .color_mode(ColorField::Background, &look, th, cx)
                .into_any_element(),
        }];
        match look.pattern {
            CanvasPattern::Grid | CanvasPattern::Dots | CanvasPattern::Lines => {
                rows.push(StyleRow {
                    label: ColorField::Pattern.label(cx),
                    description: ui::t!(cx, settings.canvasStyle.patternColor.description),
                    control: self
                        .color_mode(ColorField::Pattern, &look, th, cx)
                        .into_any_element(),
                })
            }
            CanvasPattern::Image => rows.push(StyleRow {
                label: ui::t!(cx, settings.canvasStyle.image.label),
                description: ui::t!(cx, settings.canvasStyle.image.description),
                control: ui::button_with_icon(
                    self.id("image-choose"),
                    ui::t!(cx, settings.canvasStyle.image.choose),
                    Some(icons::IMAGE),
                    false,
                    th,
                )
                .on_click(cx.listener(|this, _, _, cx| this.choose_image(cx)))
                .into_any_element(),
            }),
            CanvasPattern::Blank => {}
        }
        (patterns, rows)
    }

    fn settings_card(
        &self,
        th: &Theme,
        layout: Layout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (patterns, rows) = self.parts(th, window, cx);
        let rows = rows.into_iter().map(|r| {
            controls::setting_row(th, layout, r.label, Some(r.description), r.control)
                .when(layout.phone(), |d| d.flex_col().items_start().gap(px(12.)))
        });
        controls::setting_group(
            th,
            std::iter::once(patterns.p(th.space(layout).pad + px(2.))).chain(rows),
        )
    }

    /// What the popover shows under its title.
    fn canvas_body(
        &self,
        th: &Theme,
        layout: Layout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (patterns, rows) = self.parts(th, window, cx);
        let overridden = self.styles(cx).0 != CanvasStyle::default();
        let note = if overridden {
            ui::t!(cx, settings.canvasStyle.perCanvas.custom)
        } else {
            ui::t!(cx, settings.canvasStyle.perCanvas.followingDefault)
        };
        let reset = overridden.then(|| {
            let label = ui::t!(cx, settings.canvasStyle.perCanvas.reset);
            let el = ui::named(div(), Role::Button, self.id("reset"), label.clone());
            let el = Theme::fade(ui::focusable(el, th), &th.tokens.motion.snappy)
                .hover_style(|s| s.opacity(0.7))
                .active_style(|s| s.scale(0.97));
            th.text(el, &th.recipes.text.caption)
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(th.tokens.palette.fg)
                .underline()
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_picker(window, cx);
                    this.write(CanvasStyleEdit::CLEAR, cx);
                }))
        });
        let status = div()
            .flex_none()
            .flex()
            .items_start()
            .gap(px(12.))
            .px(px(16.))
            .pt(px(4.))
            .pb(px(12.))
            .border_b_1()
            .border_color(th.tokens.palette.divider)
            .child(
                th.text(div(), &th.recipes.text.caption)
                    .flex_1()
                    .min_w_0()
                    .text_color(th.tokens.palette.muted)
                    // Two lines, as the longer of the two notes takes there.
                    .when(layout.phone(), |d| d.min_h(px(36.)))
                    .child(note),
            )
            .children(reset);
        let eyebrow = |label: SharedString| {
            th.text(div().mb(px(8.)), &th.recipes.text.eyebrow)
                .child(label)
        };
        // Blank has one row fewer; its place is kept so the swatches above don't move under the pointer.
        let row = || div().min_h(px(36.));
        let spare = (rows.len() < 2).then(row);
        let rows = rows.into_iter().map(|r| {
            row()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    th.text(div(), &th.recipes.text.label)
                        .min_w_0()
                        .child(r.label),
                )
                .child(div().flex_none().child(r.control))
        });
        let body = div()
            .id(self.id("scroll"))
            .min_h_0()
            .overflow_y_scroll()
            .px(px(16.))
            .pt(px(12.))
            .pb(px(16.))
            .child(eyebrow(ui::t!(cx, settings.canvasStyle.sections.pattern)))
            .child(patterns)
            .child(eyebrow(ui::t!(cx, settings.canvasStyle.sections.colors)).mt(px(20.)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .children(rows)
                    .children(spare),
            );
        div().flex().flex_col().min_h_0().child(status).child(body)
    }
}

impl Chrome {
    /// Drops the picker and notice once the popover closes, however that happened.
    pub(super) fn settle_style(&mut self, cx: &mut Context<Self>) {
        if self.popover != Some(Popover::Style) {
            self.style.update(cx, |style, cx| {
                if style.picker_open || style.notice.is_some() {
                    (style.picker_open, style.notice) = (false, None);
                    cx.notify();
                }
            });
        }
    }

    pub(super) fn style_button(
        &self,
        th: &Theme,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let label = ui::t!(cx, settings.canvasStyle.perCanvas.button);
        let open = self.popover == Some(Popover::Style);
        let bounds = self.style_trigger.clone();
        ui::mini_button(TRIGGER, label.clone(), icons::PALETTE, open, th, layout)
            .track_focus(&ui::focus_handle(&TRIGGER.into(), cx))
            .on_prepaint(move |e, _, _| bounds.set(e.bounds))
            .tooltip(ui::tip(label, None))
            .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                this.toggle_popover(Popover::Style, e.is_keyboard(), window, cx)
            }))
    }

    /// The popover of the style button, which `area` limits the size of.
    pub(super) fn style_popover(
        &self,
        th: &Theme,
        layout: Layout,
        area: [f32; 2],
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let open = self.popover == Some(Popover::Style);
        let presence = ui::presence("canvas-style-presence", open, th, window, cx, |phase| {
            let k = 1. - phase.t;
            // Out of the button it opens from.
            let from = if layout.phone() { -6. } else { 6. };
            let at = div()
                .absolute()
                .right_0()
                .translate(point(px(0.), px(from * k)))
                .scale(1. - 0.02 * k);
            // The status pill sits at the top on phones and at the bottom elsewhere.
            let at = if layout.phone() {
                at.top_full().mt(px(8.))
            } else {
                at.bottom_full().mb(px(8.))
            };
            // On its way out it takes no more keys or clicks, and leaves the popover's focus to the next one.
            let at = if phase.live {
                self.popover_root(at, cx)
            } else {
                at
            };
            at.child(self.style_panel(th, layout, area, cx))
                .when(!phase.live, |d| {
                    d.child(div().absolute().inset_0().occlude())
                })
                .into_any_element()
        });
        // Over the button, so the panel is placed from the button's edges.
        presence.map(|d| d.inset_0())
    }

    fn style_panel(
        &self,
        th: &Theme,
        layout: Layout,
        [width, height]: [f32; 2],
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let title = ui::t!(cx, settings.canvasStyle.perCanvas.button);
        let close = ui::mini_button(
            "canvas-style-close",
            ui::t!(cx, common.close),
            icons::CLOSE,
            false,
            th,
            layout,
        )
        .on_click(cx.listener(|this, _, window, cx| this.close_popover(window, cx)));
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px(px(16.))
            .pt(px(12.))
            .child(th.text(div(), &th.recipes.text.strong).child(title.clone()))
            .child(close);
        Theme::surface(
            ui::named(div(), Role::Dialog, "canvas-style-panel", title),
            &th.recipes.popover,
        )
        .w(px(PANEL_WIDTH.min(width - 48.)))
        .max_h(px(height - 120.))
        .flex()
        .flex_col()
        .occlude()
        .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, window, cx| {
            // The button closes on its own click, and the color dialog is part of the panel.
            let own = this.style.read(cx).picker_open
                || this.style_trigger.get().contains(&e.position);
            if this.popover == Some(Popover::Style) && !own {
                this.close_popover(window, cx);
            }
        }))
        .child(header)
        .child(self.style.clone())
    }
}

struct StyleRow {
    label: SharedString,
    description: SharedString,
    control: AnyElement,
}

fn read_image(path: &Path) -> Option<CanvasImage> {
    CanvasImage::import(&std::fs::read(path).ok()?)
}

impl Render for CanvasStyleEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (th, layout) = (Theme::get(cx), Layout::get(cx));
        let tile = self.tile(cx).and_then(|t| Some((t.blob, t.bytes?)));
        self.preview.follow(tile, cx);
        let dialog = self.color_dialog(&th, window, cx);
        let body = match self.canvas {
            Some(_) => self.canvas_body(&th, layout, window, cx),
            None => self.settings_card(&th, layout, window, cx),
        };
        body.children(dialog)
    }
}
