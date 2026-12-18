use std::{collections::HashMap, sync::Arc};

use base64::Engine as _;
use gpui::{Image, ImageFormat, RenderImage, SvgRenderer};
use myelin_core::code::{RICH_MIMES, RunItem, TABLE_MIME, Table};
use serde_json::Value;

use super::{
    card::{LINE_H, Row},
    html::{FIT_WIDTH, supported},
};

const MARGIN: f32 = 4.0;
const TABLE_FONT: f32 = 11.0;
const TABLE_MAX_H: f32 = 360.0;
pub const TABLE_HEAD_H: f32 = 25.5;
pub const TABLE_ROW_H: f32 = 23.5;
pub const TABLE_NOTE_H: f32 = 24.5;
pub const CELL_PAD: f32 = 16.0;
// gpui rasterizes SVG at twice its size for smoothness.
const SVG_RASTER: f32 = 2.0;

/// The MIME type an item renders as, or `None` when it renders as its text.
pub fn mime(item: &RunItem) -> Option<&'static str> {
    let RunItem::Display { data, .. } = item else {
        return None;
    };
    RICH_MIMES
        .into_iter()
        .filter(|m| supported() || *m != "text/html")
        .find(|m| data.get(*m).is_some_and(|v| !v.is_null()))
}

pub struct TableView {
    pub table: Table,
    pub sort: Option<(usize, bool)>,
    pub order: Vec<usize>,
    pub widths: Vec<f32>,
    pub scroll: [f32; 2],
    /// The scroll limits as of the last layout.
    pub max: [f32; 2],
}

impl TableView {
    /// `adv` is the monospace advance at the output font size.
    pub fn new(table: Table, adv: f32) -> Self {
        let widths = (0..table.columns.len())
            .map(|c| {
                table.col_chars(c) as f32 * adv * TABLE_FONT / super::card::FONT + CELL_PAD
            })
            .collect();
        let order = table.order(None);
        Self {
            table,
            sort: None,
            order,
            widths,
            scroll: [0.0; 2],
            max: [0.0; 2],
        }
    }

    pub fn width(&self) -> f32 {
        self.widths.iter().sum()
    }

    /// Ascending, then descending, then the order sent.
    pub fn cycle(&mut self, col: usize) {
        self.sort = match self.sort {
            Some((c, false)) if c == col => Some((col, true)),
            Some((c, true)) if c == col => None,
            _ => Some((col, false)),
        };
        self.order = self.table.order(self.sort);
    }

    pub fn note(&self) -> bool {
        self.table.total > self.table.rows.len()
    }

    pub fn body_h(&self) -> f32 {
        self.table.rows.len() as f32 * TABLE_ROW_H
            + if self.note() { TABLE_NOTE_H } else { 0.0 }
    }

    pub fn height(&self) -> f32 {
        (TABLE_HEAD_H + self.body_h() + 2.0).min(TABLE_MAX_H)
    }
}

pub enum Media {
    /// `width` is the CSS width at 1x, and `ratio` height over width.
    Image {
        img: Arc<RenderImage>,
        width: f32,
        ratio: f32,
    },
    Table(TableView),
    Html,
    Bad,
}

pub fn image_width(meta: Option<f64>, natural: f32) -> f32 {
    meta.filter(|w| w.is_finite() && *w > 0.0)
        .map_or(natural, |w| w as f32)
}

impl Media {
    pub fn build(item: &RunItem, mime: &str, adv: f32, svg: &SvgRenderer) -> Self {
        let RunItem::Display { data, metadata } = item else {
            return Self::Bad;
        };
        match mime {
            TABLE_MIME => Table::from_item(item)
                .map_or(Self::Bad, |t| Self::Table(TableView::new(t, adv))),
            "text/html" => Self::Html,
            _ => {
                let Some(text) = data.get(mime).and_then(Value::as_str) else {
                    return Self::Bad;
                };
                let decoded = if mime == "image/svg+xml" {
                    svg.render_single_frame(text.as_bytes(), 1.0)
                        .ok()
                        .map(|i| (i, SVG_RASTER))
                } else {
                    let format = if mime == "image/png" {
                        ImageFormat::Png
                    } else {
                        ImageFormat::Jpeg
                    };
                    base64::engine::general_purpose::STANDARD
                        .decode(text.trim())
                        .ok()
                        .and_then(|b| {
                            Image::from_bytes(format, b).to_image_data(svg.clone()).ok()
                        })
                        .map(|i| (i, 1.0))
                };
                let Some((img, scale)) = decoded else {
                    return Self::Bad;
                };
                let px = img.size(0);
                let (w, h) = (px.width.0 as f32 / scale, px.height.0 as f32 / scale);
                if w <= 0.0 || h <= 0.0 {
                    return Self::Bad;
                }
                let meta = metadata
                    .get(mime)
                    .and_then(|m| m.get("width"))
                    .and_then(Value::as_f64);
                Self::Image {
                    img,
                    width: image_width(meta, w),
                    ratio: h / w,
                }
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    Dropped,
    Row(usize),
    Item(usize),
}

pub struct Unit {
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub kind: Kind,
}

pub struct Layout {
    pub units: Vec<Unit>,
    pub height: f32,
    /// The widest fixed-width rich item; text wraps to whatever width the card has, so it contributes 0.
    pub width: f32,
}

/// Stacks the output in a column `avail` wide; rich items keep a 4px margin that collapses against their neighbours'.
/// `media` is keyed by `seq0` plus the item's index, and `html_h` gives a frame's height by the same index.
pub fn layout(
    items: &[RunItem],
    rows: &[Row],
    dropped: bool,
    avail: f32,
    seq0: u64,
    media: &HashMap<u64, Media>,
    html_h: impl Fn(usize) -> f32,
) -> Layout {
    let mut l = Layout {
        units: Vec::new(),
        height: 0.0,
        width: 0.0,
    };
    let mut prev: f32 = 0.0;
    let mut place = |l: &mut Layout, w: f32, h: f32, margin: f32, kind: Kind| {
        l.height += prev.max(margin);
        l.units.push(Unit {
            y: l.height,
            w,
            h,
            kind,
        });
        l.height += h;
        prev = margin;
    };
    if dropped {
        place(&mut l, avail, LINE_H, 0.0, Kind::Dropped);
    }
    let mut r = 0;
    for (i, item) in items.iter().enumerate() {
        while rows.get(r).is_some_and(|row| row.item == i) {
            place(&mut l, avail, LINE_H, 0.0, Kind::Row(r));
            r += 1;
        }
        if mime(item).is_none() {
            continue;
        }
        let m = media.get(&(seq0 + i as u64));
        let (shown, h, natural) = match m {
            Some(Media::Image { width, ratio, .. }) => {
                (width.min(avail), width.min(avail) * ratio, *width)
            }
            Some(Media::Table(t)) => (avail, t.height(), t.width() + 2.0),
            Some(Media::Html) => (avail, html_h(i) + 2.0, FIT_WIDTH),
            _ => (avail, LINE_H, 0.0),
        };
        l.width = l.width.max(natural);
        place(
            &mut l,
            shown,
            h,
            if matches!(m, Some(Media::Bad) | None) {
                0.0
            } else {
                MARGIN
            },
            Kind::Item(i),
        );
    }
    l.height += prev;
    l
}
