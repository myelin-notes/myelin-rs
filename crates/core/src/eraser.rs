use crate::{
    block::{BlockId, BlockKind, Id},
    doc::{Document, ElementHandle, LayerId},
    stroke,
    transform::Affine,
};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum EraserMode {
    /// Deletes whatever the circle touches.
    #[default]
    Stroke,
    /// Cuts strokes and shapes at the circle's edge.
    Precise,
}

fn near(b: &[f32; 4], c: [f32; 2], r: f32) -> bool {
    c[0] >= b[0] - r && c[0] <= b[2] + r && c[1] >= b[1] - r && c[1] <= b[3] + r
}

/// Circles in the layout space of a transformed frame; empty when it has collapsed.
/// A stretched frame makes them ellipses, taken here as circles of the same area.
fn within_frame(
    affine: Option<Affine>,
    circles: &[([f32; 2], f32)],
) -> Cow<'_, [([f32; 2], f32)]> {
    let Some(affine) = affine else {
        return circles.into();
    };
    let Some(inverse) = affine.inverse() else {
        return Cow::default();
    };
    let [sx, sy] = inverse.stretch();
    let k = (sx * sy).sqrt();
    circles
        .iter()
        .map(|&(c, r)| (inverse.apply(c), r * k))
        .collect()
}

/// The transformed blocks. Looked up once per ink, and almost always empty.
fn transforms(doc: &Document) -> HashMap<BlockId, Affine> {
    let blocks = doc.layers().iter().flat_map(|l| doc.blocks(l.id));
    blocks.filter_map(|b| Some((b.id, b.affine()?))).collect()
}

/// Cuts anchored ink, the ink of each transformed frame in that frame's own space.
fn cut_inks(
    doc: &mut Document,
    frames: &HashMap<BlockId, Affine>,
    inks: &[(BlockId, Id)],
    circles: &[([f32; 2], f32)],
) {
    let (turned, plain): (Vec<_>, Vec<_>) = inks
        .iter()
        .copied()
        .partition(|(page, _)| frames.contains_key(page));
    doc.cut_registered_inks(&plain, circles);
    for ink in turned {
        let circles = within_frame(frames.get(&ink.0).copied(), circles);
        doc.cut_registered_inks(&[ink], &circles);
    }
}

/// Outline records as the shape's transform shows them.
fn shown(records: Vec<[u32; 2]>, affine: Option<Affine>) -> Vec<[u32; 2]> {
    let Some(affine) = affine else {
        return records;
    };
    let [sx, sy] = affine.stretch();
    let k = (sx * sy).sqrt();
    records
        .iter()
        .map(|w| {
            let (p, color, cont) = stroke::unpack(*w);
            let [x, y] = affine.apply([p[0], p[1]]);
            stroke::pack([x, y, p[2] * k], color, cont)
        })
        .collect()
}

