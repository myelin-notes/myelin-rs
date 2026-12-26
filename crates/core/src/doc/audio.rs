use super::*;
use crate::block::Segment;
use std::ops::Range;
use yrs::{GetString, Text, TextPrelim};

pub(super) const CAPTIONS: &str = "audioCaptions";
pub(super) const CREATOR: &str = "creatorPeerId";
pub(super) const CLAIM: &str = "transcribingPeerId";

#[derive(Clone, Debug, PartialEq)]
pub struct TranscriptSegment {
    pub id: Id,
    pub segment: Segment,
}

pub(crate) fn read_audio_transcript(
    txn: &impl ReadTxn,
    block: &MapRef,
    blob: &str,
) -> Vec<TranscriptSegment> {
    let Some(Out::YMap(records)) = block.get(txn, CAPTIONS) else {
        return Vec::new();
    };
    let mut transcript: Vec<_> = records
        .iter(txn)
        .filter_map(|(key, value)| {
            let (digest, id) = key.split_once('/')?;
            if digest != blob {
                return None;
            }
            let Out::YMap(record) = value else {
                return None;
            };
            let Some(Out::YText(text)) = record.get(txn, "text") else {
                return None;
            };
            let segment = Segment {
                start: number(record.get(txn, "start"))? as f32,
                end: number(record.get(txn, "end"))? as f32,
                text: text.get_string(txn),
            };
            valid_segment(&segment).then_some(TranscriptSegment {
                id: id.parse().ok()?,
                segment,
            })
        })
        .collect();
    transcript.sort_unstable_by(|a, b| {
        a.segment
            .start
            .total_cmp(&b.segment.start)
            .then_with(|| a.id.cmp(&b.id))
    });
    transcript
}

fn valid_segment(segment: &Segment) -> bool {
    segment.start.is_finite()
        && segment.end.is_finite()
        && segment.start >= 0.0
        && segment.end >= segment.start
        && u32::try_from(segment.text.len()).is_ok()
}

impl Document {
    /// This device's stored id, which owns the recording slots it creates; a fresh document has a throwaway one.
    pub fn set_peer_id(&mut self, peer: &str) {
        self.peer = peer.into();
    }

    pub fn peer_id(&self) -> &str {
        &self.peer
    }

    /// Whether this device created the audio block, and so may record into it.
    pub fn is_local_audio(&self, id: BlockId) -> bool {
        let Some((layer, _)) = self.find_block(id) else {
            return false;
        };
        self.block_map(layer, id).is_some_and(|block| {
            let creator = block.get(&self.doc.transact(), CREATOR);
            matches!(creator, Some(Out::Any(Any::String(c))) if !c.is_empty() && *c == *self.peer)
        })
    }

    /// The device that created the audio block.
    pub fn audio_creator(&self, id: BlockId) -> Option<String> {
        let (layer, _) = self.find_block(id)?;
        block::string(
            self.block_map(layer, id)?
                .get(&self.doc.transact(), CREATOR),
        )
    }

    /// The device transcribing this block; a claim means nothing once a transcript exists.
    pub fn audio_claim(&self, id: BlockId) -> Option<Arc<str>> {
        let (layer, block) = self.find_block(id)?;
        if !matches!(&block.kind, BlockKind::Audio { transcript, .. } if transcript.is_empty())
        {
            return None;
        }
        let block = self.block_map(layer, id)?;
        match block.get(&self.doc.transact(), CLAIM) {
            Some(Out::Any(Any::String(claim))) if !claim.is_empty() => Some(claim),
            _ => None,
        }
    }

    pub fn claim_audio_transcription(&mut self, id: BlockId) -> bool {
        let Some((layer, block)) = self.find_block(id) else {
            return false;
        };
        if !matches!(&block.kind, BlockKind::Audio { transcript, .. } if transcript.is_empty())
            || self.peer.is_empty()
            || self.is_locked(&ElementHandle::Block(id))
        {
            return false;
        }
        if self.audio_claim(id).as_deref() == Some(&*self.peer) {
            return true;
        }
        let Some(block) = self.block_map(layer, id) else {
            return false;
        };
        // UNTRACKED is projected but not tracked, so claims stay outside undo.
        block.insert(
            &mut self.doc.transact_mut_with(UNTRACKED),
            CLAIM,
            &*self.peer,
        );
        self.project_pending();
        true
    }

