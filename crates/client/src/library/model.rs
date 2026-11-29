use crate::{
    sample::{self, NoteKind},
    search,
};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    NameAsc,
    NameDesc,
    Modified,
    Created,
}

impl Sort {
    pub fn next(self) -> Self {
        match self {
            Sort::NameAsc => Sort::NameDesc,
            Sort::NameDesc => Sort::Modified,
            Sort::Modified => Sort::Created,
            Sort::Created => Sort::NameAsc,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Tree,
    Grid,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Query {
    pub folder: Option<usize>,
    pub templates: bool,
    pub text: String,
    pub tags: Vec<usize>,
    pub sort: Sort,
}

pub enum Node {
    Templates,
    Folder(usize),
    Note(usize),
}

pub struct Hit {
    pub node: Node,
    pub hits: Vec<Range<usize>>,
    pub snippet: Option<(String, Vec<Range<usize>>)>,
}

const EDITED: &[&str] = &["Just now", "5 min ago", "1 hour ago", "Yesterday", "Mon", "Last week", "Oct 12"];

fn recency(edited: &str) -> usize {
    EDITED.iter().position(|e| *e == edited).unwrap_or(EDITED.len())
}

fn note_number(id: &str) -> usize {
    id.rsplit('.').next().and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// What the explorer lists: a folder's children, or library-wide results while searching or filtering by tag.
pub fn run(q: &Query) -> Vec<Hit> {
    let lib = sample::library();
    let terms = search::terms(&q.text);
    let browsing = terms.is_empty() && q.tags.is_empty();
    let tagged = |tags: &[usize]| q.tags.is_empty() || tags.iter().any(|t| q.tags.contains(t));
    if q.templates && browsing {
        return Vec::new();
    }
    let mut folders: Vec<Hit> = Vec::new();
    let mut notes: Vec<Hit> = Vec::new();

    for (i, f) in lib.folders.iter().enumerate() {
        let shown = if browsing { f.parent == q.folder } else { !terms.is_empty() && q.tags.is_empty() && search::contains_all(f.name, &terms) };
        if shown {
            folders.push(Hit { node: Node::Folder(i), hits: search::match_ranges(f.name, &terms), snippet: None });
        }
    }

    if browsing {
        for (i, _) in lib.notes.iter().enumerate().filter(|(_, n)| Some(n.folder) == q.folder) {
            notes.push(Hit { node: Node::Note(i), hits: Vec::new(), snippet: None });
        }
    } else if terms.is_empty() {
        for (i, _) in lib.notes.iter().enumerate().filter(|(_, n)| tagged(n.tags)) {
            notes.push(Hit { node: Node::Note(i), hits: Vec::new(), snippet: None });
        }
    } else {
        for h in search::notes(lib, &q.text, usize::MAX).into_iter().filter(|h| tagged(lib.notes[h.note].tags)) {
            notes.push(Hit { node: Node::Note(h.note), hits: h.name, snippet: h.tag });
        }
    }

    let name = |h: &Hit| match h.node {
        Node::Folder(i) => lib.folders[i].name.to_ascii_lowercase(),
        Node::Note(i) => lib.notes[i].name.to_ascii_lowercase(),
        Node::Templates => String::new(),
    };
    folders.sort_by_key(name);
    match q.sort {
        Sort::NameAsc => notes.sort_by_key(name),
        Sort::NameDesc => notes.sort_by_key(|h| std::cmp::Reverse(name(h))),
        Sort::Modified => notes.sort_by_key(|h| match h.node {
            Node::Note(i) => recency(lib.notes[i].edited),
            _ => 0,
        }),
        Sort::Created => notes.sort_by_key(|h| match h.node {
            Node::Note(i) => std::cmp::Reverse(note_number(&lib.notes[i].id)),
            _ => std::cmp::Reverse(0),
        }),
    }

    let mut out = Vec::with_capacity(folders.len() + notes.len() + 1);
    if browsing && q.folder.is_none() {
        out.push(Hit { node: Node::Templates, hits: Vec::new(), snippet: None });
    }
    out.extend(folders);
    out.extend(notes);
    out
}

/// Ancestors of `folder`, outermost first, ending with `folder` itself.
pub fn chain(folder: Option<usize>) -> Vec<usize> {
    let lib = sample::library();
    let mut out = Vec::new();
    let mut at = folder;
    while let Some(i) = at {
        out.push(i);
        at = lib.folders[i].parent;
    }
    out.reverse();
    out
}

pub fn kind_label(k: NoteKind) -> &'static str {
    match k {
        NoteKind::Canvas => "Canvas",
        NoteKind::Pdf => "PDF",
        NoteKind::Image => "Image",
        NoteKind::Csv => "CSV",
    }
}
