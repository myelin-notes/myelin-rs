use std::{io::Cursor, sync::Arc};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{App, Global};
use image::{DynamicImage, ImageFormat, imageops::FilterType};
use myelin_core::{
    block::{BlobId, Blobs},
    doc::{CanvasColorMode, CanvasPattern, CanvasStyle},
};
use ui::color_picker;

use crate::blocks::page::widget;

const IMAGE_MAX_PX: u32 = 512;
// The background's overdraw grows with the tile, so a stored size is capped.
const IMAGE_MAX_WORLD: f32 = IMAGE_MAX_PX as f32 / 2.0;
const DATA_URL: &str = "data:image/png;base64,";
const BACKGROUND: &str = "#f7f9fb";
const PATTERN_COLOR: &str = "#a4a8ac";

/// A background tile held by this device.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasImage {
    pub(crate) png: Arc<[u8]>,
    id: BlobId,
    pub(crate) world_size: [f32; 2],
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
        let mut img = widget::decode_oriented(bytes)?;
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

impl DeviceCanvasStyle {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }
}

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

/// The stored color is kept while the theme's is picked.
pub(crate) struct ColorChoice<'a> {
    pub mode: CanvasColorMode,
    pub hex: &'a str,
}

impl ColorChoice<'_> {
    /// The color to draw; `None` is the theme's, also when the stored one can't be read.
    pub fn custom(&self) -> Option<[u8; 3]> {
        match self.mode {
            CanvasColorMode::Custom => color_picker::parse_hex(self.hex),
            CanvasColorMode::Theme => None,
        }
    }

    pub fn stored(&self) -> [u8; 3] {
        color_picker::parse_hex(self.hex).unwrap_or([0; 3])
    }
}

pub(crate) struct Resolved<'a> {
    pub pattern: CanvasPattern,
    pub background: ColorChoice<'a>,
    pub pattern_color: ColorChoice<'a>,
}

/// Field by field: the canvas's own value, then the device's, then Tauri's default.
pub(crate) fn overlay<'a>(doc: &'a CanvasStyle, device: &'a DeviceCanvasStyle) -> Resolved<'a> {
    Resolved {
        pattern: doc
            .pattern
            .or(device.pattern)
            .unwrap_or(CanvasPattern::Dots),
        background: ColorChoice {
            mode: doc
                .background_mode
                .or(device.background_mode)
                .unwrap_or(CanvasColorMode::Theme),
            hex: doc
                .background
                .as_deref()
                .or(device.background.as_deref())
                .unwrap_or(BACKGROUND),
        },
        pattern_color: ColorChoice {
            mode: doc
                .pattern_mode
                .or(device.pattern_mode)
                .unwrap_or(CanvasColorMode::Theme),
            hex: doc
                .pattern_color
                .as_deref()
                .or(device.pattern_color.as_deref())
                .unwrap_or(PATTERN_COLOR),
        },
    }
}

/// The background image, which is kept while another pattern is picked.
pub(crate) fn tile(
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
    CanvasAppearance {
        pattern: r.pattern,
        background: r.background.custom(),
        pattern_color: r.pattern_color.custom(),
        tile: tile(doc, blobs, device).filter(|_| r.pattern == CanvasPattern::Image),
    }
}
