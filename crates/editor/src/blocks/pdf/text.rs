use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

use hayro::{
    hayro_interpret::{
        BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
        InterpreterCache, InterpreterSettings, RenderContent, SoftMask,
        font::{Glyph, GlyphRun},
        hayro_cmap::BfString,
        interpret_page,
        util::TransformExt,
    },
    hayro_syntax::Pdf,
    kurbo::{BezPath, Point, Rect, Vec2},
};

/// Plain text per source page; `None` for a file that does not parse.
pub fn page_texts(bytes: &Arc<[u8]>) -> Option<Vec<String>> {
    catch_unwind(AssertUnwindSafe(|| {
        let pdf = Pdf::new(Arc::new(bytes.clone())).ok()?;
        let cache = InterpreterCache::new();
        let pages = pdf.pages().iter().map(|page| {
            let (w, h) = page.render_dimensions();
            let mut context = Context::new(
                page.initial_transform(true).to_kurbo(),
                Rect::new(0.0, 0.0, w.into(), h.into()),
                &cache,
                page.xref(),
                InterpreterSettings {
                    render_content: RenderContent::PAGE,
                    ..Default::default()
                },
            );
            let mut text = Text::default();
            interpret_page(page, &mut context, &mut text);
            text.out
        });
        Some(pages.collect())
    }))
    .ok()
    .flatten()
}

/// Where the last glyph ended, its writing direction and em size, in page points.
#[derive(Default)]
struct Text {
    out: String,
    last: Option<(Point, Vec2, f64)>,
}

impl Text {
    // Stands in for pdf.js's text layout: a line break on a new baseline, a space over a visible gap.
    fn glyph(&mut self, start: Point, end: Point, dir: Vec2, em: f64, text: &str) {
        if let Some((at, dir, em)) = self.last {
            let gap = start - at;
            let (along, across) = (gap.dot(dir), gap.cross(dir).abs());
            if across > em * 0.5 || along < -em {
                if !self.out.is_empty() && !self.out.ends_with('\n') {
                    self.out.push('\n');
                }
            } else if along > em * 0.15
                && !self.out.ends_with(char::is_whitespace)
                && !text.starts_with(char::is_whitespace)
            {
                self.out.push(' ');
            }
        }
        for c in text.chars().filter(|c| !c.is_control()) {
            // pdf.js expands the Latin ligatures.
            match c {
                '\u{fb00}' => self.out.push_str("ff"),
                '\u{fb01}' => self.out.push_str("fi"),
                '\u{fb02}' => self.out.push_str("fl"),
                '\u{fb03}' => self.out.push_str("ffi"),
                '\u{fb04}' => self.out.push_str("ffl"),
                '\u{fb05}' | '\u{fb06}' => self.out.push_str("st"),
                c => self.out.push(c),
            }
        }
        self.last = Some((end, dir, em));
    }
}

impl<'a> Device<'a> for Text {
    fn draw_glyph_run(
        &mut self,
        run: &GlyphRun<'_, 'a>,
        props: DrawProps<'a>,
        mode: &DrawMode,
    ) {
        // Fill-and-stroke text arrives twice.
        if matches!(mode, DrawMode::Stroke(_))
            && self.last.is_some_and(|(at, ..)| {
                run.glyphs().last().is_some_and(|g| {
                    let advance = advance(g);
                    (props.transform * g.transform() * Point::new(advance, 0.0)).distance(at)
                        < 1e-3
                })
            })
        {
            return;
        }
        for glyph in run.glyphs() {
            let m = props.transform * glyph.transform();
            let start = m * Point::ZERO;
            let (x, y) = (m * Point::new(1000.0, 0.0), m * Point::new(0.0, 1000.0));
            let (x, em) = (x - start, (y - start).hypot());
            if !(x.hypot() > 0.0 && em.is_finite()) {
                continue;
            }
            let text = match glyph.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => continue,
            };
            let end = m * Point::new(advance(glyph), 0.0);
            self.glyph(start, end, x.normalize(), em, &text);
        }
    }

    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

/// In the glyph's own thousandths of an em.
fn advance(glyph: &Glyph<'_>) -> f64 {
    match glyph {
        Glyph::Outline(g) => g.advance_width(),
        Glyph::Type3(g) => g.advance_width(),
    }
    .map_or(0.0, f64::from)
}
