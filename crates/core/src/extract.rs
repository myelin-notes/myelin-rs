use std::{collections::HashSet, ops::Range};

use yrs::error::Error;

use crate::{
    block::{Block, BlockId, BlockKind, media_digest},
    doc::Document,
    node::{InlineObject, Kind, OBJECT},
    table::Table,
};

/// SHA-256 names of all media a snapshot refers to, pending updates included.
pub fn media_references(snapshot: &[u8]) -> Result<HashSet<String>, Error> {
    update_media_references(Document::snapshot_payload(snapshot)?)
}

/// `media_references` for one headerless update of a version 1 document.
pub fn update_media_references(update: &[u8]) -> Result<HashSet<String>, Error> {
    let update = Document::decode_update(update)?;
    Document::validate_update_roots(&update, None)?;
    let mut result = HashSet::new();
    update.visit_binary_values(|bytes| result.extend(media_digest(bytes)));
    Ok(result)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteLink {
    /// As written, never empty.
    pub title: String,
    pub note_id: Option<String>,
    /// The page frame the link points to.
    pub page_frame_id: Option<String>,
    /// The page frame the link is in.
    pub frame: BlockId,
    /// The text block holding the link, at most 180 characters.
    pub snippet: String,
}

/// Text with the formulas and inline objects its `OBJECT` characters stand for.
#[derive(Clone, Copy)]
struct Rich<'a> {
    text: &'a str,
    objects: &'a [(usize, String)],
    inline: &'a [(usize, InlineObject)],
}

impl<'a> Rich<'a> {
    fn latex(&self, at: usize) -> Option<&'a str> {
        let found = self.objects.iter().find(|o| o.0 == at);
        found.map(|o| o.1.as_str())
    }

    fn inline_at(&self, at: usize) -> Option<&'a InlineObject> {
        let found = self.inline.iter().find(|o| o.0 == at);
        found.map(|o| &o.1)
    }

    /// `range` with each `OBJECT` replaced by what `object` appends for its offset.
    fn render(&self, range: Range<usize>, object: impl Fn(usize, &mut String)) -> String {
        let mut out = String::new();
        for (at, c) in self.text[range.clone()].char_indices() {
            match c {
                OBJECT => object(range.start + at, &mut out),
                c => out.push(c),
            }
        }
        out
    }

    fn links(&self, range: Range<usize>, frame: BlockId, out: &mut Vec<NoteLink>) {
        let mut context = None;
        for (at, _) in self.text[range.clone()].match_indices(OBJECT) {
            let Some(InlineObject::NoteLink {
                title,
                note_id,
                page_frame_id,
            }) = self.inline_at(range.start + at)
            else {
                continue;
            };
            if title.is_empty() {
                continue;
            }
            let context = context.get_or_insert_with(|| {
                snippet(&self.render(range.clone(), |at, s| {
                    if let Some(latex) = self.latex(at) {
                        s.push_str(latex);
                        return;
                    }
                    match self.inline_at(at) {
                        Some(InlineObject::NoteLink { title, .. }) => {
                            s.push_str(&link_label(title))
                        }
                        Some(InlineObject::HardBreak | InlineObject::Mention { .. }) => {
                            s.push(' ')
                        }
                        _ => {}
                    }
                }))
            });
            out.push(NoteLink {
                title: title.clone(),
                note_id: note_id.clone().filter(|id| !id.is_empty()),
                page_frame_id: page_frame_id.clone().filter(|id| !id.is_empty()),
                frame,
                snippet: context.clone(),
            });
        }
    }

    /// As search indexes it: only a formula's source survives of the inline objects.
    fn search(&self) -> String {
        self.render(0..self.text.len(), |at, s| {
            s.push(' ');
            s.push_str(self.latex(at).unwrap_or_default());
        })
    }
}

type CellBlocks<'a> = Vec<(Range<usize>, Option<&'a Kind>)>;

/// Cells in reading order with its blocks' ranges and kinds.
fn cells(table: &Table) -> impl Iterator<Item = (Rich<'_>, CellBlocks<'_>)> {
    std::iter::once(&table.header)
        .chain(&table.rows)
        .enumerate()
        .flat_map(move |(row, texts)| {
            texts.iter().enumerate().map(move |(column, text)| {
                let data = table.data(row, column);
                let rich = Rich {
                    text,
                    objects: data.map_or(&[], |d| &d.objects),
                    inline: data.map_or(&[], |d| &d.inline),
                };
                let mut blocks = Vec::new();
                let mut start = 0;
                let mut kind = data.and_then(|d| d.kind.as_ref());
                for (at, next) in data.iter().flat_map(|d| &d.breaks) {
                    blocks.push((start..*at, kind));
                    (start, kind) = (at + 1, Some(next));
                }
                blocks.push((start..text.len(), kind));
                (rich, blocks)
            })
        })
}