    /// Removes this device's claim after a job that left no transcript.
    pub fn release_audio_transcription(&mut self, id: BlockId) -> bool {
        if self.audio_claim(id).as_deref() != Some(&*self.peer)
            || self.is_locked(&ElementHandle::Block(id))
        {
            return false;
        }
        let Some(block) = self.find_block(id).and_then(|(l, _)| self.block_map(l, id)) else {
            return false;
        };
        block.remove(&mut self.doc.transact_mut_with(UNTRACKED), CLAIM);
        self.project_pending();
        true
    }

    pub fn audio_transcript(&self, id: BlockId) -> Vec<TranscriptSegment> {
        let Some((layer, block)) = self.find_block(id) else {
            return Vec::new();
        };
        let BlockKind::Audio {
            blob: Some(blob), ..
        } = &block.kind
        else {
            return Vec::new();
        };
        self.block_map(layer, id).map_or_else(Vec::new, |block| {
            read_audio_transcript(&self.doc.transact(), &block, blob)
        })
    }

    /// Publishes generated captions only for the observed recording and only before captions exist.
    pub fn publish_audio_transcript(
        &mut self,
        id: BlockId,
        digest: &str,
        segments: &[Segment],
    ) -> bool {
        let Some((layer, block)) = self.find_block(id) else {
            return false;
        };
        if !matches!(&block.kind, BlockKind::Audio { blob: Some(blob), transcript }
            if blob.as_ref() == digest && transcript.is_empty())
            || self.is_locked(&ElementHandle::Block(id))
            || block::media_reference(digest).is_none()
            || segments.is_empty()
            || segments.iter().any(|segment| !valid_segment(segment))
        {
            return false;
        }
        let Some(block) = self.block_map(layer, id) else {
            return false;
        };
        // Arrives long after the request, so it must not be an undo step.
        let mut txn = self.doc.transact_mut_with(UNTRACKED);
        block.remove(&mut txn, CLAIM);
        let records = match block.get(&txn, CAPTIONS) {
            Some(Out::YMap(records)) => records,
            _ => block.insert(&mut txn, CAPTIONS, MapPrelim::default()),
        };
        for segment in segments {
            let key = format!("{digest}/{}", Id::new());
            records.insert(
                &mut txn,
                key,
                MapPrelim::from_iter([
                    ("start", In::from(Any::from(f64::from(segment.start)))),
                    ("end", In::from(Any::from(f64::from(segment.end)))),
                    ("text", In::from(TextPrelim::new(segment.text.as_str()))),
                ]),
            );
        }
        drop(txn);
        self.project_pending();
        true
    }

    pub fn edit_audio_segment(
        &mut self,
        id: BlockId,
        segment: Id,
        range: Range<usize>,
        replacement: &str,
    ) -> bool {
        let Some((layer, block)) = self.find_block(id) else {
            return false;
        };
        let BlockKind::Audio {
            blob: Some(blob), ..
        } = &block.kind
        else {
            return false;
        };
        if self.is_locked(&ElementHandle::Block(id)) {
            return false;
        }
        let Some(block) = self.block_map(layer, id) else {
            return false;
        };
        let mut txn = self.doc.transact_mut_with(CUT);
        let Some(Out::YMap(records)) = block.get(&txn, CAPTIONS) else {
            return false;
        };
        let Some(Out::YMap(record)) = records.get(&txn, &format!("{blob}/{segment}")) else {
            return false;
        };
        let Some(Out::YText(text)) = record.get(&txn, "text") else {
            return false;
        };
        let before = text.get_string(&txn);
        if before.get(range.clone()).is_none()
            || (before.len() - range.len())
                .checked_add(replacement.len())
                .and_then(|length| u32::try_from(length).ok())
                .is_none()
        {
            return false;
        }
        if !range.is_empty() {
            text.remove_range(&mut txn, range.start as u32, range.len() as u32);
        }
        if !replacement.is_empty() {
            text.insert(&mut txn, range.start as u32, replacement);
        }
        drop(txn);
        self.project_pending();
        true
    }
}
