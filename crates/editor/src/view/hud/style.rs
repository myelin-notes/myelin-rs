//! Canvas style: the device defaults, how they overlay a canvas's own fields, and the controls for both.

use std::{io::Cursor, path::Path, sync::Arc};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{
    App, Context, Div, Entity, Global, KeyDownEvent, PathPromptOptions, Role, SharedString,
    Stateful, Window, div, prelude::*, px,
};
use image::{DynamicImage, ImageDecoder as _, ImageFormat, ImageReader, imageops::FilterType};
use myelin_core::{
    block::{BlobId, Blobs},
    doc::{CanvasColorMode, CanvasPattern, CanvasStyle, CanvasStyleEdit, CanvasTile},
};
use ui::{
    Layout, Theme, color_picker,
    color_picker::{ColorPicker, srgb},
    icons,
};

use super::{
    super::{CanvasEvent, CanvasView},
    is_plain,
};
use crate::Gate;

const IMAGE_MAX_PX: u32 = 512;
// The background's overdraw grows with the tile, so a stored size is capped.
const IMAGE_MAX_WORLD: f32 = IMAGE_MAX_PX as f32 / 2.0;
const DATA_URL: &str = "data:image/png;base64,";
const BACKGROUND: &str = "#f7f9fb";
const PATTERN_COLOR: &str = "#a4a8ac";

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
    let tile = match &doc.tile {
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
    };
    CanvasAppearance {
        pattern: r.pattern,
        background: custom(r.background_mode, r.background),
        pattern_color: custom(r.pattern_mode, r.pattern_color),
        tile: tile.filter(|_| r.pattern == CanvasPattern::Image),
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
}

/// Edits one canvas's own style, or the device defaults when there is no canvas.
pub struct CanvasStyleEditor {
    canvas: Option<Entity<CanvasView>>,
    prefix: &'static str,
    open: bool,
    picker: Option<(ColorField, Entity<ColorPicker>)>,
    /// The message shown under the image row after a refused or failed choice.
    notice: Option<SharedString>,
}

impl CanvasStyleEditor {
    /// The editor for the device defaults, shown in settings.
    pub fn device(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<DeviceCanvasStyle>(|_, cx| cx.notify())
            .detach();
        Self::new(None, "settings-canvas-style")
    }

    /// The button on the canvas with its popover.
    pub(super) fn canvas(canvas: Entity<CanvasView>, cx: &mut Context<Self>) -> Self {
        cx.observe(&canvas, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&canvas, |this, _, event, cx| {
            if matches!(event, CanvasEvent::Pressed | CanvasEvent::Dismiss) {
                (this.open, this.picker, this.notice) = (false, None, None);
                cx.notify();
            }
        })
        .detach();
        Self::new(Some(canvas), "canvas-style")
    }

    fn new(canvas: Option<Entity<CanvasView>>, prefix: &'static str) -> Self {
        Self {
            canvas,
            prefix,
            open: false,
            picker: None,
            notice: None,
        }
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
                None => {
                    this.notice = Some(ui::t!(cx, settings.canvasStyle.image.failed));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn pick_pattern(&mut self, pattern: CanvasPattern, cx: &mut Context<Self>) {
        let (doc, device) = self.styles(cx);
        let has_image = match &doc.tile {
            Some(own) => own.is_some(),
            None => device.image.is_some(),
        };
        if pattern == CanvasPattern::Image && !has_image {
            return self.choose_image(cx);
        }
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
        self.picker = Some((field, picker));
        cx.notify();
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        // The hex field held focus; without handing it back the canvas would stop receiving keys.
        if let Some(canvas) = &self.canvas {
            let focus = canvas.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn button(
        &self,
        part: &str,
        label: impl Into<SharedString>,
        selected: bool,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let th = Theme::get(cx);
        ui::button(self.id(part), label, selected, &th)
            .aria_selected(selected)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                f(this, window, cx)
            }))
    }

    /// The control returning one field to inherited, shown only while the canvas has its own value.
    fn reset(
        &self,
        part: &str,
        field: SharedString,
        shown: bool,
        cx: &mut Context<Self>,
        edit: fn() -> CanvasStyleEdit,
    ) -> Option<Stateful<Div>> {
        let shown = shown && self.canvas.is_some();
        let label = format!(
            "{}: {field}",
            ui::t!(cx, settings.canvasStyle.perCanvas.reset)
        );
        shown.then(|| {
            let th = Theme::get(cx);
            ui::mini_button(
                self.id(part),
                label,
                icons::CLOSE,
                false,
                &th,
                Layout::get(cx),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.write(vec![edit()], cx)))
        })
    }