/// Erases inside `circles` (world centre, world radius) in every layer that is shown and not locked.
pub fn erase(doc: &mut Document, circles: &[([f32; 2], f32)], mode: EraserMode) {
    // Attached shapes and their frames, replaced last so these circles don't cut the pieces again.
    let mut held: Vec<(BlockId, BlockId, Runs)> = Vec::new();
    let layers: Vec<LayerId> = doc
        .layers()
        .iter()
        .filter(|l| l.visible && !doc.layer_locked(l.id))
        .map(|l| l.id)
        .collect();
    for layer in layers {
        let mut removed = BTreeSet::new();
        let mut added: Runs = Vec::new();
        let mut gone: Vec<BlockId> = Vec::new();
        if mode == EraserMode::Precise {
            doc.cut_strokes(layer, circles);
        }
        for &(c, r) in circles {
            if mode == EraserMode::Stroke {
                let Some(l) = doc.layers().iter().find(|l| l.id == layer) else {
                    return;
                };
                for (i, b) in l.stroke_bounds().iter().enumerate() {
                    let i = i as u32;
                    if !removed.contains(&i)
                        && near(b, c, r)
                        && !doc.is_locked(&ElementHandle::Stroke { layer, index: i })
                        && doc.stroke_hits(layer, i, c, r)
                    {
                        removed.insert(i);
                    }
                }
            }
            // Shape outlines cut earlier in this batch have yet to enter the document.
            recut(&mut added, c, r);
            for (_, _, runs) in &mut held {
                recut(runs, c, r);
            }
            for b in doc.blocks(layer) {
                let BlockKind::Shape {
                    shape,
                    color,
                    size,
                    dashed,
                    ..
                } = &b.kind
                else {
                    continue;
                };
                if gone.contains(&b.id)
                    || held.iter().any(|(shape, ..)| *shape == b.id)
                    || !b.contains(c, r)
                    || doc.is_locked(&ElementHandle::Block(b.id))
                {
                    continue;
                }
                let frame = (mode == EraserMode::Precise)
                    .then(|| doc.pieces_frame(layer, b))
                    .flatten();
                // The pieces would be that frame's ink, so its lock holds them.
                if frame.is_some_and(|f| doc.is_locked(&ElementHandle::Block(f))) {
                    continue;
                }
                gone.push(b.id);
                if mode == EraserMode::Precise {
                    let mut records = Vec::new();
                    shape.outline(
                        b.rect,
                        *size,
                        *dashed,
                        u8::try_from(*color).unwrap_or(0),
                        &mut records,
                    );
                    let records = shown(records, b.affine());
                    let runs = stroke::erase_runs(&records, c, r).unwrap_or(vec![records]);
                    match frame {
                        Some(frame) => held.push((b.id, frame, runs)),
                        None => added.extend(runs),
                    }
                }
            }
        }
        if !removed.is_empty() || !added.is_empty() {
            let removed: Vec<u32> = removed.into_iter().collect();
            doc.replace_strokes(layer, &removed, &added);
        }
        gone.retain(|id| !held.iter().any(|(shape, ..)| shape == id));
        doc.remove_blocks(&gone);
        erase_ink(doc, layer, circles, mode);
    }

    let frames = transforms(doc);
    let (mut cut, mut gone) = (Vec::new(), Vec::new());
    for ink in doc.pdf_ink().into_iter().chain(doc.fallback_ink()) {
        let handle = ElementHandle::Ink {
            page: ink.page,
            id: ink.id,
        };
        let visible = doc
            .layers()
            .iter()
            .any(|layer| layer.id == ink.layer && layer.visible);
        let bounds = ink.bounds;
        if !visible || doc.is_locked(&handle) {
            continue;
        }
        let affine = frames.get(&ink.page).copied();
        let bounds = affine.and_then(Affine::inverse).map_or(bounds, |inverse| {
            let [x, y, w, h] = inverse.bounds([
                bounds[0],
                bounds[1],
                bounds[2] - bounds[0],
                bounds[3] - bounds[1],
            ]);
            [x, y, x + w, y + h]
        });
        let circles = &*within_frame(affine, circles);
        if !circles
            .iter()
            .any(|&(center, radius)| near(&bounds, center, radius))
        {
            continue;
        }
        match mode {
            EraserMode::Precise => cut.push((ink.page, ink.id)),
            EraserMode::Stroke => {
                if doc.solid_ink(ink.page, ink.id).is_some_and(|solid| {
                    circles
                        .iter()
                        .any(|&(center, radius)| solid.hits(center, radius))
                }) {
                    gone.push((ink.page, ink.id));
                }
            }
        }
    }
    cut_inks(doc, &frames, &cut, circles);
    doc.remove_inks(&gone);
    for (shape, frame, mut runs) in held {
        if let Some(into) = doc.frame_affine(frame).and_then(Affine::inverse) {
            runs = runs.into_iter().map(|r| shown(r, Some(into))).collect();
        }
        doc.replace_block_with_ink(shape, &runs);
    }
}

type Runs = Vec<Vec<[u32; 2]>>;

fn recut(runs: &mut Runs, c: [f32; 2], r: f32) {
    *runs = std::mem::take(runs)
        .into_iter()
        .flat_map(|f| {
            match near(&stroke::bounds(&f), c, r)
                .then(|| stroke::erase_runs(&f, c, r))
                .flatten()
            {
                Some(cut) => cut,
                None => vec![f],
            }
        })
        .collect();
}

/// Ink hung in the layer's pages: bounds are relative to the page and the ink's origin, so circles are moved into that space.
fn erase_ink(
    doc: &mut Document,
    layer: LayerId,
    circles: &[([f32; 2], f32)],
    mode: EraserMode,
) {
    let frames = transforms(doc);
    let mut cuts = Vec::new();
    for b in doc.blocks(layer) {
        let BlockKind::Page(p) = &b.kind else {
            continue;
        };
        for ink in &p.ink {
            if doc.is_locked(&ElementHandle::Ink {
                page: b.id,
                id: ink.id,
            }) {
                continue;
            }
            let o = doc.origin(ink.id);
            let at = [b.rect[0] + o[0], b.rect[1] + o[1]];
            let circles = &*within_frame(b.affine(), circles);
            let reaches = circles
                .iter()
                .any(|&(c, r)| near(&ink.bounds, [c[0] - at[0], c[1] - at[1]], r));
            // Anchored ink is tested on its solid centreline, like free ink.
            if reaches
                && doc.solid_ink(b.id, ink.id).is_some_and(|solid| {
                    mode == EraserMode::Precise
                        || circles.iter().any(|&(c, r)| solid.hits(c, r))
                })
            {
                cuts.push((b.id, ink.id));
            }
        }
    }
    if mode == EraserMode::Stroke {
        doc.remove_inks(&cuts);
    } else {
        cut_inks(doc, &frames, &cuts, circles);
    }
}
