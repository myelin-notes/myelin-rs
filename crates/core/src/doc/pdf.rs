use super::*;

pub(super) const PAGE_TEXT: &str = "pdfPageText";
const FILE_NAME: &str = "pdfFileName";

impl Document {
    fn pdf_record(&self, id: BlockId) -> Option<MapRef> {
        let (layer, block) = self.find_block(id)?;
        if !matches!(block.kind, BlockKind::Pdf { .. }) {
            return None;
        }
        self.block_map(layer, id)
    }

    pub fn pdf_file_name(&self, id: BlockId) -> Option<String> {
        let record = self.pdf_record(id)?;
        block::string(record.get(&self.doc.transact(), FILE_NAME))
    }

    pub fn set_pdf_file_name(&mut self, id: BlockId, name: &str) -> bool {
        let Some(record) = self.pdf_record(id) else {
            return false;
        };
        if self.is_locked(&ElementHandle::Block(id)) {
            return false;
        }
        let mut txn = self.doc.transact_mut_with(LOCAL);
        record.insert(&mut txn, FILE_NAME, name);
        true
    }

    /// Captured text belongs to an original-page UUID. A replaced source
    /// invalidates old page IDs, including those from extraction work in flight.
    pub fn set_pdf_extracted_text(&mut self, id: BlockId, pages: &[(Id, String)]) -> bool {
        let (Some(record), Some(originals)) =
            (self.pdf_record(id), self.pdf_original_pages(id))
        else {
            return false;
        };
        let mut originals: HashSet<_> = originals.into_iter().map(|page| page.id).collect();
        if pages.is_empty() || !pages.iter().all(|(page, _)| originals.remove(page)) {
            return false;
        }
        let mut txn = self.doc.transact_mut_with(LAYOUT);
        let text = match record.get(&txn, PAGE_TEXT) {
            Some(Out::YMap(map)) => map,
            _ => record.insert(&mut txn, PAGE_TEXT, MapPrelim::default()),
        };
        for (page, value) in pages {
            text.insert(&mut txn, page.to_string(), value.as_str());
        }
        true
    }

    pub fn pdf_extracted_text(&self, id: BlockId, page: Id) -> Option<String> {
        if !self
            .pdf_original_pages(id)?
            .iter()
            .any(|original| original.id == page)
        {
            return None;
        }
        let record = self.pdf_record(id)?;
        let txn = self.doc.transact();
        let Some(Out::YMap(text)) = record.get(&txn, PAGE_TEXT) else {
            return None;
        };
        block::string(text.get(&txn, &page.to_string()))
    }
}

pub(super) const ORDER: &str = "pdfOrder";
const MARKERS: &str = "markers";
const ACTIVE: &str = "active";
const REMOVED: &str = "removed";
const BLANKS: &str = "blanks";

