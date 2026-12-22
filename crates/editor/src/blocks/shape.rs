use myelin_core::{
    block::{Block, BlockId, BlockKind},
    doc::{Document, ElementHandle},
    shape::Shape,
    stroke::{self, P3},
    transform::Affine,
};

use crate::render::FillVertex;

/// A shape point being dragged: the uncommitted result, so moves never write the document.
pub(crate) struct PointDrag {
    pub id: BlockId,
    index: usize,
    base: (Shape, [f32; 4]),
    pub to: (Shape, [f32; 4]),
    /// A just-snapped rect or ellipse grows its box from the opposite corner instead of editing points.
    snapped: bool,
    /// The block's transform at grab; points are edited in its layout space.
    affine: Option<Affine>,
}

impl PointDrag {
    pub fn grab(
        id: BlockId,
        shape: Shape,
        rect: [f32; 4],
        affine: Option<Affine>,
        world: [f32; 2],
        reach: f32,
    ) -> Option<Self> {
        let dist = |p: &[f32; 2]| {
            let [x, y] = affine.map_or(*p, |a| a.apply(*p));
            (world[0] - x).hypot(world[1] - y)
        };
        let points = shape.vertices(rect);
        let (index, _) = points
            .iter()
            .enumerate()
            .filter(|(_, p)| dist(p) <= reach)
            .min_by(|a, b| dist(a.1).total_cmp(&dist(b.1)))?;
        Some(Self {
            id,
            index,
            base: (shape, rect),
            to: (shape, rect),
            snapped: false,
            affine,
        })
    }

    /// Continues the pen's hold-to-snap stroke by dragging the shape's handle nearest `pen`.
    pub fn snap(id: BlockId, shape: Shape, rect: [f32; 4], pen: [f32; 2]) -> Self {
        let handles = if shape.is_box() {
            Shape::box_corners(rect).to_vec()
        } else {
            shape.vertices(rect)
        };
        let dist = |p: &[f32; 2]| (pen[0] - p[0]).hypot(pen[1] - p[1]);
        let index = (0..handles.len())
            .min_by(|&a, &b| dist(&handles[a]).total_cmp(&dist(&handles[b])))
            .unwrap_or(0);
        Self {
            id,
            index,
            base: (shape, rect),
            to: (shape, rect),
            snapped: shape.is_box(),
            affine: None,
        }
    }

    pub fn to(&mut self, world: [f32; 2]) {
        let world = match self.affine {
            Some(affine) => match affine.inverse() {
                Some(inverse) => inverse.apply(world),
                None => return,
            },
            None => world,
        };
        if self.snapped {
            self.to = (
                self.base.0,
                Shape::drag_corner(self.base.1, self.index, world),
            );
        } else if let Some((shape, rect)) =
            self.base.0.move_vertex(self.base.1, self.index, world)
        {
            // The rect's corner is the transform's pivot, so moving it moves through the transform.
            let [x, y, ..] = self.base.1;
            let [dx, dy] = self.affine.map_or([rect[0] - x, rect[1] - y], |a| {
                a.vector([rect[0] - x, rect[1] - y])
            });
            self.to = (shape, [x + dx, y + dy, rect[2], rect[3]]);
        }
    }

    pub fn commit(self, doc: &mut Document) {
        if self.to != self.base {
            update(doc, self.id, |shape, _| *shape = self.to.0);
            doc.set_rect(&ElementHandle::Block(self.id), self.to.1);
        }
    }
}

pub fn of(doc: &Document, e: &ElementHandle) -> Option<Shape> {
    let ElementHandle::Block(id) = e else {
        return None;
    };
    match doc.find_block(*id) {
        Some((
            _,
            Block {
                kind: BlockKind::Shape { shape, .. },
                ..
            },
        )) => Some(*shape),
        _ => None,
    }
}

/// Rewrites a shape block's geometry and fill, leaving its pen settings.
pub fn update(doc: &mut Document, id: BlockId, f: impl FnOnce(&mut Shape, &mut bool)) {
    if let Some((
        _,
        Block {
            kind: kind @ BlockKind::Shape { .. },
            ..
        },
    )) = doc.find_block(id)
    {
        let mut kind = kind.clone();
        if let BlockKind::Shape { shape, filled, .. } = &mut kind {
            f(shape, filled);
        }
        doc.set_kind(id, kind);
    }
}

