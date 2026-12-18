use myelin_core::code::Stream;

pub mod card;
pub mod html;
pub mod media;
#[cfg(not(any(target_family = "wasm", target_os = "ios", target_os = "android")))]
pub mod runner;
pub mod runs;
pub mod store;
pub mod ui;

#[derive(Clone)]
pub enum RawItem {
    Line {
        stream: Stream,
        text: String,
    },
    /// A MIME bundle as JSON text.
    Display {
        bundle: String,
    },
}

impl RawItem {
    pub fn byte_len(&self) -> usize {
        match self {
            Self::Line { text, .. } => text.len(),
            Self::Display { bundle } => bundle.len(),
        }
    }
}

pub struct Poll {
    pub items: Vec<RawItem>,
    pub next_cursor: u64,
    /// Items evicted from the ring before the caller's cursor reached them.
    pub skipped: u64,
    /// With an empty `items`, the caller has drained everything.
    pub finished: bool,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
}
