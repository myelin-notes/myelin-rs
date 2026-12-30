//! Canvas style: the device defaults, how they overlay a canvas's own fields, and the controls for both.

use std::{cell::Cell, io::Cursor, path::Path, rc::Rc, sync::Arc};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, ColorExt as _, Context, Deferred, Div, Entity,
    FontWeight, Global, Hsla, KeyDownEvent, MouseDownEvent, ObjectFit, PaintQuad,
    PathPromptOptions, Pixels, RenderImage, Role, SharedString, Stateful, Window, anchored,
    canvas, deferred, div, img, point, prelude::*, px, size,
};
use image::{
    DynamicImage, ImageDecoder as _, ImageFormat, ImageReader, RgbaImage, imageops,
    imageops::FilterType,
};
use myelin_core::{
    block::{BlobId, Blobs},
    doc::{CanvasColorMode, CanvasPattern, CanvasStyle, CanvasStyleEdit, CanvasTile},
};
use ui::{
    Layout, Theme, color_picker,
    color_picker::{ColorPicker, srgb},
    controls, icon, icons,
};

use super::{
    super::{CanvasEvent, CanvasView},
    is_plain,
};
use crate::{Gate, blocks::page::widget};

const IMAGE_MAX_PX: u32 = 512;
// The background's overdraw grows with the tile, so a stored size is capped.
const IMAGE_MAX_WORLD: f32 = IMAGE_MAX_PX as f32 / 2.0;
const DATA_URL: &str = "data:image/png;base64,";
const BACKGROUND: &str = "#f7f9fb";
const PATTERN_COLOR: &str = "#a4a8ac";
const TRIGGER: &str = "canvas-style";
const PANEL_WIDTH: f32 = 448.;
const SWATCH_RADIUS: Pixels = px(9.);
// The swatches' 4:3 at about twice the size settings shows them.
const PREVIEW_PX: [u32; 2] = [320, 240];

/// A background tile held by this device.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasImage {
    png: Arc<[u8]>,
    id: BlobId,
    world_size: [f32; 2],
}

impl CanvasImage {
    fn new(png: Vec<u8>, world_size: [f32; 2]) -> Option<Self> {
        if !world_size.iter().all(|v| *v > 0.0 && *v <= IMAGE_MAX_WORLD) {
            return None;
        }
        let png: Arc<[u8]> = png.into();
        let id = Blobs::default().insert(png.clone());
        Some(Self {
            png,
            id,
            world_size,
        })
    }

    /// The tile Tauri makes from a chosen file: longest edge at most 512 px, stored as PNG at twice its world size.
    pub fn import(bytes: &[u8]) -> Option<Self> {
        let mut decoder = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?
            .into_decoder()
            .ok()?;
        let orientation = decoder.orientation().ok();
        let mut img = DynamicImage::from_decoder(decoder).ok()?;
        if let Some(orientation) = orientation {
            img.apply_orientation(orientation);
        }
        let scale = (IMAGE_MAX_PX as f64 / img.width().max(img.height()) as f64).min(1.0);
        let [w, h] =
            [img.width(), img.height()].map(|v| ((f64::from(v) * scale).round() as u32).max(1));
        if scale < 1.0 {
            img = img.resize_exact(w, h, FilterType::Triangle);
        }
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(img.to_rgba8())
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .ok()?;
        Self::new(png, [w as f32 / 2.0, h as f32 / 2.0])
    }

    /// Reads the stored preference form; anything but a PNG data URL with a bounded size is no image.
    pub fn from_data_url(src: &str, world_size: [f32; 2]) -> Option<Self> {
        Self::new(
            STANDARD.decode(src.strip_prefix(DATA_URL)?).ok()?,
            world_size,
        )
    }

    pub fn data_url(&self) -> String {
        format!("{DATA_URL}{}", STANDARD.encode(&self.png))
    }

    pub fn world_size(&self) -> [f32; 2] {
        self.world_size
    }
}

/// This device's defaults; the app loads and persists them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceCanvasStyle {
    pub pattern: Option<CanvasPattern>,
    pub background_mode: Option<CanvasColorMode>,
    pub background: Option<String>,
    pub pattern_mode: Option<CanvasColorMode>,
    pub pattern_color: Option<String>,
    pub image: Option<CanvasImage>,
}

impl Global for DeviceCanvasStyle {}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasTileSource {
    pub blob: BlobId,
    /// `None` when the canvas's own tile blob is not here.
    pub bytes: Option<Arc<[u8]>>,
    pub world_size: [f32; 2],
}