/// Draws a shape block into the ink stage, so it layers with the ink and follows the live geometry of any drag.
pub(crate) fn draw(
    b: &Block,
    (shape, rect): (Shape, [f32; 4]),
    (emin, emax): ([f32; 2], [f32; 2]),
    colors: &[[f32; 4]; 256],
    scratch: &mut Vec<[f32; 2]>,
    anchored: &mut Vec<[u32; 2]>,
    fills: &mut Vec<FillVertex>,
) {
    let BlockKind::Shape {
        color,
        size,
        dashed,
        filled,
        ..
    } = &b.kind
    else {
        return;
    };
    let r = size / 2.0;
    if rect[0] - r > emax[0]
        || rect[1] - r > emax[1]
        || rect[0] + rect[2] + r < emin[0]
        || rect[1] + rect[3] + r < emin[1]
    {
        return;
    }
    let idx = u8::try_from(*color).unwrap_or(0);
    if *filled {
        scratch.clear();
        fill(&shape, rect, scratch);
        let c = colors[idx as usize];
        fills.extend(scratch.iter().map(|&pos| FillVertex { pos, color: c }));
    }
    outline(&shape, rect, *size, *dashed, idx, anchored);
}

/// Ink records for the outline of `shape` at `rect`: the stroke engine draws it, round-capped and dashed like a pen stroke.
pub fn outline(
    shape: &Shape,
    rect: [f32; 4],
    size: f32,
    dashed: bool,
    color: u8,
    out: &mut Vec<[u32; 2]>,
) {
    let mut pts: Vec<P3> = shape
        .path(rect)
        .into_iter()
        .map(|[x, y]| [x, y, size / 2.0])
        .collect();
    if shape.closed() {
        pts.push(pts[0]);
    }
    let runs = if dashed {
        let (on, off) = stroke::dash_pattern(size);
        stroke::dash(&pts, on, off)
    } else {
        pts.iter().enumerate().map(|(i, &p)| (p, i > 0)).collect()
    };
    if matches!(shape, Shape::Ellipse) {
        return out.extend(stroke::pack_dashed(&runs, color));
    }
    // The ink shader splines through every point, which bows polygon edges; restart the stroke at each corner so edges stay straight.
    let mut split = Vec::with_capacity(runs.len() * 2);
    for (i, &(p, cont)) in runs.iter().enumerate() {
        split.push((p, cont));
        if cont && runs.get(i + 1).is_some_and(|n| n.1) {
            split.push((p, false));
        }
    }
    out.extend(stroke::pack_dashed(&split, color));
}

/// Triangle-list vertices covering the inside of a closed `shape` at `rect`.
pub fn fill(shape: &Shape, rect: [f32; 4], out: &mut Vec<[f32; 2]>) {
    if !shape.closed() {
        return;
    }
    let path = shape.path(rect);
    if matches!(shape, Shape::Quad(_)) {
        return ear_clip(&path, out);
    }
    // Everything else is convex, so a fan from the first vertex covers it.
    for w in path[1..].windows(2) {
        out.extend([path[0], w[0], w[1]]);
    }
}

fn cross(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0])
}

// shortcut: O(n²) and gives up on self-intersecting outlines (leaves them partly unfilled); fine for quads, use a real tessellator for larger polygons.
fn ear_clip(poly: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
    let mut idx: Vec<usize> = (0..poly.len()).collect();
    let area: f32 = (0..poly.len())
        .map(|i| {
            poly[i][0] * poly[(i + 1) % poly.len()][1]
                - poly[(i + 1) % poly.len()][0] * poly[i][1]
        })
        .sum();
    if area < 0.0 {
        idx.reverse();
    }
    while idx.len() > 3 {
        let m = idx.len();
        let ear = (0..m).find(|&i| {
            let (a, b, c) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let [pa, pb, pc] = [poly[a], poly[b], poly[c]];
            cross(pa, pb, pc) > 0.0
                && !idx.iter().filter(|&&j| ![a, b, c].contains(&j)).any(|&j| {
                    let p = poly[j];
                    cross(pa, pb, p) >= 0.0
                        && cross(pb, pc, p) >= 0.0
                        && cross(pc, pa, p) >= 0.0
                })
        });
        let Some(i) = ear else { return };
        out.extend([
            poly[idx[(i + m - 1) % m]],
            poly[idx[i]],
            poly[idx[(i + 1) % m]],
        ]);
        idx.remove(i);
    }
    if idx.len() == 3 {
        out.extend(idx.iter().map(|&i| poly[i]));
    }
}
