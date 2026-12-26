use std::collections::HashMap;
use yrs::Any;

pub(crate) type Attrs = HashMap<String, Any>;

/// A page's Tauri content, in the names and attributes of its ProseMirror schema.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Node {
    pub name: String,
    pub attrs: Attrs,
    pub children: Vec<Child>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Child {
    Node(Node),
    Text(Run),
}

/// Text with one set of marks: mark name to its attributes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Run {
    pub text: String,
    pub marks: Attrs,
    pub from: Option<From>,
}

/// Where a run's first character is stored, so that a position still finds it after the page has
/// been normalized. Splitting a run advances `at`; text that was not stored has no origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct From {
    /// Number of the stored text, in document order.
    pub text: usize,
    /// UTF-16 units before the run in that text.
    pub at: u32,
}