    fn color_rows(
        &self,
        field: ColorField,
        mode: CanvasColorMode,
        own_color: bool,
        own_mode: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let (label, mode_edit, clear_mode, clear_color): (
            SharedString,
            fn(Option<CanvasColorMode>) -> CanvasStyleEdit,
            fn() -> CanvasStyleEdit,
            fn() -> CanvasStyleEdit,
        ) = match field {
            ColorField::Background => (
                ui::t!(cx, settings.canvasStyle.backgroundColor.label),
                CanvasStyleEdit::BackgroundMode,
                || CanvasStyleEdit::BackgroundMode(None),
                || CanvasStyleEdit::Background(None),
            ),
            ColorField::Pattern => (
                ui::t!(cx, settings.canvasStyle.patternColor.label),
                CanvasStyleEdit::PatternMode,
                || CanvasStyleEdit::PatternMode(None),
                || CanvasStyleEdit::PatternColor(None),
            ),
        };
        let id = field.id();
        let custom = mode == CanvasColorMode::Custom;
        let theme = self.button(
            &format!("{id}-theme"),
            ui::t!(cx, settings.canvasStyle.backgroundColor.options.theme),
            !custom,
            cx,
            move |this, window, cx| {
                this.close_picker(window, cx);
                this.write(vec![mode_edit(Some(CanvasColorMode::Theme))], cx);
            },
        );
        let custom_button = self.button(
            &format!("{id}-custom"),
            ui::t!(cx, settings.canvasStyle.backgroundColor.options.custom),
            custom,
            cx,
            move |this, _, cx| {
                this.write(vec![mode_edit(Some(CanvasColorMode::Custom))], cx);
                this.open_picker(field, cx);
            },
        );
        let mode_reset = self.reset(
            &format!("{id}-mode-reset"),
            label.clone(),
            own_mode,
            cx,
            clear_mode,
        );
        // An inactive custom colour is retained, so it stays visible enough to be cleared.
        let swatch = (custom || own_color).then(|| {
            let (doc, device) = self.styles(cx);
            let r = overlay(&doc, &device);
            let hex = match field {
                ColorField::Background => r.background,
                ColorField::Pattern => r.pattern_color,
            }
            .to_owned();
            let color = color_picker::parse_hex(&hex).map(srgb);
            let th = Theme::get(cx);
            let reset = self.reset(
                &format!("{id}-color-reset"),
                format!("{label} ({hex})").into(),
                own_color,
                cx,
                clear_color,
            );
            let button = self
                .button(
                    &format!("{id}-color"),
                    hex.clone(),
                    false,
                    cx,
                    move |this, _, cx| this.open_picker(field, cx),
                )
                .flex()
                .items_center()
                .gap_1p5()
                .children(color.map(|c| {
                    div()
                        .size(px(12.))
                        .rounded_full()
                        .border_1()
                        .border_color(th.tokens.palette.border)
                        .bg(c)
                }));
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap_1()
                .child(button)
                .children(reset)
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().child(label))
                    .child(theme)
                    .child(custom_button)
                    .children(mode_reset),
            )
            .children(swatch)
    }

