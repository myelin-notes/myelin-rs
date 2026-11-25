//! COLRv1 paint graphs, which Swash cannot draw, painted with tiny-skia.

use anyhow::{Context as _, Result, anyhow};
use skrifa::{
    FontRef, GlyphId, MetadataProvider as _,
    color::{Brush, ColorPainter, ColorStop, CompositeMode, Extend, Transform as ColrTransform},
    instance::{LocationRef, NormalizedCoord, Size},
    outline::{DrawSettings, OutlinePen},
    raw::{TableProvider as _, types::BoundingBox},
};
use tiny_skia::{
    BlendMode, Color, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder,
    Pixmap, PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode, SweepGradient, Transform,
};

/// A painted glyph: premultiplied RGBA rows, `left`/`top` relative to the pen position (y up).
pub(crate) struct ColrV1Image {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Paints `glyph_id` at `pixel_size`, shifted right/down by `offset` pixels. `None` if not COLRv1
/// or empty.
pub(crate) fn paint(
    font: &FontRef<'_>,
    glyph_id: u32,
    coords: &[NormalizedCoord],
    pixel_size: f32,
    offset: (f32, f32),
    foreground: [u8; 4],
) -> Result<Option<ColrV1Image>> {
    let gid = GlyphId::new(glyph_id);
    let location = LocationRef::new(coords);
    let Some(glyph) = font
        .color_glyphs()
        .get_with_format(gid, skrifa::color::ColorGlyphFormat::ColrV1)
    else {
        return Ok(None);
    };

    let bounds = match glyph.bounding_box(location, Size::new(pixel_size)) {
        Some(bounds) => bounds,
        // Fonts without a ClipList: assume the glyph fits the em box.
        None => {
            let metrics = font.metrics(Size::new(pixel_size), location);
            let advance = font
                .glyph_metrics(Size::new(pixel_size), location)
                .advance_width(gid)
                .unwrap_or(pixel_size);
            BoundingBox {
                x_min: 0.0,
                y_min: metrics.descent,
                x_max: advance,
                y_max: metrics.ascent,
            }
        }
    };

    let left = (bounds.x_min + offset.0).floor() as i32;
    let right = (bounds.x_max + offset.0).ceil() as i32;
    let top = (bounds.y_max - offset.1).ceil() as i32;
    let bottom = (bounds.y_min - offset.1).floor() as i32;
    let (width, height) = ((right - left) as u32, (top - bottom) as u32);
    let Some(pixmap) = Pixmap::new(width, height) else {
        return Ok(None);
    };

    let upem = f32::from(font.head().context("missing head table")?.units_per_em());
    let scale = pixel_size / upem;
    // Font units (y up) to pixmap pixels (y down).
    let base = Transform::from_row(
        scale,
        0.0,
        0.0,
        -scale,
        offset.0 - left as f32,
        top as f32 + offset.1,
    );

    let palette = font
        .color_palettes()
        .get(0)
        .map(|palette| palette.colors().to_vec())
        .unwrap_or_default();

    let mut painter = Painter {
        font,
        coords,
        palette,
        foreground,
        layers: vec![pixmap],
        transforms: vec![base],
        clips: vec![None],
    };
    glyph
        .paint(location, &mut painter)
        .map_err(|error| anyhow!("cannot paint COLRv1 glyph: {error}"))?;

    let pixmap = painter.layers.swap_remove(0);
    Ok(Some(ColrV1Image {
        left,
        top,
        width,
        height,
        rgba: pixmap.take(),
    }))
}

struct Painter<'a> {
    font: &'a FontRef<'a>,
    coords: &'a [NormalizedCoord],
    palette: Vec<skrifa::color::Color>,
    foreground: [u8; 4],
    layers: Vec<Pixmap>,
    transforms: Vec<Transform>,
    clips: Vec<Option<Mask>>,
}

impl Painter<'_> {
    fn transform(&self) -> Transform {
        *self.transforms.last().unwrap()
    }

    fn color(&self, palette_index: u16, alpha: f32) -> Color {
        let [r, g, b, a] = match self.palette.get(usize::from(palette_index)) {
            Some(c) if palette_index != u16::MAX => [c.red, c.green, c.blue, c.alpha],
            _ => self.foreground,
        };
        let mut color = Color::from_rgba8(r, g, b, a);
        color.apply_opacity(alpha);
        color
    }

    fn stops(&self, stops: &[ColorStop]) -> Vec<GradientStop> {
        stops
            .iter()
            .map(|stop| GradientStop::new(stop.offset, self.color(stop.palette_index, stop.alpha)))
            .collect()
    }

    fn push_clip_path(&mut self, path: Option<Path>) {
        let (width, height) = {
            let layer = self.layers.last().unwrap();
            (layer.width(), layer.height())
        };
        let mut mask = match self.clips.last().unwrap() {
            Some(mask) => mask.clone(),
            None => {
                let mut mask = Mask::new(width, height).unwrap();
                mask.data_mut().fill(255);
                mask
            }
        };
        match path {
            Some(path) => mask.intersect_path(&path, FillRule::Winding, true, self.transform()),
            None => mask.data_mut().fill(0),
        }
        self.clips.push(Some(mask));
    }
}