/// The style a canvas draws with; a `None` colour is the theme's.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasAppearance {
    pub pattern: CanvasPattern,
    pub background: Option<[u8; 3]>,
    pub pattern_color: Option<[u8; 3]>,
    pub tile: Option<CanvasTileSource>,
}

struct Resolved<'a> {
    pattern: CanvasPattern,
    background_mode: CanvasColorMode,
    background: &'a str,
    pattern_mode: CanvasColorMode,
    pattern_color: &'a str,
}

/// Field by field: the canvas's own value, then the device's, then Tauri's default.
fn overlay<'a>(doc: &'a CanvasStyle, device: &'a DeviceCanvasStyle) -> Resolved<'a> {
    Resolved {
        pattern: doc
            .pattern
            .or(device.pattern)
            .unwrap_or(CanvasPattern::Dots),
        background_mode: doc
            .background_mode
            .or(device.background_mode)
            .unwrap_or(CanvasColorMode::Theme),
        background: doc
            .background
            .as_deref()
            .or(device.background.as_deref())
            .unwrap_or(BACKGROUND),
        pattern_mode: doc
            .pattern_mode
            .or(device.pattern_mode)
            .unwrap_or(CanvasColorMode::Theme),
        pattern_color: doc
            .pattern_color
            .as_deref()
            .or(device.pattern_color.as_deref())
            .unwrap_or(PATTERN_COLOR),
    }
}

/// The background image, which is kept while another pattern is picked.
fn tile(
    doc: &CanvasStyle,
    blobs: &Blobs,
    device: &DeviceCanvasStyle,
) -> Option<CanvasTileSource> {
    match &doc.tile {
        Some(own) => own.as_ref().map(|t| CanvasTileSource {
            blob: t.blob.clone(),
            bytes: blobs.get(&t.blob),
            world_size: t.world_size,
        }),
        None => device.image.as_ref().map(|i| CanvasTileSource {
            blob: i.id.clone(),
            bytes: Some(i.png.clone()),
            world_size: i.world_size,
        }),
    }
}

pub(crate) fn appearance(
    doc: &CanvasStyle,
    blobs: &Blobs,
    device: &DeviceCanvasStyle,
) -> CanvasAppearance {
    let r = overlay(doc, device);
    let custom = |mode, hex| {
        (mode == CanvasColorMode::Custom)
            .then(|| color_picker::parse_hex(hex))
            .flatten()
    };
    CanvasAppearance {
        pattern: r.pattern,
        background: custom(r.background_mode, r.background),
        pattern_color: custom(r.pattern_mode, r.pattern_color),
        tile: tile(doc, blobs, device).filter(|_| r.pattern == CanvasPattern::Image),
    }
}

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
}

/// Edits one canvas's own style, or the device defaults when there is no canvas.
pub struct CanvasStyleEditor {
    canvas: Option<Entity<CanvasView>>,
    prefix: &'static str,
    open: bool,
    /// The panel is still drawn while it closes.
    shown: bool,
    trigger: Rc<Cell<Bounds<Pixels>>>,
    /// Outlives its close so the dialog has content to fade out.
    picker: Option<(ColorField, Entity<ColorPicker>)>,
    picker_open: bool,
    /// The message shown under the patterns after a refused choice.
    notice: Option<SharedString>,
    /// The background image tiled for its swatch; `None` inside while it decodes or when it can't.
    preview: Option<(BlobId, Option<Arc<RenderImage>>)>,
}

impl CanvasStyleEditor {
    /// The editor for the device defaults, shown in settings.
    pub fn device(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<DeviceCanvasStyle>(|_, cx| cx.notify())
            .detach();
        Self::new(None, "settings-canvas-style", cx)
    }

    /// The button on the canvas with its popover.
    pub(super) fn canvas(canvas: Entity<CanvasView>, cx: &mut Context<Self>) -> Self {
        cx.observe(&canvas, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&canvas, |this, _, event, cx| {
            if matches!(event, CanvasEvent::Pressed | CanvasEvent::Dismiss) {
                this.close(cx);
            }
        })
        .detach();
        Self::new(Some(canvas), "canvas-style", cx)
    }

