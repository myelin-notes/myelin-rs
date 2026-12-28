//! The result through the contract reader, plus what that reader silently leaves out.
use super::{
    Check, Class,
    contract_reader::{self as raw, Block, Canvas, Ink, Item, PageInk},
    source::Source,
    why,
};
use crate::Category;
use std::collections::{HashMap, HashSet};
use yrs::{Any, Array, Map, Out, ReadTxn, Transact};

pub(super) enum Shown<'a> {
    Block(&'a Block),
    Stroke(&'a Ink),
    PageInk(&'a Block, &'a PageInk),
    PdfInk(&'a Block, &'a Ink),
}

/// The stored values of a stroke that the projected view folds away.
#[derive(Default)]
pub(super) struct Stored {
    pub record: Option<raw::Record>,
    pub offset: [f64; 2],
    pub placement: Option<raw::Placement>,
}

pub(super) struct Target<'a> {
    pub canvas: &'a Canvas,
    /// Bottom to top.
    pub order: Vec<u128>,
    pub shown: HashMap<u128, Shown<'a>>,
    pub stored: HashMap<u128, Stored>,
}

pub(super) fn read<'a>(check: &mut Check, bytes: &[u8], canvas: &'a Canvas) -> Target<'a> {
    check.eq(None, "layer count", canvas.layers.len() == 1);
    check.eq(None, "unresolved ink", canvas.fallback.is_empty());
    let mut blocks = HashMap::new();
    let mut ink = HashMap::new();
    for layer in &canvas.layers {
        check.eq(None, "layer locked", !layer.locked);
        check.eq(None, "layer hidden", layer.visible);
        for item in &layer.items {
            if let Item::Block(b) = item {
                blocks.insert(b.id, &**b);
            }
        }
    }
    for b in blocks.values() {
        for i in &b.ink {
            ink.insert(i.ink.id, Shown::PageInk(b, i));
        }
    }
    for (frame, i) in &canvas.pdf_ink {
        if let Some(b) = blocks.get(frame) {
            ink.insert(i.id, Shown::PdfInk(b, i));
        }
    }
    let mut target = Target {
        canvas,
        order: Vec::new(),
        shown: HashMap::new(),
        stored: HashMap::new(),
    };
    for item in canvas.layers.iter().flat_map(|l| &l.items) {
        let (id, shown) = match item {
            Item::Block(b) => (b.id, Some(Shown::Block(b))),
            Item::Stroke(s) => (s.id, Some(Shown::Stroke(s))),
            Item::Attached(id) => (*id, ink.remove(id)),
        };
        let Some(shown) = shown else {
            check.eq(Some(id), "attached ink", false);
            continue;
        };
        target.order.push(id);
        let new = target.shown.insert(id, shown).is_none();
        check.eq(Some(id), "repeated id", new);
    }
    check.eq(None, "attached ink", ink.is_empty());
    stored(check, bytes, &mut target);
    target
}

