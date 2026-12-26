use super::*;

impl Document {
    /// The rendered nib width of pen ink; `None` for anything without one.
    pub fn ink_thickness(&self, element: &ElementHandle) -> Option<f32> {
        match *element {
            ElementHandle::Stroke { layer, index } => self
                .layers
                .iter()
                .find(|l| l.id == layer)?
                .bases
                .thickness(index),
            ElementHandle::Ink { page, id } => self.registered_thickness(page, id),
            ElementHandle::Block(_) => None,
        }
    }

    /// Gives the pen ink among `elements` one rendered nib width, leaving locked ink alone.
    pub fn set_ink_thickness(&mut self, elements: &[ElementHandle], thickness: f32) {
        if !(thickness > 0. && thickness.is_finite()) {
            return;
        }
        let mut strokes: Vec<(LayerId, Vec<u32>)> = Vec::new();
        let mut ink = Vec::new();
        for element in elements {
            match *element {
                ElementHandle::Stroke { layer, index } => {
                    match strokes.iter_mut().find(|s| s.0 == layer) {
                        Some(s) => s.1.push(index),
                        None => strokes.push((layer, vec![index])),
                    }
                }
                ElementHandle::Ink { page, id } if !self.is_locked(element) => {
                    ink.push((page, id));
                }
                _ => {}
            }
        }
        for (layer, mut indices) in strokes {
            indices.sort_unstable();
            self.thicken_strokes(layer, &indices, thickness);
        }
        self.thicken_registered_ink(&ink, thickness);
    }

    /// The angle the ink's own x axis shows at, when its box no longer lies along the world's.
    pub fn ink_turn(&self, element: &ElementHandle) -> Option<f32> {
        let [a, b] = match *element {
            ElementHandle::Stroke { layer, index } => {
                let bases = &self.layers.iter().find(|l| l.id == layer)?.bases;
                let [a, b, ..] = bases.body(index)?.1.style?.map?;
                [a, b]
            }
            ElementHandle::Ink { page, id } => {
                let [a, b, ..] = self.registered_map(page, id).unwrap_or([1., 0., 0., 1.]);
                match self.ink_affine(page, id) {
                    Some(frame) => frame.vector([a, b]),
                    None => [a, b],
                }
            }
            ElementHandle::Block(_) => return None,
        };
        let angle = b.atan2(a);
        // Half a turn leaves the box where it was.
        (angle.sin().abs() > 1e-4).then_some(angle)
    }

    /// How far ink's own two axes have been scaled from how it was drawn.
    pub fn ink_scale(&self, element: &ElementHandle) -> [f32; 2] {
        let map = match *element {
            ElementHandle::Stroke { layer, index } => self
                .layers
                .iter()
                .find(|l| l.id == layer)
                .and_then(|l| Some(l.bases.body(index)?.1.style?.linear())),
            ElementHandle::Ink { page, id } => self.registered_map(page, id),
            ElementHandle::Block(_) => None,
        };
        let [a, b, c, d] = map.unwrap_or([1., 0., 0., 1.]);
        [a.hypot(b), c.hypot(d)]
    }

    /// Whether `point` is within `tolerance` of a free stroke, dash gaps included; `solid_ink` is its anchored counterpart.
    pub fn stroke_hits(
        &self,
        layer: LayerId,
        index: u32,
        point: [f32; 2],
        tolerance: f32,
    ) -> bool {
        self.layers
            .iter()
            .find(|l| l.id == layer)
            .and_then(|l| l.bases.solid(index))
            .is_some_and(|geometry| geometry.hits(point, tolerance))
    }

    /// The style and input samples retained with a stroke's immutable backing.
    pub fn stroke_source(
        &self,
        layer: LayerId,
        index: u32,
    ) -> Option<(stroke::Style, Vec<stroke::InputSample>)> {
        let bases = &self.layers.iter().find(|l| l.id == layer)?.bases;
        let (id, base) = bases.get(index)?;
        // Where a resize or rotation has put them.
        let moved = bases
            .edits
            .get(&id)
            .and_then(|e| e.geometry.as_deref())
            .and_then(|r| stroke::resampled(r, base));
        let body = stroke::Body::parse(moved.as_deref().unwrap_or(base))?;
        Some((body.style?, body.samples()?))
    }
}