    fn new(
        canvas: Option<Entity<CanvasView>>,
        prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|this, cx| {
            if let Some((_, Some(image))) = this.preview.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        Self {
            canvas,
            prefix,
            open: false,
            shown: false,
            trigger: Rc::default(),
            picker: None,
            picker_open: false,
            notice: None,
            preview: None,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        (self.open, self.picker_open, self.notice) = (false, false, None);
        cx.notify();
    }

    /// Focus goes back to the button only if it was inside, so a pointer close leaves the canvas its keys.
    fn close_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if ui::focus_handle(&self.id("panel").into(), cx).contains_focused(window, cx) {
            ui::focus(&TRIGGER.into(), window, cx);
        }
        self.close(cx);
    }

    fn toggle(&mut self, keyboard: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return self.close_panel(window, cx);
        }
        (self.open, self.shown, self.notice) = (true, true, None);
        if keyboard {
            let (doc, device) = self.styles(cx);
            let pattern = overlay(&doc, &device).pattern;
            ui::focus(&self.pattern_id(pattern).into(), window, cx);
        }
        cx.notify();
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
            cx.try_global::<DeviceCanvasStyle>()
                .cloned()
                .unwrap_or_default(),
        )
    }

    fn tile(&self, cx: &App) -> Option<CanvasTileSource> {
        let (doc, device) = self.styles(cx);
        match &self.canvas {
            Some(canvas) => tile(&doc, &canvas.read(cx).doc.blobs, &device),
            None => tile(&doc, &Blobs::default(), &device),
        }
    }

    /// Decodes the image swatch off the main thread, once per image.
    fn load_preview(&mut self, cx: &mut Context<Self>) {
        let source = self.tile(cx).and_then(|t| Some((t.blob, t.bytes?)));
        if self.preview.as_ref().map(|p| &p.0) == source.as_ref().map(|s| &s.0) {
            return;
        }
        let old = self.preview.take().and_then(|p| p.1);
        let Some((blob, bytes)) = source else {
            if let Some(old) = old {
                // This frame's window is being drawn and would be skipped.
                cx.defer(move |cx| cx.drop_image(old, None));
            }
            return;
        };
        // The old image stays until the new one is ready, so the swatch never blinks.
        self.preview = Some((blob.clone(), old));
        cx.spawn(async move |this, cx| {
            let image = cx
                .background_executor()
                .spawn(async move { tiled_preview(&bytes) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some((_, slot)) = this.preview.as_mut().filter(|p| p.0 == blob) {
                    if let Some(old) = std::mem::replace(slot, image) {
                        cx.drop_image(old, None);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn write(&mut self, edits: Vec<CanvasStyleEdit>, cx: &mut Context<Self>) {
        match &self.canvas {
            Some(canvas) => canvas.update(cx, |c, cx| {
                for edit in edits {
                    c.doc.edit_canvas_style(edit);
                }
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
                self.write(vec![pattern, CanvasStyleEdit::Tile(Some(Some(tile)))], cx);
            }
            None => {
                cx.default_global::<DeviceCanvasStyle>().image = Some(image);
                self.write(vec![pattern], cx);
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
        self.write(vec![CanvasStyleEdit::Pattern(Some(pattern))], cx);
    }

    fn open_picker(&mut self, field: ColorField, cx: &mut Context<Self>) {
        let (doc, device) = self.styles(cx);
        let r = overlay(&doc, &device);
        let hex = match field {
            ColorField::Background => r.background,
            ColorField::Pattern => r.pattern_color,
        };
        let rgb = color_picker::parse_hex(hex).unwrap_or([0; 3]);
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
        let hex = Some(color_picker::to_hex(picker.read(cx).rgb()));
        let edit = match field {
            ColorField::Background => CanvasStyleEdit::Background(hex),
            ColorField::Pattern => CanvasStyleEdit::PatternColor(hex),
        };
        self.close_picker(window, cx);
        self.write(vec![edit], cx);
    }

    fn color_dialog(
        &self,
        th: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let (field, picker) = self.picker.clone()?;
        let title = field.label(cx);
        let layout = Layout::get(cx);
        let cancel = ui::label_button(
            self.id("picker-cancel"),
            ui::t!(cx, common.cancel),
            false,
            th,
            layout,
        )
        .on_click(cx.listener(|this, _, window, cx| this.close_picker(window, cx)));
        let apply = ui::label_button(
            self.id("picker-apply"),
            ui::t!(cx, settings.canvasStyle.backgroundColor.confirm),
            true,
            th,
            layout,
        )
        .on_click(cx.listener(|this, _, window, cx| this.apply_picker(window, cx)));
        let body = div()
            .flex()
            .flex_col()
            .gap(th.tokens.space.md)
            .child(picker)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(th.tokens.space.sm)
                    .child(cancel)
                    .child(apply),
            );
        let (me, id) = (cx.entity(), self.id("picker-dialog"));
        let dismiss = {
            let me = me.clone();
            move |window: &mut Window, cx: &mut App| {
                me.update(cx, |this, cx| this.close_picker(window, cx))
            }
        };
        let confirm = move |window: &mut Window, cx: &mut App| {
            me.update(cx, |this, cx| this.apply_picker(window, cx))
        };
        let dialog = ui::presence(
            self.id("picker-presence"),
            self.picker_open,
            th,
            window,
            cx,
            |phase| {
                controls::modal(th, id, title, body, dismiss, confirm, &phase, cx)
                    .into_any_element()
            },
        )?;
        // The editor sits inside a scroller or a popover, and the dialog covers the window.
        let view = window.viewport_size();
        Some(
            deferred(
                anchored()
                    .position(point(px(0.), px(0.)))
                    .child(div().relative().w(view.width).h(view.height).child(dialog)),
            )
            .priority(1),
        )
    }

    fn pattern_swatch(
        &self,
        pattern: CanvasPattern,
        look: &Resolved,
        th: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &th.tokens.palette;
        let selected = look.pattern == pattern;
        let label = match pattern {
            CanvasPattern::Grid => ui::t!(cx, settings.canvasStyle.options.grid),
            CanvasPattern::Dots => ui::t!(cx, settings.canvasStyle.options.dots),
            CanvasPattern::Lines => ui::t!(cx, settings.canvasStyle.options.lines),
            CanvasPattern::Blank => ui::t!(cx, settings.canvasStyle.options.blank),
            CanvasPattern::Image => ui::t!(cx, settings.canvasStyle.options.image),
        };
        let custom = |mode, hex, inherited| match mode {
            CanvasColorMode::Custom => hex_color(hex),
            CanvasColorMode::Theme => inherited,
        };
        let color = custom(look.pattern_mode, look.pattern_color, p.canvas_grid);
        let content = match (pattern, &self.preview) {
            (CanvasPattern::Blank, _) => None,
            (CanvasPattern::Image, None) => {
                Some(icon(icons::IMAGE, px(20.), p.muted).into_any_element())
            }
            (CanvasPattern::Image, Some((_, image))) => image.clone().map(|image| {
                img(image)
                    .absolute()
                    .size_full()
                    .rounded(SWATCH_RADIUS)
                    .object_fit(ObjectFit::Cover)
                    .into_any_element()
            }),
            _ => Some(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| paint_pattern(pattern, color, bounds, window),
                )
                .absolute()
                .size_full()
                .into_any_element(),
            ),
        };
        let id = self.pattern_id(pattern);
        let snappy = &th.tokens.motion.snappy;
        let layer = |part: &str| {
            div()
                .id(SharedString::from(format!("{id}-{part}")))
                .absolute()
                .size_full()
                .rounded(SWATCH_RADIUS)
        };
        let fill = Theme::fade(layer("fill"), snappy)
            .bg(custom(look.background_mode, look.background, p.page))
            .flex()
            .items_center()
            .justify_center()
            .children(content);
        let edge = p.control_edge;
        // The edge and ring are layers of their own, so selecting never moves the pattern.
        let rest = Theme::fade(layer("edge"), snappy)
            .border_1()
            .border_color(p.border_strong)
            .group_hover_style(id.clone(), move |s| s.border_color(edge));
        let handle = ui::focus_handle(&id.clone().into(), cx);
        let focused = handle.is_focused(window) && window.last_input_was_keyboard();
        let selection = &th.recipes.selected;
        let offset = selection.width * 2.;
        let ring = Theme::fade(layer("ring"), snappy)
            .size_auto()
            .inset(-offset)
            .rounded(SWATCH_RADIUS + offset)
            .border(selection.width)
            .border_color(if focused {
                th.recipes.focus.color
            } else {
                selection.color
            })
            .opacity(if selected || focused { 1. } else { 0. });
        let surface = div()
            .relative()
            .w_full()
            .aspect_ratio(4. / 3.)
            .child(fill)
            .child(rest)
            .child(ring);
        let hover = p.fg;
        let el = ui::named(div(), Role::Button, id.clone(), label.clone()).track_focus(&handle);
        // The tile would cover the usual focus ring, so its own ring shows focus instead.
        let el = ui::focusable(el, th).focus_visible_style(|s| s);
        th.text(Theme::fade(el, snappy), &th.recipes.text.caption)
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if selected { p.fg } else { p.muted })
            .hover_style(move |s| s.text_color(hover))
            .active_style(|s| s.scale(0.97))
            .group(id)
            .aria_selected(selected)
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .rounded(SWATCH_RADIUS)
            .cursor_pointer()
            .child(surface)
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.pick_pattern(pattern, cx)
            }))
    }

    fn color_mode(
        &self,
        field: ColorField,
        look: &Resolved,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = &th.tokens.palette;
        let (mode, hex, inherited) = match field {
            ColorField::Background => (look.background_mode, look.background, p.page),
            ColorField::Pattern => (look.pattern_mode, look.pattern_color, p.canvas_grid),
        };
        let items = [
            (
                "theme",
                inherited,
                ui::t!(cx, settings.canvasStyle.backgroundColor.options.theme),
            ),
            (
                "custom",
                hex_color(hex),
                ui::t!(cx, settings.canvasStyle.backgroundColor.options.custom),
            ),
        ]
        .map(|(part, chip, label)| {
            let lead = move |text: Hsla| {
                let chip = div()
                    .size(px(14.))
                    .rounded_full()
                    .bg(chip)
                    .border_1()
                    .border_color(text.opacity(0.35));
                Some(chip.into_any_element())
            };
            (self.id(&format!("{}-{part}", field.id())), lead, label)
        });
        let me = cx.entity();
        let selected = usize::from(mode == CanvasColorMode::Custom);
        controls::segmented_with(th, items, selected, cx, move |i, window, cx| {
            me.update(cx, |this, cx| {
                let mode = [CanvasColorMode::Theme, CanvasColorMode::Custom][i];
                this.write(vec![field.mode_edit(mode)], cx);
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

    fn panel(
        &self,
        th: &Theme,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (patterns, rows) = self.parts(th, window, cx);
        let overridden = self.styles(cx).0 != CanvasStyle::default();
        let title = ui::t!(cx, settings.canvasStyle.perCanvas.button);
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
                    this.write(
                        vec![
                            CanvasStyleEdit::Pattern(None),
                            CanvasStyleEdit::BackgroundMode(None),
                            CanvasStyleEdit::Background(None),
                            CanvasStyleEdit::PatternMode(None),
                            CanvasStyleEdit::PatternColor(None),
                            CanvasStyleEdit::Tile(None),
                        ],
                        cx,
                    );
                }))
        });
        let close = ui::mini_button(
            self.id("close"),
            ui::t!(cx, common.close),
            icons::CLOSE,
            false,
            th,
            layout,
        )
        .on_click(cx.listener(|this, _, window, cx| this.close_panel(window, cx)));
        let header = div()
            .flex_none()
            .px(px(16.))
            .py(px(12.))
            .border_b_1()
            .border_color(th.tokens.palette.divider)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(th.text(div(), &th.recipes.text.strong).child(title.clone()))
                    .child(close),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .mt(px(4.))
                    .child(
                        th.text(div(), &th.recipes.text.caption)
                            .flex_1()
                            .min_w_0()
                            .text_color(th.tokens.palette.muted)
                            // Two lines, as the longer of the two notes takes there.
                            .when(layout.phone(), |d| d.min_h(px(36.)))
                            .child(note),
                    )
                    .children(reset),
            );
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
        let [width, height] = match &self.canvas {
            Some(canvas) => canvas.read(cx).area(window).shown.size(),
            None => {
                let v = window.viewport_size();
                [v.width.as_f32(), v.height.as_f32()]
            }
        };
        let panel = Theme::surface(
            ui::named(div(), Role::Dialog, self.id("panel"), title)
                .track_focus(&ui::focus_handle(&self.id("panel").into(), cx).tab_stop(false)),
            &th.recipes.popover,
        )
        .absolute()
        .right_0()
        .w(px(PANEL_WIDTH.min(width - 48.)))
        .max_h(px(height - 120.))
        .flex()
        .flex_col()
        .occlude()
        .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
            if is_plain(e, "escape") {
                cx.stop_propagation();
                this.close_panel(window, cx);
            }
        }))
        .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, window, cx| {
            // The button closes on its own click, and the dialog is part of the panel.
            let own = this.picker_open || this.trigger.get().contains(&e.position);
            if this.open && !own {
                this.close_panel(window, cx);
            }
        }))
        .child(header)
        .child(body);
        // The status pill sits at the top on phones and at the bottom elsewhere.
        if layout.phone() {
            panel.top_full().mt(px(8.))
        } else {
            panel.bottom_full().mb(px(8.))
        }
    }
}

