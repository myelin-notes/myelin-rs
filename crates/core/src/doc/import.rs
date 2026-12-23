use super::{anchors::SpotTexts, *};
use crate::{
    anchor::{
        BlockAnchor, BlockAnchorTarget, Hang, PageInkPlacement, Placement, PreviousInkLocation,
        SharedGap,
    },
    block::LineSpacing,
    node::{Kind, Marks, NodeData, Prop},
    transform::{self, Affine, Transform},
};

/// An element written under the UUID it already has.
pub struct Import {
    pub id: Id,
    pub place: ImportPlace,
    pub body: ImportBody,
}

/// A page or PDF named here must have been imported by an earlier call.
#[derive(Clone, Debug, PartialEq)]
pub enum ImportPlace {
    Canvas,
    Text {
        page: BlockId,
        at: Hang,
        /// The element's own world position, which its geometry includes.
        from: [f32; 2],
        /// World distance from the place in the text to where that position shows.
        offset: [f32; 2],
        space_before: f32,
        makes_space: bool,
        shared: Option<SharedGap>,
    },
    /// The geometry is where the element shows now.
    Pdf {
        frame: BlockId,
        page: Id,
    },
}

pub enum ImportBody {
    Stroke(stroke::Encoded),
    Block(Box<ImportBlock>),
}

pub struct ImportBlock {
    pub rect: [f32; 4],
    pub kind: BlockKind,
    pub transform: Transform,
    /// A page's content; the nodes in `kind` are ignored.
    pub nodes: Vec<(Id, NodeData, Option<LineSpacing>)>,
    pub face: TextFace,
    /// A text box's marks by byte length.
    pub runs: Vec<(usize, Marks)>,
    /// JSON of a code output's saved run, kept even if it is not a run output core can read.
    pub saved: Option<String>,
    /// The device that may record into an audio block, and the one transcribing it.
    pub creator: Option<String>,
    pub transcriber: Option<String>,
}