/// Blocks of every layer, hidden ones included, bottom to top.
fn all_blocks(doc: &Document) -> impl Iterator<Item = &Block> {
    doc.layers().iter().flat_map(|l| doc.blocks(l.id))
}

pub fn note_links(doc: &Document) -> Vec<NoteLink> {
    let mut out = Vec::new();
    for block in all_blocks(doc) {
        let BlockKind::Page(page) = &block.kind else {
            continue;
        };
        for node in &page.nodes {
            match &node.kind {
                Kind::Table(table) => {
                    for (rich, blocks) in cells(table) {
                        for (range, kind) in blocks {
                            if kind.is_none_or(Kind::is_rich) {
                                rich.links(range, block.id, &mut out);
                            }
                        }
                    }
                }
                Kind::Figure { caption, .. } => Rich {
                    text: &caption.text,
                    objects: &caption.objects,
                    inline: &caption.inline,
                }
                .links(0..caption.text.len(), block.id, &mut out),
                kind if kind.is_rich() => Rich {
                    text: &node.text,
                    objects: &node.objects,
                    inline: &node.inline,
                }
                .links(0..node.text.len(), block.id, &mut out),
                _ => {}
            }
        }
    }
    out
}

/// One paragraph per text box, page frame, original PDF page and recording, whitespace collapsed.
/// Removed PDF pages and hidden layers are included.
pub fn search_text(doc: &Document) -> String {
    let mut parts = Vec::new();
    for block in all_blocks(doc) {
        match &block.kind {
            BlockKind::Text { text, .. } => parts.push(text.clone()),
            BlockKind::Page(page) => {
                let mut texts = Vec::new();
                for node in &page.nodes {
                    match &node.kind {
                        Kind::Table(table) => {
                            texts.extend(cells(table).map(|(rich, _)| rich.search()))
                        }
                        Kind::Figure { caption, .. } => texts.push(
                            Rich {
                                text: &caption.text,
                                objects: &caption.objects,
                                inline: &caption.inline,
                            }
                            .search(),
                        ),
                        _ => texts.push(
                            Rich {
                                text: &node.text,
                                objects: &node.objects,
                                inline: &node.inline,
                            }
                            .search(),
                        ),
                    }
                }
                parts.push(texts.join("\n"));
            }
            BlockKind::Pdf { .. } => {
                let originals = doc.pdf_original_pages(block.id).unwrap_or_default();
                parts.extend(
                    originals
                        .iter()
                        .filter_map(|p| doc.pdf_extracted_text(block.id, p.id)),
                );
            }
            BlockKind::Audio { .. } => {
                let segments = doc.audio_transcript(block.id);
                let texts: Vec<_> = segments.iter().map(|s| s.segment.text.as_str()).collect();
                parts.push(texts.join(" "));
            }
            _ => {}
        }
    }
    let parts: Vec<_> = parts.iter().map(|part| collapse(part)).collect();
    let parts: Vec<_> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    parts.join("\n\n")
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

// The truncation and label rules match Tauri's extractor, so both apps index the same strings.
fn snippet(text: &str) -> String {
    let text = collapse(text);
    if text.chars().count() <= 180 {
        return text;
    }
    let mut short: String = text.chars().take(177).collect();
    short = short.trim_end().into();
    if let Some(boundary) = short.rfind(' ').filter(|index| *index > 126) {
        short.truncate(boundary);
    }
    format!("{short}...")
}

fn link_label(title: &str) -> String {
    if let Some((_, alias)) = title.rsplit_once('|')
        && !alias.trim().is_empty()
    {
        return alias.trim().into();
    }
    let mut escaped = false;
    let mut out = String::new();
    let mut framed = false;
    for c in title.chars() {
        match c {
            '\\' if !escaped => {
                escaped = true;
                continue;
            }
            '#' if !escaped && !framed => {
                framed = true;
                out.push_str(" › ");
            }
            c => out.push(c),
        }
        escaped = false;
    }
    // A trailing lone backslash stays.
    if escaped {
        out.push('\\');
    }
    out
}
