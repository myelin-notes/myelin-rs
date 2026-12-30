use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, Mutex},
};

use image::{DynamicImage, ImageDecoder, imageops::FilterType, metadata::Orientation};
use mermaid_rs_renderer::{RenderOptions, Theme, parse_mermaid_strict, render_with_options};

use crate::textures::Raster;

const MAX_SIDE: u32 = 4096;
const MAX_AREA: f32 = 8.0 * 1024.0 * 1024.0;
const MIN_BUCKET: i32 = -10;
/// Decoded images are kept at most this wide or tall; zooming in past it softens.
const MAX_IMAGE_SIDE: u32 = 2048;
const MAX_SIZES: usize = 4096;

/// Natural sizes learned by the background jobs, read by layout.
#[derive(Clone, Default)]
pub struct Sizes(Arc<Mutex<HashMap<u64, [f32; 2]>>>);

impl Sizes {
    pub fn get(&self, key: u64) -> Option<[f32; 2]> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .copied()
    }

    /// Grows as jobs finish, so a layout that read an earlier map can tell it is stale.
    pub fn version(&self) -> usize {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    fn set(&self, key: u64, size: [f32; 2]) {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() >= MAX_SIZES {
            m.clear();
        }
        m.insert(key, size);
    }
}

pub fn key(kind: &str, src: &str, dark: bool) -> u64 {
    let mut h = DefaultHasher::new();
    (kind, src, dark).hash(&mut h);
    h.finish()
}

/// `blob:<id>` or an absolute local path; anything else (remote URLs) is not fetched.
pub enum Source<'a> {
    Blob(&'a str),
    File(&'a str),
}

// ponytail: remote URLs are not fetched; add a background fetch and a disk cache when the app gets a network layer.
pub fn source(src: &str) -> Option<Source<'_>> {
    match src.strip_prefix("blob:") {
        Some(id) => Some(Source::Blob(id)),
        None if cfg!(not(target_family = "wasm"))
            && std::path::Path::new(src).is_absolute() =>
        {
            Some(Source::File(src))
        }
        None => None,
    }
}

pub fn valid_mermaid(src: &str) -> bool {
    parse_mermaid_strict(src).is_ok()
}

fn hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> String {
    hex([0, 1, 2].map(|i| (f32::from(a[i]) * (1.0 - t) + f32::from(b[i]) * t).round() as u8))
}

// ponytail: only the theme's neutral colours are mapped; diagram types with their own palettes (pie, git) keep the renderer's.
fn theme(dark: bool) -> Theme {
    let (ink, paper) = if dark {
        ([0xe6; 3], [0x1c; 3])
    } else {
        ([0x1a; 3], [0xf7; 3])
    };
    let mut t = Theme::modern();
    let node = mix(paper, ink, 0.06);
    let border = mix(paper, ink, 0.45);
    t.background = "none".into();
    t.text_color = hex(ink);
    t.primary_text_color = hex(ink);
    t.primary_color = node.clone();
    t.primary_border_color = border.clone();
    t.line_color = mix(paper, ink, 0.6);
    t.secondary_color = mix(paper, ink, 0.1);
    t.tertiary_color = mix(paper, ink, 0.14);
    t.edge_label_background = hex(paper);
    t.cluster_background = mix(paper, ink, 0.03);
    t.cluster_border = mix(paper, ink, 0.3);
    t.sequence_actor_fill = node.clone();
    t.sequence_actor_border = border.clone();
    t.sequence_actor_line = mix(paper, ink, 0.4);
    t.sequence_note_fill = mix(paper, ink, 0.1);
    t.sequence_note_border = border.clone();
    t.sequence_activation_fill = mix(paper, ink, 0.12);
    t.sequence_activation_border = border;
    t.pie_title_text_color = hex(ink);
    t.pie_section_text_color = hex(ink);
    t.pie_legend_text_color = hex(ink);
    t.pie_stroke_color = hex(paper);
    t
}

pub(crate) fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: std::sync::OnceLock<Arc<usvg::fontdb::Database>> = std::sync::OnceLock::new();
    FONTS
        .get_or_init(|| {
            #[allow(unused_mut)]
            let mut db = usvg::fontdb::Database::new();
            // ponytail: wasm has no system fonts, so diagrams there draw without labels until a font is bundled.
            #[cfg(not(target_family = "wasm"))]
            db.load_system_fonts();
            Arc::new(db)
        })
        .clone()
}

/// Renders the diagram at `2^bucket` pixels per natural unit (lowered to fit the size caps) and records its natural size.
pub fn render_mermaid(src: &str, dark: bool, bucket: i32, sizes: &Sizes) -> Option<Raster> {
    let svg = render_with_options(
        src,
        RenderOptions {
            theme: theme(dark),
            ..RenderOptions::default()
        },
    )
    .ok()?;
    let tree = usvg::Tree::from_str(
        &svg,
        &usvg::Options {
            fontdb: fonts(),
            ..Default::default()
        },
    )
    .ok()?;
    let nat = [tree.size().width(), tree.size().height()];
    if !nat.iter().all(|v| v.is_finite() && *v > 0.0) {
        return None;
    }
    sizes.set(key("mermaid", src, false), nat);
    let fits = |b: i32| {
        let (w, h) = (nat[0] * 2f32.powi(b), nat[1] * 2f32.powi(b));
        w.max(h) <= MAX_SIDE as f32 && w * h <= MAX_AREA
    };
    let mut b = bucket.max(MIN_BUCKET);
    while b > MIN_BUCKET && !fits(b) {
        b -= 1;
    }
    let s = 2f32.powi(b);
    let (w, h) = (
        ((nat[0] * s).ceil() as u32).max(1),
        ((nat[1] * s).ceil() as u32).max(1),
    );
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(w as f32 / nat[0], h as f32 / nat[1]),
        &mut pixmap.as_mut(),
    );
    Some(Raster {
        width: w,
        height: h,
        rgba: pixmap.take(),
    })
}

/// Decodes with the EXIF orientation applied, as a browser's `createImageBitmap` does.
pub(crate) fn decode_oriented(bytes: &[u8]) -> Option<DynamicImage> {
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    // Damaged metadata shouldn't cost the picture.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(orientation);
    Some(img)
}

/// Decodes and shrinks an image to at most `MAX_IMAGE_SIDE`, and records its pixel size.
pub fn decode_image(bytes: &[u8], key: u64, sizes: &Sizes) -> Option<Raster> {
    let img = decode_oriented(bytes)?;
    sizes.set(key, [img.width() as f32, img.height() as f32]);
    Some(premultiplied(&img))
}

pub(crate) fn decode_raster(bytes: &[u8]) -> Option<Raster> {
    Some(premultiplied(&decode_oriented(bytes)?))
}

fn premultiplied(img: &DynamicImage) -> Raster {
    let mut rgba = if img.width().max(img.height()) > MAX_IMAGE_SIDE {
        img.resize(MAX_IMAGE_SIDE, MAX_IMAGE_SIDE, FilterType::Triangle)
            .into_rgba8()
    } else {
        img.to_rgba8()
    };
    for px in rgba.pixels_mut() {
        let a = u16::from(px.0[3]);
        for c in &mut px.0[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
    Raster {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    }
}