impl ColorPainter for Painter<'_> {
    fn push_transform(&mut self, t: ColrTransform) {
        let t = Transform::from_row(t.xx, t.yx, t.xy, t.yy, t.dx, t.dy);
        self.transforms.push(self.transform().pre_concat(t));
    }

    fn pop_transform(&mut self) {
        self.transforms.pop();
    }

    fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
        let mut pen = SkiaPen(PathBuilder::new());
        if let Some(outline) = self.font.outline_glyphs().get(glyph_id) {
            let settings = DrawSettings::unhinted(Size::unscaled(), self.coords);
            if outline.draw(settings, &mut pen).is_err() {
                pen.0.clear();
            }
        }
        self.push_clip_path(pen.0.finish());
    }

    fn push_clip_box(&mut self, b: BoundingBox<f32>) {
        let rect = Rect::from_ltrb(b.x_min, b.y_min, b.x_max, b.y_max);
        self.push_clip_path(rect.map(PathBuilder::from_rect));
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let transform = self.transform();
        let shader = match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => Some(Shader::SolidColor(self.color(palette_index, alpha))),
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => LinearGradient::new(
                Point::from_xy(p0.x, p0.y),
                Point::from_xy(p1.x, p1.y),
                self.stops(color_stops),
                spread(extend),
                transform,
            ),
            // shortcut: negative radii (from stop normalization) are clamped to 0 rather than
            // truncating the color line; upgrade if a font shows artifacts there.
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => RadialGradient::new(
                Point::from_xy(c0.x, c0.y),
                r0.max(0.0),
                Point::from_xy(c1.x, c1.y),
                r1.max(0.0),
                self.stops(color_stops),
                spread(extend),
                transform,
            ),
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => SweepGradient::new(
                Point::from_xy(c0.x, c0.y),
                start_angle,
                end_angle,
                self.stops(color_stops),
                spread(extend),
                transform,
            ),
        };
        // Degenerate gradients (zero length, one stop handled by tiny-skia) draw nothing.
        let Some(shader) = shader else { return };

        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        let layer = self.layers.last_mut().unwrap();
        let rect = Rect::from_xywh(0.0, 0.0, layer.width() as f32, layer.height() as f32).unwrap();
        layer.fill_rect(
            rect,
            &paint,
            Transform::identity(),
            self.clips.last().unwrap().as_ref(),
        );
    }

    fn push_layer(&mut self, _mode: CompositeMode) {
        let layer = self.layers.last().unwrap();
        self.layers
            .push(Pixmap::new(layer.width(), layer.height()).unwrap());
    }

    fn pop_layer_with_mode(&mut self, mode: CompositeMode) {
        let Some(layer) = self.layers.pop() else {
            return;
        };
        let paint = PixmapPaint {
            blend_mode: blend(mode),
            ..PixmapPaint::default()
        };
        if let Some(parent) = self.layers.last_mut() {
            parent.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), None);
        }
    }
}

struct SkiaPen(PathBuilder);

impl OutlinePen for SkiaPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.quad_to(cx, cy, x, y);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }

    fn close(&mut self) {
        self.0.close();
    }
}

fn spread(extend: Extend) -> SpreadMode {
    match extend {
        Extend::Repeat => SpreadMode::Repeat,
        Extend::Reflect => SpreadMode::Reflect,
        _ => SpreadMode::Pad,
    }
}

fn blend(mode: CompositeMode) -> BlendMode {
    use CompositeMode as C;
    match mode {
        C::Clear => BlendMode::Clear,
        C::Src => BlendMode::Source,
        C::Dest => BlendMode::Destination,
        C::DestOver => BlendMode::DestinationOver,
        C::SrcIn => BlendMode::SourceIn,
        C::DestIn => BlendMode::DestinationIn,
        C::SrcOut => BlendMode::SourceOut,
        C::DestOut => BlendMode::DestinationOut,
        C::SrcAtop => BlendMode::SourceAtop,
        C::DestAtop => BlendMode::DestinationAtop,
        C::Xor => BlendMode::Xor,
        C::Plus => BlendMode::Plus,
        C::Screen => BlendMode::Screen,
        C::Overlay => BlendMode::Overlay,
        C::Darken => BlendMode::Darken,
        C::Lighten => BlendMode::Lighten,
        C::ColorDodge => BlendMode::ColorDodge,
        C::ColorBurn => BlendMode::ColorBurn,
        C::HardLight => BlendMode::HardLight,
        C::SoftLight => BlendMode::SoftLight,
        C::Difference => BlendMode::Difference,
        C::Exclusion => BlendMode::Exclusion,
        C::Multiply => BlendMode::Multiply,
        C::HslHue => BlendMode::Hue,
        C::HslSaturation => BlendMode::Saturation,
        C::HslColor => BlendMode::Color,
        C::HslLuminosity => BlendMode::Luminosity,
        _ => BlendMode::SourceOver,
    }
}