    fn body(&self, cx: &mut Context<Self>) -> Div {
        let th = Theme::get(cx);
        let (doc, device) = self.styles(cx);
        let r = overlay(&doc, &device);
        let (pattern, background_mode, pattern_mode) =
            (r.pattern, r.background_mode, r.pattern_mode);
        let patterns = [
            (
                CanvasPattern::Grid,
                ui::t!(cx, settings.canvasStyle.options.grid),
            ),
            (
                CanvasPattern::Dots,
                ui::t!(cx, settings.canvasStyle.options.dots),
            ),
            (
                CanvasPattern::Lines,
                ui::t!(cx, settings.canvasStyle.options.lines),
            ),
            (
                CanvasPattern::Blank,
                ui::t!(cx, settings.canvasStyle.options.blank),
            ),
            (
                CanvasPattern::Image,
                ui::t!(cx, settings.canvasStyle.options.image),
            ),
        ];
        let patterns: Vec<_> = patterns
            .into_iter()
            .map(|(value, label)| {
                self.button(
                    &format!("pattern-{}", value.name()),
                    label,
                    pattern == value,
                    cx,
                    move |this, _, cx| this.pick_pattern(value, cx),
                )
            })
            .collect();
        let pattern_reset = self.reset(
            "pattern-reset",
            ui::t!(cx, settings.canvasStyle.sections.pattern),
            doc.pattern.is_some(),
            cx,
            || CanvasStyleEdit::Pattern(None),
        );
        let background = self.color_rows(
            ColorField::Background,
            background_mode,
            doc.background.is_some(),
            doc.background_mode.is_some(),
            cx,
        );
        let drawn = matches!(
            pattern,
            CanvasPattern::Grid | CanvasPattern::Dots | CanvasPattern::Lines
        );
        let own = doc.pattern_mode.is_some() || doc.pattern_color.is_some();
        let pattern_color = (drawn || own).then(|| {
            self.color_rows(
                ColorField::Pattern,
                pattern_mode,
                doc.pattern_color.is_some(),
                doc.pattern_mode.is_some(),
                cx,
            )
        });
        let image = (pattern == CanvasPattern::Image || doc.tile.is_some()).then(|| {
            let label = ui::t!(cx, settings.canvasStyle.image.label);
            let choose = self.button(
                "image-choose",
                ui::t!(cx, settings.canvasStyle.image.choose),
                false,
                cx,
                |this, _, cx| this.choose_image(cx),
            );
            let none = self.canvas.is_some().then(|| {
                self.button(
                    "image-none",
                    ui::t!(cx, common.none),
                    doc.tile == Some(None),
                    cx,
                    |this, _, cx| this.write(vec![CanvasStyleEdit::Tile(Some(None))], cx),
                )
            });
            let reset =
                self.reset("image-reset", label.clone(), doc.tile.is_some(), cx, || {
                    CanvasStyleEdit::Tile(None)
                });
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().flex_1().child(label))
                .child(choose)
                .children(none)
                .children(reset)
        });
        let picker = self.picker.as_ref().map(|(field, picker)| {
            let (field, picker) = (*field, picker.clone());
            let cancel = self.button(
                "picker-cancel",
                ui::t!(cx, common.cancel),
                false,
                cx,
                |this, window, cx| this.close_picker(window, cx),
            );
            let apply = self.button(
                "picker-apply",
                ui::t!(cx, settings.canvasStyle.backgroundColor.confirm),
                false,
                cx,
                move |this, window, cx| {
                    let Some((_, picker)) = &this.picker else {
                        return;
                    };
                    let hex = color_picker::to_hex(picker.read(cx).rgb());
                    this.close_picker(window, cx);
                    let edit = match field {
                        ColorField::Background => CanvasStyleEdit::Background(Some(hex)),
                        ColorField::Pattern => CanvasStyleEdit::PatternColor(Some(hex)),
                    };
                    this.write(vec![edit], cx);
                },
            );
            div().flex().flex_col().gap_2().child(picker).child(
                div()
                    .flex()
                    .justify_end()
                    .gap_1()
                    .child(cancel)
                    .child(apply),
            )
        });
        let header = self.canvas.is_some().then(|| {
            let overridden = doc != CanvasStyle::default();
            let note = if overridden {
                ui::t!(cx, settings.canvasStyle.perCanvas.custom)
            } else {
                ui::t!(cx, settings.canvasStyle.perCanvas.followingDefault)
            };
            let reset = overridden.then(|| {
                self.button(
                    "reset",
                    ui::t!(cx, settings.canvasStyle.perCanvas.reset),
                    false,
                    cx,
                    |this, window, cx| {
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
                    },
                )
            });
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(th.text(div().flex_1(), &th.recipes.text.muted).child(note))
                .children(reset)
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(th.tokens.text.small)
            .text_color(th.tokens.palette.fg)
            .children(header)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(patterns)
                    .children(pattern_reset),
            )
            .child(background)
            .children(pattern_color)
            .children(image)
            .children(self.notice.clone().map(|n| {
                th.text(
                    ui::named(div(), Role::Status, self.id("notice"), n.clone()),
                    &th.recipes.text.muted,
                )
                .child(n)
            }))
            .children(picker)
    }
}

fn read_image(path: &Path) -> Option<CanvasImage> {
    CanvasImage::import(&std::fs::read(path).ok()?)
}

impl Render for CanvasStyleEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.canvas.is_none() {
            return self.body(cx).into_any_element();
        }
        let (th, layout) = (Theme::get(cx), Layout::get(cx));
        let label = ui::t!(cx, settings.canvasStyle.perCanvas.button);
        let trigger = ui::mini_button(
            "canvas-style",
            label.clone(),
            icons::BRUSH,
            self.open,
            &th,
            layout,
        )
        .tooltip(ui::tip(label, None))
        .on_click(cx.listener(|this, _, _, cx| {
            (this.open, this.picker, this.notice) = (!this.open, None, None);
            cx.notify();
        }));
        let panel = self.open.then(|| {
            let area = self.canvas.as_ref().map(|c| c.read(cx).area(window));
            let shown = area.map(|a| px(a.shown.size()[1]));
            let room = shown.unwrap_or_else(|| window.viewport_size().height) - px(120.);
            let panel = ui::controls::panel(&th)
                .id("canvas-style-panel")
                .absolute()
                .right_0()
                .w(px(320.))
                .max_h(room)
                .overflow_y_scroll()
                .p_3()
                .occlude()
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if is_plain(e, "escape") {
                        cx.stop_propagation();
                        this.open = false;
                        this.close_picker(window, cx);
                    }
                }))
                .child(self.body(cx));
            // The status pill sits at the top on phones and at the bottom elsewhere.
            if layout.phone() {
                panel.top_full().mt(px(8.))
            } else {
                panel.bottom_full().mb(px(8.))
            }
        });
        div()
            .relative()
            .child(trigger)
            .children(panel)
            .into_any_element()
    }
}