impl ImportBlock {
    pub fn new(rect: [f32; 4], kind: BlockKind) -> Self {
        Self {
            rect,
            kind,
            transform: Transform::IDENTITY,
            nodes: Vec::new(),
            face: TextFace::default(),
            runs: Vec::new(),
            saved: None,
            creator: None,
            transcriber: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportError {
    Layer,
    Repeated(Id),
    Frame(Id),
    Anchor(Id),
    Geometry(Id),
    Content(Id),
}

enum Ready {
    Stroke {
        record: Any,
        placement: Option<Any>,
    },
    Block {
        fields: Vec<(&'static str, In)>,
        block: Box<ImportBlock>,
    },
}

struct Hung {
    placement: Placement,
    /// World to the frame's layout.
    into: Option<Affine>,
    from: [f32; 2],
    offset: [f32; 2],
}

impl Hung {
    /// The distance from the anchor at which world point `at` shows, in the frame's layout.
    fn displacement(&self, at: [f32; 2]) -> [f32; 2] {
        let d = std::array::from_fn(|i| self.offset[i] + at[i] - self.from[i]);
        self.into.map_or(d, |into| into.vector(d))
    }
}

impl Document {
    /// Slots for `colors`, recorded at once. A full palette gives the nearest colour it holds.
    pub fn import_colors(&mut self, colors: &[[u8; 4]]) -> Vec<u8> {
        let (slots, entries) = self.adopt_each(colors.iter().copied());
        let mut txn = self.doc.transact_mut_with(CUT);
        entries.iter().for_each(|entry| entry.write(&mut txn));
        slots
    }

    /// Adds `items` on top of `layer`, back to front, in one transaction. Returns the elements that
    /// cannot be stored, which are left out; `Err` when nothing was written.
    pub fn import(
        &mut self,
        layer: LayerId,
        items: Vec<Import>,
    ) -> Result<Vec<ImportError>, ImportError> {
        let map = self.bucket_map(layer).ok_or(ImportError::Layer)?;
        let mut seen: HashSet<Id> =
            (self.layers.iter().flat_map(|l| &l.blocks).map(|b| b.id)).collect();
        let mut ink = HashMap::new();
        let mut pdf_ink = HashMap::new();
        let mut texts = SpotTexts::new();
        let mut ready = Vec::with_capacity(items.len());
        let mut refused = Vec::new();
        for item in items {
            let id = item.id;
            let made = if !seen.insert(id) {
                Err(ImportError::Repeated(id))
            } else {
                match item.body {
                    ImportBody::Stroke(body) => self.ready_stroke(
                        layer,
                        id,
                        item.place,
                        body,
                        &mut texts,
                        &mut ink,
                        &mut pdf_ink,
                    ),
                    ImportBody::Block(block) => {
                        self.ready_block(id, item.place, block, &mut texts)
                    }
                }
            };
            match made {
                Ok(made) => ready.push((id, made)),
                Err(error) => refused.push(error),
            }
        }
        let mut rank = (self.blocks(layer).iter().map(|b| b.order).max())
            .map_or(0, |order| order.saturating_add(1));
        let mut txn = self.doc.transact_mut_with(CUT);
        let child = |txn: &TransactionMut, key| match map.get(txn, key) {
            Some(Out::YMap(child)) => Ok(child),
            _ => Err(ImportError::Layer),
        };
        let Some(Out::YArray(array)) = map.get(&txn, "strokes") else {
            return Err(ImportError::Layer);
        };
        let blocks = child(&txn, "blocks")?;
        let active = child(&txn, placement::ACTIVE)?;
        let register = child(&txn, destinations::INK_PLACEMENT)?;
        let at = array.len(&txn);
        let mut values = Vec::with_capacity(ready.len());
        for (id, item) in ready {
            match item {
                Ready::Stroke { record, placement } => {
                    values.push(record);
                    if let Some(placement) = placement {
                        register.insert(&mut txn, id.to_string(), placement);
                    }
                }
                Ready::Block { mut fields, block } => {
                    fields.push(("order", In::from(Any::from(f64::from(rank)))));
                    rank = rank.saturating_add(1);
                    let row =
                        blocks.insert(&mut txn, id.to_string(), MapPrelim::from_iter(fields));
                    Self::create_shared(&mut txn, &row, &block.kind, &self.peer);
                    Self::fill_block(&mut txn, &row, *block);
                    let (marker, value) = placement::Marker::new(at + values.len() as u32, id);
                    active.insert(&mut txn, id.to_string(), marker.token_bytes());
                    values.push(value);
                }
            }
        }
        array.insert_range(&mut txn, at, values);
        drop(txn);
        self.project_pending();
        self.relocate();
        Ok(refused)
    }

    /// Locks elements of `layer`. Call it last, because no other writer changes a locked element.
    pub fn import_locks(&mut self, layer: LayerId, ids: &[Id]) -> Result<(), ImportError> {
        let map = self.bucket_map(layer).ok_or(ImportError::Layer)?;
        let mut txn = self.doc.transact_mut_with(CUT);
        let Some(Out::YMap(blocks)) = map.get(&txn, "blocks") else {
            return Err(ImportError::Layer);
        };
        for id in ids {
            match blocks.get(&txn, &id.to_string()) {
                Some(Out::YMap(row)) => row.insert(&mut txn, locks::LOCKED, true),
                _ => map.insert(&mut txn, locks::stroke_key(*id), true),
            };
        }
        drop(txn);
        self.project_pending();
        Ok(())
    }

    fn hung(
        &self,
        id: Id,
        place: ImportPlace,
        texts: &mut SpotTexts,
    ) -> Result<(BlockId, Hung), ImportError> {
        let ImportPlace::Text {
            page,
            at,
            from,
            offset,
            space_before,
            makes_space,
            shared,
        } = place
        else {
            unreachable!()
        };
        let (_, frame) = self.find_block(page).ok_or(ImportError::Frame(id))?;
        if !matches!(frame.kind, BlockKind::Page(_)) {
            return Err(ImportError::Frame(id));
        }
        let into = match frame.affine() {
            Some(affine) => Some(affine.inverse().ok_or(ImportError::Frame(id))?),
            None => None,
        };
        let pos = (self.hang_anchor_in(page, at, texts)).ok_or(ImportError::Anchor(id))?;
        if pos.spot.is_some() != at.spot.is_some() {
            return Err(ImportError::Anchor(id));
        }
        let placement = Placement {
            pos,
            space_before,
            makes_space,
            shared: shared.map(Box::new),
        };
        Ok((
            page,
            Hung {
                placement,
                into,
                from,
                offset,
            },
        ))
    }

    fn ready_stroke(
        &self,
        layer: Id,
        id: Id,
        place: ImportPlace,
        stroke::Encoded(mut body): stroke::Encoded,
        texts: &mut SpotTexts,
        // The next order among each page's ink.
        ink: &mut HashMap<BlockId, u32>,
        // Ink on one PDF page has one placement, because its geometry is in world units.
        pdf_ink: &mut HashMap<(BlockId, Id), Any>,
    ) -> Result<Ready, ImportError> {
        let bad = ImportError::Geometry(id);
        let (into, placement) = match place {
            ImportPlace::Canvas => (None, None),
            ImportPlace::Pdf { frame, page } => {
                let into = self.frame_change(None, Some(frame)).ok_or(bad)?;
                let placement = match pdf_ink.get(&(frame, page)) {
                    Some(placement) => placement.clone(),
                    None => {
                        let previous = PreviousInkLocation::Layer(layer);
                        let placement = self
                            .prepare_pdf_ink(frame, page, previous, ([0.; 2], 1.))
                            .ok_or(ImportError::Frame(id))?;
                        pdf_ink.insert((frame, page), placement.clone());
                        placement
                    }
                };
                (into, Some(placement))
            }
            place => {
                let (page, hung) = self.hung(id, place, texts)?;
                let next = ink.entry(page).or_insert_with(|| {
                    page_of(&self.layers, layer, page)
                        .and_then(|page| page.ink.last())
                        .map_or(0, |ink| ink.order.saturating_add(1))
                });
                let order = *next;
                *next = next.saturating_add(1);
                // The mapped geometry is relative to the frame's layout, not to the anchor.
                let origin = hung.into.map_or([0.; 2], |into| into.apply([0.; 2]));
                let displacement = hung.displacement([0.; 2]);
                // Without its page the ink shows around the same point, at the size it has on the page.
                let fallback = match hung.into {
                    None => [0.; 2],
                    Some(into) => {
                        let centre = |body: &[u8]| {
                            let [x0, y0, x1, y1] = stroke::Body::parse(body)?.bounds(None)?;
                            Some([(x0 + x1) / 2., (y0 + y1) / 2.])
                        };
                        let world = centre(&body).ok_or(bad)?;
                        let local = into.record(&body).and_then(|b| centre(&b)).ok_or(bad)?;
                        [world[0] - local[0], world[1] - local[1]]
                    }
                };
                let bytes = PageInkPlacement {
                    page,
                    previous: PreviousInkLocation::Layer(layer),
                    displacement: [displacement[0] - origin[0], displacement[1] - origin[1]],
                    placement: hung.placement,
                    fallback,
                    order,
                    scale: 1.,
                }
                .encode()
                .ok_or(ImportError::Anchor(id))?;
                (hung.into, Some(Any::Buffer(bytes.into())))
            }
        };
        if let Some(into) = into {
            body = into.record(&body).ok_or(bad)?;
        }
        let bounds = stroke::Body::parse(&body).and_then(|body| body.bounds(None));
        if !bounds.is_some_and(|b| b.iter().all(|v| v.is_finite())) {
            return Err(bad);
        }
        Ok(Ready::Stroke {
            record: stroke_blob_bytes(id, &body),
            placement,
        })
    }

    fn ready_block(
        &self,
        id: Id,
        place: ImportPlace,
        mut block: Box<ImportBlock>,
        texts: &mut SpotTexts,
    ) -> Result<Ready, ImportError> {
        if !block::valid_rect(block.rect) {
            return Err(ImportError::Geometry(id));
        }
        // Tauri shows widgets of any size and state, so the limits for new ones do not apply.
        let was = matches!(block.kind, BlockKind::Widget { .. }).then(|| block.kind.clone());
        if !block::admit(&mut block.kind, was.as_ref()) {
            return Err(ImportError::Content(id));
        }
        let anchor = match place {
            ImportPlace::Canvas => None,
            ImportPlace::Pdf { frame, page } => {
                let target = self
                    .pdf_anchor(block.rect, frame, page)
                    .ok_or(ImportError::Frame(id))?;
                Some(BlockAnchor {
                    frame,
                    target: BlockAnchorTarget::Pdf(target),
                    d: target.point,
                    fallback: [block.rect[0], block.rect[1]],
                })
            }
            place => {
                let (frame, hung) = self.hung(id, place, texts)?;
                let at = [block.rect[0], block.rect[1]];
                Some(BlockAnchor {
                    frame,
                    d: hung.displacement(at),
                    fallback: at,
                    target: BlockAnchorTarget::Text(hung.placement),
                })
            }
        };
        if let BlockKind::Page(page) = &mut block.kind {
            page.ink.clear();
            page.nodes.clear();
            let mut ids = HashSet::new();
            if !block.nodes.iter().all(|n| ids.insert(n.0)) {
                return Err(ImportError::Content(id));
            }
        } else if !block.nodes.is_empty() {
            return Err(ImportError::Content(id));
        }
        let mut fields: Vec<_> = block::rect_fields(block.rect)
            .into_iter()
            .chain(block::kind_fields(&block.kind))
            .chain(block.face.fields())
            .collect();
        if let BlockKind::Pdf { blob, pages } = &block.kind {
            fields.push(("pdfSource", block::write_pdf_source(blob, pages, None)));
        }
        if let Some(anchor) = anchor {
            if !block::anchor_fits(&anchor.target, &block.kind) {
                return Err(ImportError::Anchor(id));
            }
            let value = anchor.encode().ok_or(ImportError::Anchor(id))?;
            fields.push(("anchorTarget", value));
        }
        let shown = block.transform;
        if shown.translation() != [0.; 2] {
            fields.push((transform::TRANSLATION, transform::pair(shown.translation())));
        }
        if shown.scale() != [1.; 2] {
            fields.push((transform::SCALE, transform::pair(shown.scale())));
        }
        if shown.radians() != 0. {
            fields.push((transform::ROTATION, Any::from(f64::from(shown.radians()))));
        }
        for (key, device) in [
            (audio::CREATOR, &block.creator),
            (audio::CLAIM, &block.transcriber),
        ] {
            if let Some(device) = device {
                if !matches!(block.kind, BlockKind::Audio { .. }) {
                    return Err(ImportError::Content(id));
                }
                fields.push((key, Any::from(device.as_str())));
            }
        }
        if let Some(saved) = block.saved.take() {
            let pinned = OutputSource::Empty {
                placement: OutputPlacement::Pinned,
            };
            if !matches!(&block.kind, BlockKind::CodeOutput { source, .. } if *source == pinned)
                || serde_json::from_str::<serde::de::IgnoredAny>(&saved).is_err()
            {
                return Err(ImportError::Content(id));
            }
            for field in fields.iter_mut().filter(|f| f.0 == "saved") {
                field.1 = Any::from(saved.as_str());
            }
        }
        let fields = fields.into_iter().map(|(key, value)| match &value {
            Any::String(_) if key == "text" && !block.runs.is_empty() => {
                (key, In::from(yrs::TextPrelim::new("")))
            }
            Any::String(text) if key == "text" => {
                (key, In::from(yrs::TextPrelim::new(text.as_ref())))
            }
            _ => (key, In::from(value)),
        });
        Ok(Ready::Block {
            fields: fields.collect(),
            block,
        })
    }

    /// Writes what a block's record cannot hold before it is in the document.
    fn fill_block(txn: &mut TransactionMut, row: &MapRef, block: ImportBlock) {
        if let BlockKind::Text { text, .. } = block.kind
            && !block.runs.is_empty()
            && let Some(Out::YText(shared)) = row.get(txn, "text")
        {
            let mut data = NodeData::new(Kind::Para);
            (data.text, data.marks) = (text, block.runs);
            crate::node::write_frag(txn, &shared, 0, &data);
        }
        if block.nodes.is_empty() {
            return;
        }
        let Some((order, records)) = block::node_storage(txn, row) else {
            return;
        };
        let mut markers = Vec::with_capacity(block.nodes.len());
        for (id, mut data, spacing) in block.nodes {
            data.kind = data.kind.clamped();
            Self::fresh_columns(&mut data.kind);
            let style = spacing
                .map(|s| (Node::LINE_SPACING.into(), Prop::Str(s.as_str().into())))
                .into_iter()
                .collect();
            markers.push(crate::node::insert_record(txn, &records, id, &data, &style));
        }
        order.insert_range(txn, 0, markers);
    }
}
