use std::{collections::HashMap, sync::Arc};

use image::{ExtendedColorType, ImageEncoder, ImageFormat, codecs::png::PngEncoder};
use krilla::{
    Data, Document,
    color::rgb,
    geom::{PathBuilder, Point, Size, Transform},
    image::Image,
    num::NormalizedF32,
    page::PageSettings,
    paint::Fill,
    surface::Surface,
    text::{Font, Tag, TextDirection},
};
use usvg::fontdb::{Family, Query, Stretch, Style as FontStyle, Weight};

use super::{
    export::{Item, Sheet},
    layout::ObjKind,
    para::{Para, Widget},
    widget::{self, Sizes, Source},
};
use crate::blocks::latex;

/// Raster scale of math and diagrams, in pixels per CSS px: 3 is 288 dpi on paper.
const RASTER: f32 = 3.0;

pub enum Picture {
    Png(Vec<u8>),
    Jpeg(Arc<[u8]>),
}

pub type Pictures = HashMap<ObjKind, Picture>;

/// What a page needs drawn as pictures; image bytes are resolved up front because blobs live in the document.
pub enum Job {
    Math {
        src: String,
        display: bool,
    },
    Mermaid(String),
    Image {
        src: String,
        bytes: Option<Arc<[u8]>>,
    },
}

pub fn jobs(paras: &[Para], blob: impl Fn(&str) -> Option<Arc<[u8]>>) -> Vec<Job> {
    let mut out = Vec::new();
    for p in paras {
        out.extend(p.objects.iter().map(|o| Job::Math {
            src: o.latex.clone(),
            display: false,
        }));
        match &p.widget {
            Some(Widget::Math(src)) => out.push(Job::Math {
                src: src.clone(),
                display: true,
            }),
            Some(Widget::Mermaid(src)) => out.push(Job::Mermaid(src.clone())),
            Some(Widget::Figure { src, .. }) => {
                let bytes = match widget::source(src) {
                    Some(Source::Blob(id)) => blob(id),
                    _ => None,
                };
                out.push(Job::Image {
                    src: src.clone(),
                    bytes,
                });
            }
            None => {}
        }
    }
    out
}

fn png(rgba: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(rgba, w, h, ExtendedColorType::Rgba8)
        .ok()?;
    Some(out)
}

fn unpremultiply(rgba: &mut [u8]) {
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

/// Renders the pictures (and so learns the sizes of diagrams and images, which layout reads). Slow; run it off the main thread. Pictures that fail to render are left out.
pub fn prepare(jobs: Vec<Job>, sizes: &Sizes) -> Pictures {
    let mut out = Pictures::new();
    for job in jobs {
        match job {
            Job::Math { src, display } => {
                let Some(f) = latex::formula(&src, display) else {
                    continue;
                };
                let b = latex::fit_bucket(f.size, RASTER * 1.5, 4096.0);
                let Some(r) = latex::rasterize(&f.list, b) else {
                    continue;
                };
                // The raster is white premultiplied by its alpha; paper wants dark ink under the same alpha.
                let rgba: Vec<u8> = r
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| [26, 26, 26, p[3]])
                    .collect();
                out.extend(
                    png(&rgba, r.width, r.height)
                        .map(|p| (ObjKind::Math { src, display }, Picture::Png(p))),
                );
            }
            Job::Mermaid(src) => {
                let Some(r) = widget::render_mermaid(&src, false, 1, sizes) else {
                    continue;
                };
                let mut rgba = r.rgba;
                unpremultiply(&mut rgba);
                out.extend(
                    png(&rgba, r.width, r.height)
                        .map(|p| (ObjKind::Mermaid(src), Picture::Png(p))),
                );
            }
            Job::Image { src, bytes } => {
                let bytes = bytes.or_else(|| match widget::source(&src) {
                    Some(Source::File(path)) => std::fs::read(path).ok().map(Into::into),
                    _ => None,
                });
                let Some(bytes) = bytes else { continue };
                let Some(r) =
                    widget::decode_image(&bytes, widget::key("image", &src, false), sizes)
                else {
                    continue;
                };
                let pic = if image::guess_format(&bytes).ok() == Some(ImageFormat::Jpeg) {
                    Some(Picture::Jpeg(bytes))
                } else {
                    let mut rgba = r.rgba;
                    unpremultiply(&mut rgba);
                    png(&rgba, r.width, r.height).map(Picture::Png)
                };
                out.extend(pic.map(|p| (ObjKind::Image(src), p)));
            }
        }
    }
    out
}

/// System faces, as the page uses them on screen: the system UI font and a monospace face.
// ponytail: italic and bold use the family's own faces only (no synthetic slant), and glyphs the face lacks draw as missing; bundle faces if exports must match across machines.
#[derive(Default)]
struct Fonts {
    text: HashMap<(bool, bool, bool), Option<Font>>,
    /// Loaded only when a sheet has emoji: the face can be hundreds of megabytes.
    emoji: Option<Option<Font>>,
}

impl Fonts {
    fn emoji(&mut self) -> Option<Font> {
        self.emoji
            .get_or_insert_with(|| {
                let families = ["Apple Color Emoji", "Segoe UI Emoji", "Noto Color Emoji"]
                    .map(Family::Name);
                let db = widget::fonts();
                let id = db.query(&Query {
                    families: &families,
                    ..Query::default()
                })?;
                db.with_face_data(id, |data, index| {
                    Font::new(Data::from(data.to_vec()), index)
                })?
            })
            .clone()
    }