/// Counts what is stored against what shows, so nothing hides from the comparison.
fn stored(check: &mut Check, bytes: &[u8], target: &mut Target) {
    let Some(doc) = raw::open(bytes) else { return };
    let t = doc.transact();
    fn child<T: ReadTxn>(m: &yrs::MapRef, t: &T, k: &str) -> Option<yrs::MapRef> {
        match m.get(t, k)? {
            Out::YMap(m) => Some(m),
            _ => None,
        }
    }
    let Some(buckets) = t.get_map("buckets") else {
        return;
    };
    let (mut blocks, mut strokes) = (HashSet::new(), HashSet::new());
    let mut hidden = false;
    let mut extra = t.get_map("destinations").is_some_and(|m| m.len(&t) > 0);
    for (_, bucket) in buckets.iter(&t) {
        let Out::YMap(bucket) = bucket else {
            hidden = true;
            continue;
        };
        for name in ["strokeCuts", "strokeGeometry"] {
            extra |= child(&bucket, &t, name).is_some_and(|m| m.len(&t) > 0);
        }
        for (key, value) in child(&bucket, &t, "blocks").iter().flat_map(|m| m.iter(&t)) {
            let id = raw::id_of(key);
            hidden |= id.is_none_or(|id| !blocks.insert(id));
            let (Some(id), Out::YMap(block)) = (id, value) else {
                continue;
            };
            let nodes = child(&block, &t, "nodes").map_or(0, |n| n.len(&t) as usize);
            if let Some(Shown::Block(b)) = target.shown.get(&id)
                && b.kind == "page"
            {
                check.eq(Some(id), "hidden page node", nodes == b.nodes.len());
            }
        }
        let Some(Out::YArray(array)) = bucket.get(&t, "strokes") else {
            continue;
        };
        for value in array.iter(&t) {
            let Out::Any(Any::Buffer(b)) = value else {
                hidden = true;
                continue;
            };
            // Placement markers are 33 bytes that start with 1; strokes start with their UUID.
            if b.len() == 33 && b[0] == 1 || b.len() <= 16 {
                hidden |= b.len() <= 16;
                continue;
            }
            let id = u128::from_be_bytes(b[..16].try_into().unwrap());
            hidden |= !strokes.insert(id);
            target.stored.entry(id).or_default().record = raw::record(&b[16..]);
        }
        for (key, value) in child(&bucket, &t, "strokeOffsets")
            .iter()
            .flat_map(|m| m.iter(&t))
        {
            if let (Some(id), Out::Any(Any::Buffer(b))) = (raw::id_of(key), value)
                && b.len() == 8
            {
                let part = |at: usize| {
                    f64::from(f32::from_le_bytes(b[at..at + 4].try_into().unwrap()))
                };
                target.stored.entry(id).or_default().offset = [part(0), part(4)];
            }
        }
        for (key, value) in child(&bucket, &t, "inkPlacement")
            .iter()
            .flat_map(|m| m.iter(&t))
        {
            if let (Some(id), Out::Any(Any::Buffer(b))) = (raw::id_of(key), value) {
                target.stored.entry(id).or_default().placement = raw::placement(&b);
            }
        }
    }
    let ink = target
        .shown
        .values()
        .filter(|s| !matches!(s, Shown::Block(_)))
        .count();
    hidden |= blocks.len() != target.shown.len() - ink || strokes.len() != ink;
    check.eq(None, "hidden object", !hidden);
    check.eq(None, "unexpected register", !extra);
}

/// Compares the id sets and the order. The value is true for elements to compare.
pub(super) fn identify(
    check: &mut Check,
    source: &Source,
    target: &Target,
    skips: &HashMap<Option<u128>, Category>,
) -> Vec<bool> {
    let mut paired = HashSet::new();
    let mut present = Vec::with_capacity(source.elements.len());
    for e in &source.elements {
        let shown = e.id.is_some_and(|id| target.shown.contains_key(&id));
        present.push(shown);
        if shown {
            paired.extend(e.id);
        } else {
            // Leaving out a stroke with no points, or an image whose file never decoded, loses
            // nothing, but still needs its note.
            let empty = match e.kind {
                0 => matches!(e.any("points"), Some(Any::Array(p)) if p.is_empty()),
                2 => e.any("imageData").is_none() && e.num("naturalWidth") == Some(0.),
                _ => false,
            };
            let class = match skips.get(&e.id) {
                Some(_) if empty => Class::Approved,
                Some(note) => why(*note),
                None => Class::Unexpected,
            };
            check.push(e.id, "element missing", class);
        }
    }
    for id in &target.order {
        if !paired.contains(id) {
            check.eq(Some(*id), "element added", false);
        }
    }
    let rank: HashMap<u128, usize> = target
        .order
        .iter()
        .enumerate()
        .map(|(i, id)| (*id, i))
        .collect();
    let ranks: Vec<(u128, usize)> = source
        .elements
        .iter()
        .filter_map(|e| {
            let id = e.id?;
            Some((id, *rank.get(&id)?))
        })
        .collect();
    for id in out_of_order(&ranks) {
        check.eq(Some(id), "paint order", false);
    }
    present
}

/// The ids outside a longest increasing run of ranks.
fn out_of_order(ranks: &[(u128, usize)]) -> Vec<u128> {
    let mut tails: Vec<usize> = Vec::new();
    let mut before = vec![None; ranks.len()];
    for (i, (_, rank)) in ranks.iter().enumerate() {
        let at = tails.partition_point(|&t| ranks[t].1 < *rank);
        before[i] = at.checked_sub(1).map(|a| tails[a]);
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut kept = vec![false; ranks.len()];
    let mut next = tails.last().copied();
    while let Some(i) = next {
        kept[i] = true;
        next = before[i];
    }
    ranks
        .iter()
        .zip(kept)
        .filter(|(_, kept)| !kept)
        .map(|(r, _)| r.0)
        .collect()
}