pub(super) fn order_prelim() -> MapPrelim {
    MapPrelim::from_iter([
        (MARKERS, In::from(ArrayPrelim::default())),
        (ACTIVE, In::from(MapPrelim::default())),
        (REMOVED, In::from(MapPrelim::default())),
        (BLANKS, In::from(MapPrelim::default())),
    ])
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PdfPageSource {
    Original(u32),
    Blank,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PdfPage {
    pub id: Id,
    pub source: PdfPageSource,
    pub size: [f32; 2],
}

impl From<block::PdfOriginalPage> for PdfPage {
    fn from(page: block::PdfOriginalPage) -> Self {
        Self {
            id: page.id,
            source: PdfPageSource::Original(page.source_index),
            size: page.size,
        }
    }
}

struct PdfOrder {
    markers: ArrayRef,
    active: MapRef,
    removed: MapRef,
    blanks: MapRef,
}

#[derive(Clone, Copy)]
struct PageMarker {
    placement: Marker,
    before_original: Option<Id>,
}

impl PageMarker {
    fn decode(at: u32, value: &Out) -> Option<Self> {
        let Out::Any(Any::Buffer(bytes)) = value else {
            return None;
        };
        let (marker, before) = bytes.split_first_chunk::<33>()?;
        let before: [u8; 16] = before.try_into().ok()?;
        Some(Self {
            placement: Marker::decode(at, marker)?,
            before_original: Id::from_bytes(before),
        })
    }

    fn write(self, txn: &mut TransactionMut, order: &PdfOrder, value: Any) {
        let Any::Buffer(marker) = value else {
            unreachable!()
        };
        let mut bytes = Vec::with_capacity(49);
        bytes.extend_from_slice(&marker);
        bytes.extend_from_slice(
            self.before_original
                .as_ref()
                .map_or(&[0; 16], |id| id.as_bytes()),
        );
        order.active.insert(
            txn,
            self.placement.id.to_string(),
            self.placement.token_bytes(),
        );
        order
            .markers
            .insert(txn, self.placement.at, Any::Buffer(bytes.into()));
    }
}

struct ProjectedPage {
    page: PdfPage,
    marker: Option<PageMarker>,
}

impl PdfOrder {
    fn read(txn: &impl ReadTxn, record: &MapRef) -> Option<Self> {
        let Out::YMap(order) = record.get(txn, ORDER)? else {
            return None;
        };
        let Out::YArray(markers) = order.get(txn, MARKERS)? else {
            return None;
        };
        let get = |key| match order.get(txn, key)? {
            Out::YMap(map) => Some(map),
            _ => None,
        };
        Some(Self {
            markers,
            active: get(ACTIVE)?,
            removed: get(REMOVED)?,
            blanks: get(BLANKS)?,
        })
    }

    fn project(
        &self,
        txn: &impl ReadTxn,
        originals: Vec<block::PdfOriginalPage>,
        generation: Id,
    ) -> Vec<ProjectedPage> {
        let original_ids: HashSet<_> = originals.iter().map(|page| page.id).collect();
        let omitted = |id: Id| {
            matches!(
                self.removed.get(txn, &id.to_string()),
                Some(Out::Any(Any::Bool(true)))
            )
        };
        let mut live: HashMap<_, _> = originals
            .iter()
            .copied()
            .filter(|page| !omitted(page.id))
            .map(|page| (page.id, PdfPage::from(page)))
            .collect();
        for (key, raw) in self.blanks.iter(txn) {
            let Ok(id) = key.parse::<Id>() else { continue };
            if !original_ids.contains(&id)
                && !omitted(id)
                && let Some(size) = blank_size(raw, generation)
            {
                live.insert(
                    id,
                    PdfPage {
                        id,
                        size,
                        source: PdfPageSource::Blank,
                    },
                );
            }
        }
        let mut gaps: HashMap<Option<Id>, Vec<ProjectedPage>> = HashMap::new();
        for (at, value) in self.markers.iter(txn).enumerate() {
            let Some(marker) = PageMarker::decode(at as u32, &value) else {
                continue;
            };
            let id = marker.placement.id;
            if marker
                .before_original
                .is_some_and(|right| !original_ids.contains(&right))
            {
                continue;
            }
            let Some(Out::Any(Any::Buffer(active))) = self.active.get(txn, &id.to_string())
            else {
                continue;
            };
            if active.as_ref() == marker.placement.token.as_bytes()
                && let Some(page) = live.remove(&id)
            {
                gaps.entry(marker.before_original)
                    .or_default()
                    .push(ProjectedPage {
                        page,
                        marker: Some(marker),
                    });
            }
        }
        let mut pages = Vec::new();
        let first = originals.first().copied();
        for original in originals {
            pages.extend(gaps.remove(&Some(original.id)).into_iter().flatten());
            if let Some(page) = live.remove(&original.id) {
                pages.push(ProjectedPage { page, marker: None });
            }
        }
        pages.extend(gaps.remove(&None).into_iter().flatten());
        // Concurrent removals can take every page; the first original stands in.
        if pages.is_empty()
            && let Some(first) = first
        {
            pages.push(ProjectedPage {
                page: first.into(),
                marker: None,
            });
        }
        pages
    }

    fn forget_markers(&self, txn: &mut TransactionMut, id: Id) {
        let observed: Vec<_> = self
            .markers
            .iter(txn)
            .enumerate()
            .filter_map(|(at, value)| PageMarker::decode(at as u32, &value))
            .filter(|marker| marker.placement.id == id)
            .map(|marker| marker.placement.at)
            .collect();
        for at in observed.into_iter().rev() {
            self.markers.remove(txn, at);
        }
    }

    fn place(&self, txn: &mut TransactionMut, id: Id, before: Option<&ProjectedPage>) {
        let (at, gap) = match before {
            Some(ProjectedPage {
                marker: Some(marker),
                ..
            }) => (marker.placement.at, marker.before_original),
            Some(ProjectedPage { page, marker: None }) => {
                (self.markers.len(txn), Some(page.id))
            }
            None => (self.markers.len(txn), None),
        };
        let (placement, bytes) = Marker::new(at, id);
        PageMarker {
            placement,
            before_original: gap,
        }
        .write(txn, self, bytes);
    }
}

fn blank_size(raw: Out, generation: Id) -> Option<[f32; 2]> {
    let Out::Any(Any::Buffer(bytes)) = raw else {
        return None;
    };
    let (source, packed) = bytes.split_first_chunk::<16>()?;
    if source != generation.as_bytes() || packed.len() != 8 {
        return None;
    }
    let size = [
        f32::from_le_bytes(packed[..4].try_into().ok()?),
        f32::from_le_bytes(packed[4..].try_into().ok()?),
    ];
    size.iter()
        .all(|v| v.is_finite() && *v > 0.)
        .then_some(size)
}

/// Page rects and scale per frame, computed once per read pass.
#[derive(Default)]
pub(super) struct PdfRects(HashMap<BlockId, Option<(f32, HashMap<Id, [f32; 4]>)>>);

pub const PDF_PAGE_GAP: f32 = 40.0;
/// Absent, or any other value, stacks the pages vertically.
const PAGE_LAYOUT: &str = "pdfLayout";
const HORIZONTAL: &str = "horizontal";

/// Points to world: `rect[2]` spans the widest source page, so editing or laying out pages never rescales them.
pub fn pdf_page_scale(originals: &[[f32; 2]], rect: [f32; 4]) -> f32 {
    let width = originals.iter().map(|p| p[0]).fold(0., f32::max);
    if width > 0. { rect[2] / width } else { 1. }
}

/// Page rects from the top-left of their bounds, each centred across the stacking axis.
pub fn pdf_page_rects(
    sizes: &[[f32; 2]],
    at: [f32; 2],
    scale: f32,
    horizontal: bool,
) -> Vec<[f32; 4]> {
    let cross = usize::from(horizontal);
    let main = 1 - cross;
    let across = sizes.iter().map(|p| p[cross]).fold(0., f32::max);
    let mut along = 0.;
    sizes
        .iter()
        .map(|size| {
            let mut local = [0.; 2];
            local[main] = along;
            local[cross] = (across - size[cross]) / 2.;
            along += size[main] + PDF_PAGE_GAP;
            [
                at[0] + local[0] * scale,
                at[1] + local[1] * scale,
                size[0] * scale,
                size[1] * scale,
            ]
        })
        .collect()
}

/// A PDF's visible pages placed in the world.
pub struct PdfFrame {
    pub pages: Vec<PdfPage>,
    pub rects: Vec<[f32; 4]>,
    pub scale: f32,
    pub horizontal: bool,
}

impl PdfFrame {
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let mut rects = self.rects.iter();
        let &[x, y, w, h] = rects.next()?;
        let [x0, y0, x1, y1] = rects.fold([x, y, x + w, y + h], |b, &[x, y, w, h]| {
            [b[0].min(x), b[1].min(y), b[2].max(x + w), b[3].max(y + h)]
        });
        let size = [x1 - x0, y1 - y0];
        size.iter()
            .all(|v| v.is_finite() && *v > 0.)
            .then_some([x0, y0, size[0], size[1]])
    }
}

impl Document {
    /// World bounds of the current pages at the supplied PDF placement.
    pub fn pdf_display_rect(&self, frame: BlockId, rect: [f32; 4]) -> Option<[f32; 4]> {
        self.pdf_frame(frame, rect)?.bounds()
    }

    pub fn pdf_frame(&self, frame: BlockId, rect: [f32; 4]) -> Option<PdfFrame> {
        let record = self.pdf_record(frame)?;
        Self::pdf_frame_in(&self.doc.transact(), &record, rect)
    }

    pub(super) fn pdf_frame_in(
        txn: &impl ReadTxn,
        record: &MapRef,
        rect: [f32; 4],
    ) -> Option<PdfFrame> {
        let pages = Self::read_pdf_pages(txn, record)?;
        let (_, originals) = block::read_pdf_source(record.get(txn, "pdfSource")?)?;
        let originals: Vec<_> = originals.iter().map(|p| p.size).collect();
        let scale = pdf_page_scale(&originals, rect);
        if !(scale.is_finite() && scale > 0.) {
            return None;
        }
        let horizontal = Self::pdf_horizontal_in(txn, record);
        let sizes: Vec<_> = pages.iter().map(|p| p.size).collect();
        let rects = pdf_page_rects(&sizes, [rect[0], rect[1]], scale, horizontal);
        Some(PdfFrame {
            pages,
            rects,
            scale,
            horizontal,
        })
    }

    fn pdf_horizontal_in(txn: &impl ReadTxn, record: &MapRef) -> bool {
        block::string(record.get(txn, PAGE_LAYOUT)).as_deref() == Some(HORIZONTAL)
    }

    pub fn pdf_horizontal(&self, id: BlockId) -> bool {
        self.pdf_record(id)
            .is_some_and(|record| Self::pdf_horizontal_in(&self.doc.transact(), &record))
    }

    /// Applies a change to a PDF's page order or layout, which moves what is attached to it.
    fn repaged(&mut self) {
        self.blocks_rev += 1;
        self.project_pending();
        self.relocate();
    }

    /// Lays the pages out in a row or a column; true when it changed.
    pub fn set_pdf_horizontal(&mut self, id: BlockId, horizontal: bool) -> bool {
        let Some(record) = self.pdf_record(id) else {
            return false;
        };
        if self.is_locked(&ElementHandle::Block(id)) || self.pdf_horizontal(id) == horizontal {
            return false;
        }
        let mut txn = self.doc.transact_mut_with(LOCAL);
        if horizontal {
            record.insert(&mut txn, PAGE_LAYOUT, HORIZONTAL);
        } else {
            record.remove(&mut txn, PAGE_LAYOUT);
        }
        drop(txn);
        self.repaged();
        true
    }

    pub fn pdf_page_rect(&self, frame: BlockId, page: Id) -> Option<([f32; 4], f32)> {
        self.pdf_page_rect_in(&self.doc.transact(), frame, page, &mut PdfRects::default())
    }

    pub(super) fn pdf_page_rect_in(
        &self,
        txn: &impl ReadTxn,
        frame: BlockId,
        page: Id,
        memo: &mut PdfRects,
    ) -> Option<([f32; 4], f32)> {
        let (scale, rects) = memo
            .0
            .entry(frame)
            .or_insert_with(|| self.read_page_rects(txn, frame))
            .as_ref()?;
        let rect = *rects.get(&page)?;
        rect.iter().all(|v| v.is_finite()).then_some((rect, *scale))
    }

    fn read_page_rects(
        &self,
        txn: &impl ReadTxn,
        frame: BlockId,
    ) -> Option<(f32, HashMap<Id, [f32; 4]>)> {
        let (layer, block) = self.find_block(frame)?;
        if !matches!(block.kind, BlockKind::Pdf { .. }) {
            return None;
        }
        let rect = block.rect;
        let Out::YMap(bucket) = self
            .buckets
            .get(txn, &self.owner(layer, frame).to_string())?
        else {
            return None;
        };
        let Out::YMap(blocks) = bucket.get(txn, "blocks")? else {
            return None;
        };
        let Out::YMap(record) = blocks.get(txn, &frame.to_string())? else {
            return None;
        };
        let frame = Self::pdf_frame_in(txn, &record, rect)?;
        let rects = frame.pages.iter().map(|p| p.id).zip(frame.rects);
        Some((frame.scale, rects.collect()))
    }
}

impl Document {
    /// Visible PDF pages in display order. Original source indices never change.
    pub fn pdf_pages(&self, id: BlockId) -> Option<Vec<PdfPage>> {
        let record = self.pdf_record(id)?;
        Self::read_pdf_pages(&self.doc.transact(), &record)
    }

    fn read_pdf_pages(txn: &impl ReadTxn, record: &MapRef) -> Option<Vec<PdfPage>> {
        let (_, originals) = block::read_pdf_source(record.get(txn, "pdfSource")?)?;
        let Some(generation) = originals.first().map(|page| page.id) else {
            return Some(Vec::new());
        };
        let Some(order) = PdfOrder::read(txn, record) else {
            return Some(originals.into_iter().map(PdfPage::from).collect());
        };
        Some(
            order
                .project(txn, originals, generation)
                .into_iter()
                .map(|entry| entry.page)
                .collect(),
        )
    }

    /// Inserts a blank before the page at `index`, or at the end when `index` equals the page count.
    pub fn insert_pdf_blank(
        &mut self,
        id: BlockId,
        index: usize,
        size: [f32; 2],
    ) -> Option<Id> {
        if self.is_locked(&ElementHandle::Block(id))
            || size.iter().any(|v| !v.is_finite() || *v <= 0.)
        {
            return None;
        }
        let record = self.pdf_record(id)?;
        let mut txn = self.doc.transact_mut_with(LOCAL);
        let (_, originals) = block::read_pdf_source(record.get(&txn, "pdfSource")?)?;
        let generation = originals.first()?.id;
        let order = PdfOrder::read(&txn, &record)?;
        let pages = order.project(&txn, originals, generation);
        if index > pages.len() {
            return None;
        }
        let page = Id::new();
        let mut packed = generation.as_bytes().to_vec();
        packed.extend(size.into_iter().flat_map(f32::to_le_bytes));
        order
            .blanks
            .insert(&mut txn, page.to_string(), Any::Buffer(packed.into()));
        order.place(&mut txn, page, pages.get(index));
        // A stand-in page would vanish once another page exists.
        if let [only] = pages.as_slice() {
            order.removed.remove(&mut txn, &only.page.id.to_string());
        }
        drop(txn);
        self.repaged();
        Some(page)
    }

    /// Moves a page to its final display index.
    pub fn move_pdf_page(&mut self, id: BlockId, page: Id, index: usize) -> bool {
        let Some(record) = self.pdf_record(id) else {
            return false;
        };
        if self.is_locked(&ElementHandle::Block(id)) {
            return false;
        }
        let mut txn = self.doc.transact_mut_with(LOCAL);
        let Some((_, originals)) = record
            .get(&txn, "pdfSource")
            .and_then(block::read_pdf_source)
        else {
            return false;
        };
        let Some(order) = PdfOrder::read(&txn, &record) else {
            return false;
        };
        let Some(generation) = originals.first().map(|page| page.id) else {
            return false;
        };
        let pages = order.project(&txn, originals.clone(), generation);
        let Some(from) = pages.iter().position(|entry| entry.page.id == page) else {
            return false;
        };
        if from == index || index >= pages.len() {
            return false;
        }
        order.forget_markers(&mut txn, page);
        // Positions in the shared marker sequence shift when the old record is removed.
        let pages = order.project(&txn, originals, generation);
        let before = pages
            .iter()
            .filter(|entry| entry.page.id != page)
            .nth(index);
        order.place(&mut txn, page, before);
        drop(txn);
        self.repaged();
        true
    }

    /// Removes an original or blank from display. Original source indices remain addressable.
    pub fn remove_pdf_page(&mut self, id: BlockId, page: Id) -> bool {
        let Some(record) = self.pdf_record(id) else {
            return false;
        };
        if self.is_locked(&ElementHandle::Block(id)) {
            return false;
        }
        let baked = self.bake_pdf_fallbacks(id, page);
        let mut txn = self
            .doc
            .transact_mut_with(if baked.is_empty() { LOCAL } else { CUT });
        let Some((_, originals)) = record
            .get(&txn, "pdfSource")
            .and_then(block::read_pdf_source)
        else {
            return false;
        };
        let Some(order) = PdfOrder::read(&txn, &record) else {
            return false;
        };
        let Some(generation) = originals.first().map(|page| page.id) else {
            return false;
        };
        let pages = order.project(&txn, originals, generation);
        if pages.len() <= 1 {
            return false;
        }
        let Some(entry) = pages.iter().find(|entry| entry.page.id == page) else {
            return false;
        };
        let key = page.to_string();
        match entry.page.source {
            PdfPageSource::Original(_) => {
                order.removed.insert(&mut txn, key.clone(), true);
            }
            PdfPageSource::Blank => {
                order.blanks.remove(&mut txn, &key);
            }
        }
        order.active.remove(&mut txn, &key);
        order.forget_markers(&mut txn, page);
        self.write_baked(&mut txn, baked);
        drop(txn);
        self.blocks_rev += 1;
        self.project_pending();
        // Ink on the removed page now resolves to nothing.
        self.hang_ink(None, None);
        self.relocate();
        true
    }
}