    fn get(&mut self, mono: bool, bold: bool, italic: bool) -> Option<Font> {
        self.text
            .entry((mono, bold, italic))
            .or_insert_with(|| face(mono, bold, italic))
            .clone()
    }
}

fn face(mono: bool, bold: bool, italic: bool) -> Option<Font> {
    let sans = [
        ".SF NS",
        "Helvetica Neue",
        "Segoe UI",
        "Roboto",
        "Arial",
        "Noto Sans",
        "DejaVu Sans",
        "Liberation Sans",
    ]
    .map(Family::Name);
    let fixed = [
        "Menlo",
        "Consolas",
        "DejaVu Sans Mono",
        "Liberation Mono",
        "Noto Sans Mono",
    ]
    .map(Family::Name);
    let mut families: Vec<Family> = if mono { fixed.to_vec() } else { sans.to_vec() };
    families.push(if mono {
        Family::Monospace
    } else {
        Family::SansSerif
    });
    let weight = if bold { 700.0 } else { 400.0 };
    let query = Query {
        families: &families,
        weight: Weight(weight as u16),
        stretch: Stretch::Normal,
        style: if italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        },
    };
    let db = widget::fonts();
    let id = db.query(&query)?;
    db.with_face_data(id, |data, index| {
        Font::new_variable(
            Data::from(data.to_vec()),
            index,
            &[(Tag::new(b"wght"), weight)],
        )
    })?
}

fn fill(color: [u8; 3], alpha: f32) -> Fill {
    Fill {
        paint: rgb::Color::new(color[0], color[1], color[2]).into(),
        opacity: NormalizedF32::new(alpha.clamp(0.0, 1.0)).unwrap_or(NormalizedF32::ONE),
        rule: Default::default(),
    }
}

fn draw(
    surface: &mut Surface,
    fonts: &mut Fonts,
    pictures: &HashMap<ObjKind, Image>,
    item: &Item,
) {
    match item {
        Item::Text {
            x,
            y,
            text,
            size,
            mono,
            bold,
            italic,
            emoji,
            color,
        } => {
            let font = if *emoji {
                fonts.emoji()
            } else {
                fonts.get(*mono, *bold, *italic)
            };
            let Some(font) = font else {
                return;
            };
            surface.set_stroke(None);
            surface.set_fill(Some(fill(*color, 1.0)));
            surface.draw_text(
                Point::from_xy(*x, *y),
                font,
                *size,
                text,
                false,
                TextDirection::Auto,
            );
        }
        Item::Rect {
            rect: [x, y, w, h],
            radius,
            color,
            alpha,
        } => {
            let (r, mut pb) = (radius.min(w / 2.0).min(h / 2.0), PathBuilder::new());
            let (x1, y1) = (x + w, y + h);
            pb.move_to(x + r, *y);
            pb.line_to(x1 - r, *y);
            pb.quad_to(x1, *y, x1, y + r);
            pb.line_to(x1, y1 - r);
            pb.quad_to(x1, y1, x1 - r, y1);
            pb.line_to(x + r, y1);
            pb.quad_to(*x, y1, *x, y1 - r);
            pb.line_to(*x, y + r);
            pb.quad_to(*x, *y, x + r, *y);
            pb.close();
            if let Some(path) = pb.finish() {
                surface.set_stroke(None);
                surface.set_fill(Some(fill(*color, *alpha)));
                surface.draw_path(&path);
            }
        }
        Item::Fill { pts, color, alpha } => {
            let mut pb = PathBuilder::new();
            for (i, p) in pts.iter().enumerate() {
                if i == 0 {
                    pb.move_to(p[0], p[1])
                } else {
                    pb.line_to(p[0], p[1])
                }
            }
            pb.close();
            if let Some(path) = pb.finish() {
                surface.set_stroke(None);
                surface.set_fill(Some(fill(*color, *alpha)));
                surface.draw_path(&path);
            }
        }
        Item::Picture {
            rect: [x, y, w, h],
            kind,
        } => {
            let (Some(image), Some(size)) = (pictures.get(kind), Size::from_wh(*w, *h)) else {
                return;
            };
            surface.push_transform(&Transform::from_translate(*x, *y));
            surface.draw_image(image.clone(), size);
            surface.pop();
        }
    }
}

/// Writes the sheets as a PDF, one page each at true paper size.
pub fn render(sheets: &[Sheet], pictures: &Pictures) -> Result<Vec<u8>, String> {
    let images: HashMap<ObjKind, Image> = pictures
        .iter()
        .filter_map(|(k, p)| {
            let image = match p {
                Picture::Png(b) => Image::from_png(b.clone().into(), true),
                Picture::Jpeg(b) => Image::from_jpeg(b.to_vec().into(), true),
            };
            Some((k.clone(), image.ok()?))
        })
        .collect();
    let mut fonts = Fonts::default();
    let mut doc = Document::new();
    for sheet in sheets {
        let size = Size::from_wh(sheet.size[0], sheet.size[1]).ok_or("invalid page size")?;
        let mut page = doc.start_page_with(PageSettings::new(size));
        let mut surface = page.surface();
        for item in &sheet.items {
            draw(&mut surface, &mut fonts, &images, item);
        }
        surface.finish();
        page.finish();
    }
    doc.finish()
        .map_err(|e| format!("failed to write the PDF: {e:?}"))
}