struct StyleRow {
    label: SharedString,
    description: SharedString,
    control: AnyElement,
}

fn hex_color(hex: &str) -> Hsla {
    srgb(color_picker::parse_hex(hex).unwrap_or([0; 3]))
}

/// Centres the marks at least half a step from the edges, so none reaches past the rounded corners.
fn paint_pattern(
    pattern: CanvasPattern,
    color: Hsla,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let dots = pattern == CanvasPattern::Dots;
    let step = if dots { 10. } else { 12. };
    let marks = |start: Pixels, len: Pixels| {
        let len = len.as_f32();
        let n = (len / step).floor();
        let first = (len - (n - 1.) * step) / 2.;
        (0..n as usize).map(move |i| start + px((first + i as f32 * step).round()))
    };
    // Inside the ring drawn over it.
    let bounds = bounds.inset(px(1.));
    let (origin, area) = (bounds.origin, bounds.size);
    if dots {
        for x in marks(origin.x, area.width) {
            for y in marks(origin.y, area.height) {
                let dot = Bounds::centered_at(point(x, y), size(px(2.), px(2.)));
                window.paint_quad(PaintQuad::new(dot).background(color).corner_radii(px(1.)));
            }
        }
        return;
    }
    for y in marks(origin.y, area.height) {
        let line = Bounds::new(point(origin.x, y), size(area.width, px(1.)));
        window.paint_quad(PaintQuad::new(line).background(color));
    }
    if pattern == CanvasPattern::Grid {
        for x in marks(origin.x, area.width) {
            let line = Bounds::new(point(x, origin.y), size(px(1.), area.height));
            window.paint_quad(PaintQuad::new(line).background(color));
        }
    }
}

