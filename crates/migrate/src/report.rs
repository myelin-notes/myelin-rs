use crate::MediaUse;
use myelin_core::block::Id;
use serde::Serialize;

/// What happened to a document or element. Holds no content of the document.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum What {
    // Approved normalizations, by their name in docs/canvas-schema-parity.md.
    NearestColor,
    ListNumbers,
    CellSpacing,
    CellCodeLink,
    FontSize,
    /// Page content that Tauri's editor deletes when it opens the page (M6).
    EditorDeletes,
    /// An attached element's `makesSpace` where version 1 has no text to move.
    SpaceWithoutText,
    // Values the Tauri app replaces when it reads them, replaced the same way here.
    Repaired(&'static str),
    AnchorTargetGone,
    // Elements that are not in the result.
    Unreadable(&'static str),
    Invisible(&'static str),
    /// Waiting for a decision in docs/canvas-migration-decisions.md.
    Undecided(&'static str),
    MissingMedia,
    CorruptMedia,
    /// In the result, but the Rust app cannot show it.
    NotShown(&'static str),
    Lost(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum Category {
    Approved,
    Missing,
    Invalid,
    Unsupported,
    Loss,
}

impl What {
    pub fn category(&self) -> Category {
        match self {
            Self::NearestColor
            | Self::ListNumbers
            | Self::CellSpacing
            | Self::CellCodeLink
            | Self::FontSize
            | Self::EditorDeletes
            | Self::SpaceWithoutText => Category::Approved,
            Self::MissingMedia | Self::CorruptMedia => Category::Missing,
            Self::Repaired(_)
            | Self::AnchorTargetGone
            | Self::Unreadable(_)
            | Self::Invisible(_) => Category::Invalid,
            Self::Undecided(_) | Self::NotShown(_) => Category::Unsupported,
            Self::Lost(_) => Category::Loss,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Note {
    /// `None` for the canvas as a whole.
    pub element: Option<Id>,
    pub what: What,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Report {
    /// Entries in the legacy document, shown or not.
    pub elements: usize,
    pub notes: Vec<Note>,
    pub media: Vec<MediaUse>,
}
