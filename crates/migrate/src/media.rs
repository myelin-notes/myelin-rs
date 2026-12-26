use crate::{Cx, What};
use myelin_core::block::Id;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io;

/// The repository's media files, by lowercase hex SHA-256.
pub trait Media {
    /// `None` when there is no such file.
    fn read(&self, digest: &str) -> io::Result<Option<Vec<u8>>>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum MediaState {
    /// The file is there and its hash matches.
    Verified,
    /// The bytes were in the document and are in `Converted::media`.
    Inline,
    Missing,
    Corrupt,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MediaUse {
    pub element: Option<Id>,
    pub digest: String,
    pub bytes: Option<u64>,
    pub state: MediaState,
}

const REFERENCE: &[u8] = b"\0myelin-media:";

pub(crate) fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut hex, b| {
            write!(hex, "{b:02x}").unwrap();
            hex
        })
}

/// The digest named by a Tauri reference to a media file.
pub(crate) fn referenced(value: &[u8]) -> Option<&str> {
    let hex = std::str::from_utf8(value.strip_prefix(REFERENCE)?).ok()?;
    let lower = |b: &u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    (hex.len() == 64 && hex.as_bytes().iter().all(lower)).then_some(hex)
}

pub(crate) struct Blob {
    pub digest: String,
    /// `None` when the file is missing or damaged.
    pub bytes: Option<Vec<u8>>,
}

impl Cx<'_> {
    /// Resolves a binary value of an element: a reference to a media file, or the content itself.
    pub(crate) fn blob(&mut self, element: Id, value: &[u8]) -> Blob {
        let Some(digest) = referenced(value) else {
            return self.inline(element, value.to_vec());
        };
        let digest = digest.to_owned();
        let (state, bytes) = match self.source.read(&digest) {
            Ok(Some(bytes)) if self::digest(&bytes) == digest => {
                (MediaState::Verified, Some(bytes))
            }
            Ok(Some(_)) | Err(_) => (MediaState::Corrupt, None),
            Ok(None) => (MediaState::Missing, None),
        };
        match state {
            MediaState::Missing => self.note(element, What::MissingMedia),
            MediaState::Corrupt => self.note(element, What::CorruptMedia),
            _ => {}
        }
        self.report.media.push(MediaUse {
            element: Some(element),
            digest: digest.clone(),
            bytes: bytes.as_ref().map(|b| b.len() as u64),
            state,
        });
        Blob { digest, bytes }
    }

    /// Media the legacy document holds as bytes, or as a data URL already decoded.
    pub(crate) fn inline(&mut self, element: impl Into<Option<Id>>, bytes: Vec<u8>) -> Blob {
        let digest = digest(&bytes);
        self.report.media.push(MediaUse {
            element: element.into(),
            digest: digest.clone(),
            bytes: Some(bytes.len() as u64),
            state: MediaState::Inline,
        });
        self.media
            .entry(digest.clone())
            .or_insert_with(|| bytes.clone());
        Blob {
            digest,
            bytes: Some(bytes),
        }
    }
}
