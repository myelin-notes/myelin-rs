use std::{ops::Range, rc::Rc, sync::Arc};

use gpui::{
    Bounds, CaretMovement, CaretPosition, LineLayout, Pixels, PlatformTextLayout, Point,
    ShapedTextLayout, SharedString, Size, TextMovement, TextSelectionKind, VisualDirection,
    point, px, size,
};
use gpui_elements::editable_text::DocumentProvider;
use myelin_core::{doc::TextFace, node::Marks};

use super::{super::page::shape_document, LINE_HEIGHT, box_runs};

/// The box's own wrapped layout as the input's document, so its caret and hit tests sit on the drawn glyphs.
pub(super) fn document(
    face: TextFace,
    runs: Vec<(String, Marks)>,
    font_size: f32,
    w: f32,
    zoom: f32,
) -> DocumentProvider {
    Rc::new(move |text, window| {
        let line_h = font_size * LINE_HEIGHT;
        // The typed text can be a frame ahead of the stored runs.
        let styled = if runs.iter().map(|(s, _)| s.len()).sum::<usize>() == text.len() {
            box_runs(&face, &runs)
        } else {
            box_runs(&face, &[(text.to_owned(), Marks::default())])
        };
        let system = window.text_system();
        let mut shaped = system
            .shape_text(SharedString::default(), px(font_size), &[], None, None)
            .expect("empty text shapes");
        let Some((inner, lines)) =
            shape_document(system, text, &styled, font_size, line_h, w.max(1.0))
        else {
            return (shaped, size(px(w * zoom), px(line_h * zoom)));
        };
        let (mut tops, mut y) = (Vec::new(), 0.0);
        for h in lines.iter().map(|l| l.h) {
            tops.push((y, h));
            y += h;
        }
        if tops.is_empty() {
            tops.push((0.0, line_h));
            y = line_h;
        }
        let natural = size(px(w * zoom), px(y * zoom));
        let rows = Rows {
            inner: inner.platform_layout.clone(),
            tops,
            unit: px(line_h),
            zoom,
        };
        let layout = Arc::new(LineLayout {
            font_size: inner.font_size,
            width: inner.width * zoom,
            ascent: inner.ascent * zoom,
            descent: inner.descent * zoom,
            visual_lines: Default::default(),
            paint_fragments: Vec::new(),
            len: inner.len,
            platform_layout: Arc::new(rows),
        });
        shaped.text = SharedString::from(text.to_owned());
        *shaped = Arc::new(ShapedTextLayout {
            layout,
            wrap_width: Some(natural.width),
        });
        (shaped, natural)
    })
}

/// The shaper answers in rows of one height, in world units; this puts each row where the box draws it, in screen pixels.
#[derive(Debug)]
struct Rows {
    inner: Arc<dyn PlatformTextLayout>,
    /// Each row's top and height.
    tops: Vec<(f32, f32)>,
    /// The row height asked of `inner`.
    unit: Pixels,
    zoom: f32,
}

impl Rows {
    fn inward(&self, p: Point<Pixels>) -> Point<Pixels> {
        let (x, y) = (p.x.as_f32() / self.zoom, p.y.as_f32() / self.zoom);
        let row = if y < 0.0 {
            -1.0
        } else {
            self.tops.partition_point(|(top, h)| top + h <= y) as f32
        };
        point(px(x), self.unit * (row + 0.5))
    }

    fn outward(&self, r: Bounds<Pixels>) -> Bounds<Pixels> {
        let row = (r.origin.y.as_f32() / self.unit.as_f32()).round() as usize;
        let (top, h) = self.tops[row.min(self.tops.len() - 1)];
        Bounds::new(
            point(r.origin.x * self.zoom, px(top * self.zoom)),
            size(r.size.width * self.zoom, px(h * self.zoom)),
        )
    }
}

impl PlatformTextLayout for Rows {
    fn len(&self) -> usize {
        self.inner.len()
    }

    fn line_count(&self) -> usize {
        self.inner.line_count()
    }

    fn size(&self) -> Size<Pixels> {
        let s = self.inner.size();
        let h = self.tops.last().map_or(0.0, |(top, h)| top + h);
        size(s.width * self.zoom, px(h * self.zoom))
    }

    fn byte_index_from_pixel_point(&self, p: Point<Pixels>, _: Pixels) -> Result<usize, usize> {
        self.inner
            .byte_index_from_pixel_point(self.inward(p), self.unit)
    }

    fn caret_from_pixel_point(
        &self,
        p: Point<Pixels>,
        _: Pixels,
    ) -> Result<CaretPosition, CaretPosition> {
        self.inner.caret_from_pixel_point(self.inward(p), self.unit)
    }

    fn caret_bounds(&self, caret: CaretPosition, _: Pixels) -> Option<Bounds<Pixels>> {
        let r = self.inner.caret_bounds(caret, self.unit)?;
        Some(self.outward(r))
    }

    fn normalized_caret(&self, caret: CaretPosition) -> CaretPosition {
        self.inner.normalized_caret(caret)
    }

    fn adjacent_visual_caret(
        &self,
        caret: CaretPosition,
        direction: VisualDirection,
    ) -> Option<CaretPosition> {
        self.inner.adjacent_visual_caret(caret, direction)
    }

    fn selection_bounds(&self, range: Range<usize>, _: Pixels) -> Vec<Bounds<Pixels>> {
        let rects = self.inner.selection_bounds(range, self.unit);
        rects.into_iter().map(|r| self.outward(r)).collect()
    }

    fn logical_cluster_before(&self, caret: CaretPosition) -> Option<Range<usize>> {
        self.inner.logical_cluster_before(caret)
    }

    fn logical_cluster_after(&self, caret: CaretPosition) -> Option<Range<usize>> {
        self.inner.logical_cluster_after(caret)
    }

    fn caret_movement(
        &self,
        caret: CaretPosition,
        movement: TextMovement,
        x: Option<Pixels>,
    ) -> CaretMovement {
        // The kept column is in the shaper's own units, and only comes back to it.
        self.inner.caret_movement(caret, movement, x)
    }

    fn selection_from_pixel_point(
        &self,
        p: Point<Pixels>,
        _: Pixels,
        kind: TextSelectionKind,
    ) -> Range<usize> {
        self.inner
            .selection_from_pixel_point(self.inward(p), self.unit, kind)
    }
}
