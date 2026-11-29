//! Static content for the chrome's inert panels. `client::sample` is out of reach from this crate.

pub type Rgb = Option<u32>;

pub fn hsla(c: u32) -> gpui::Hsla {
    gpui::rgb_to_hsla(gpui::rgb(c))
}

/// `None` is the adaptive ink, drawn in the theme foreground.
pub const PEN_COLORS: &[Rgb] = &[None, Some(0x64748b), Some(0xef4444), Some(0xf59e0b), Some(0xeab308), Some(0x059669), Some(0x3b82f6), Some(0x8b5cf6)];
pub const HIGHLIGHT_COLORS: &[Rgb] = &[Some(0xfacc15), Some(0x4ade80), Some(0x60a5fa), Some(0xf472b6), Some(0xfb923c)];
pub const TEXT_COLORS: &[Rgb] = &[None, Some(0x64748b), Some(0x1c2738), Some(0x3b82f6), Some(0xef4444), Some(0x059669), Some(0xf59e0b), Some(0x8b5cf6)];
pub const CUSTOM_COLORS: &[u32] = &[0x0ea5e9, 0xd946ef];

pub const FONTS: &[&str] = &[
    "Inter", "Roboto", "Open Sans", "Lato", "Poppins", "Newsreader", "Playfair Display", "Merriweather", "Lora", "JetBrains Mono", "Fira Code", "Caveat", "Kalam",
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Nib {
    Round,
    Bar,
}

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub nib: Nib,
    pub color: Rgb,
    pub size: u32,
    pub dashed: bool,
}

pub const PRESETS: &[Preset] = &[
    Preset { id: "ink-fine", name: "Pen", nib: Nib::Round, color: None, size: 2, dashed: false },
    Preset { id: "ink-bold", name: "Pen", nib: Nib::Round, color: Some(0x3b82f6), size: 6, dashed: false },
    Preset { id: "ink-red", name: "Pen", nib: Nib::Round, color: Some(0xef4444), size: 3, dashed: true },
    Preset { id: "mark-yellow", name: "Highlighter", nib: Nib::Bar, color: Some(0xfacc15), size: 24, dashed: false },
    Preset { id: "mark-green", name: "Highlighter", nib: Nib::Bar, color: Some(0x4ade80), size: 30, dashed: false },
];

pub struct FlagType {
    pub name: &'static str,
    pub color: u32,
}

pub const FLAG_TYPES: &[FlagType] = &[FlagType { name: "To-do", color: 0xef4444 }, FlagType { name: "Review", color: 0xf59e0b }];

pub struct Flag {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: usize,
}

pub const FLAGS: &[Flag] = &[
    Flag { id: "flag.1", label: "Check the substitution", kind: 0 },
    Flag { id: "flag.2", label: "Redo worked example", kind: 0 },
    Flag { id: "flag.3", label: "Quantum Mechanics · p.12", kind: 1 },
    Flag { id: "flag.4", label: "", kind: 1 },
];

pub struct Backlink {
    pub id: &'static str,
    pub snippet: &'static str,
    pub source: &'static str,
}

/// The first occurrence of the title inside each snippet is highlighted.
pub const BACKLINK_TITLE: &str = "L07 Substitution";

pub const BACKLINKS: &[Backlink] = &[
    Backlink { id: "backlink.1", snippet: "Revisit L07 Substitution before the midterm.", source: "Exam prep" },
    Backlink { id: "backlink.2", snippet: "Worked examples are in L07 Substitution, page 3.", source: "Weekly review" },
    Backlink { id: "backlink.3", snippet: "See L07 Substitution for the change of variables.", source: "Lab 4 notes" },
];

pub struct Version {
    pub id: &'static str,
    pub when: &'static str,
    pub size: &'static str,
}

pub const VERSIONS: &[Version] = &[
    Version { id: "version.1", when: "Today, 10:42", size: "184 KB" },
    Version { id: "version.2", when: "Today, 09:15", size: "176 KB" },
    Version { id: "version.3", when: "Yesterday, 16:03", size: "142 KB" },
    Version { id: "version.4", when: "Mon, 11:20", size: "96 KB" },
];

/// Text the search bar matches against, one entry per canvas element.
pub const SEARCH_TEXT: &[&str] = &[
    "Integration by substitution",
    "Let u = g(x), then du = g'(x) dx",
    "Worked example: the integral of 2x cos(x^2)",
    "Substitution fails when g is not monotone",
    "Check the substitution against the derivative",
    "Exam topics: substitution, parts, partial fractions",
];

pub const RECOGNIZED_TEXT: &[&str] = &["Integration by substitution", "u = g(x)", "du = g'(x) dx"];

pub struct Peer {
    pub name: &'static str,
    pub mode: &'static str,
}

pub const PEERS: &[Peer] = &[Peer { name: "iPad Pro", mode: "Owner device" }, Peer { name: "Desk Mac", mode: "Owner device" }];

pub const TEMPLATE_TOKENS: &[&str] = &["{title}", "{folder}", "{date}", "{time}", "{counter}"];

pub const SHEET_FORMATS: &[&str] = &["PDF", "Markdown"];

pub fn matches(query: &str) -> usize {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return 0;
    }
    SEARCH_TEXT.iter().map(|t| t.to_lowercase().matches(&q).count()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_counts_occurrences_case_insensitively() {
        assert_eq!(matches("  "), 0);
        assert_eq!(matches("zzz"), 0);
        assert_eq!(matches("SUBSTITUTION"), 4);
    }
}