/// The image repeated from the top left at half the swatch's height, as in Tauri's preview.
fn tiled_preview(png: &[u8]) -> Option<Arc<RenderImage>> {
    let tile = widget::decode_oriented(png)?;
    let [w, h] = PREVIEW_PX;
    let scale = f64::from(h / 2) / f64::from(tile.height());
    // Cropped first: a strip only a few pixels high would grow very wide.
    let tile = tile.crop_imm(0, 0, (f64::from(w) / scale).ceil() as u32, tile.height());
    let width = (f64::from(tile.width()) * scale).round().max(1.0) as u32;
    let tile = tile
        .resize_exact(width, h / 2, FilterType::Triangle)
        .into_rgba8();
    let mut out = RgbaImage::new(w, h);
    imageops::tile(&mut out, &tile);
    // gpui draws BGRA.
    out.pixels_mut().for_each(|p| p.0.swap(0, 2));
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(out)])))
}

fn read_image(path: &Path) -> Option<CanvasImage> {
    CanvasImage::import(&std::fs::read(path).ok()?)
}

impl Render for CanvasStyleEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (th, layout) = (Theme::get(cx), Layout::get(cx));
        if self.open || self.canvas.is_none() {
            self.load_preview(cx);
        }
        let dialog = self.color_dialog(&th, window, cx);
        if self.canvas.is_none() {
            return self.settings_card(&th, layout, window, cx).children(dialog);
        }
        let label = ui::t!(cx, settings.canvasStyle.perCanvas.button);
        let bounds = self.trigger.clone();
        let trigger = ui::mini_button(
            TRIGGER,
            label.clone(),
            icons::PALETTE,
            self.open,
            &th,
            layout,
        )
        .track_focus(&ui::focus_handle(&TRIGGER.into(), cx))
        .on_prepaint(move |e, _, _| bounds.set(e.bounds))
        .tooltip(ui::tip(label, None))
        .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
            this.toggle(e.is_keyboard(), window, cx)
        }));
        let panel = self
            .shown
            .then(|| self.panel(&th, layout, window, cx))
            .and_then(|panel| {
                let id = self.id("presence");
                // Out of the button it opens from.
                let from = if layout.phone() { -6. } else { 6. };
                ui::presence(id, self.open, &th, window, cx, |phase| {
                    let k = 1. - phase.t;
                    panel
                        // A panel on its way out takes no more clicks.
                        .when(!phase.live, |d| {
                            d.child(div().absolute().inset_0().occlude())
                        })
                        .translate(point(px(0.), px(from * k)))
                        .scale(1. - 0.02 * k)
                        .into_any_element()
                })
                // Over the button, so the panel is placed from the button's edges.
                .map(|d| d.inset_0())
            });
        self.shown = panel.is_some();
        div()
            .relative()
            .child(trigger)
            .children(panel)
            .children(dialog)
    }
}
