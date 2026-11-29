use std::sync::OnceLock;

pub struct Folder {
    pub id: &'static str,
    pub name: &'static str,
    pub color: Option<u8>,
    pub parent: Option<usize>,
}

pub struct Note {
    pub id: String,
    pub name: String,
    pub folder: usize,
    pub kind: NoteKind,
    pub tags: &'static [usize],
    pub edited: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    Canvas,
    Pdf,
    Image,
    Csv,
}

pub struct Tab {
    pub id: &'static str,
    pub title: &'static str,
    pub kind: NoteKind,
}

pub struct Version {
    pub id: &'static str,
    pub when: &'static str,
    pub label: &'static str,
}

pub struct Library {
    pub folders: Vec<Folder>,
    pub notes: Vec<Note>,
}

pub const TAGS: &[&str] = &["physics", "lecture", "exam", "todo", "reading", "lab", "proof", "draft"];

pub const TABS: &[Tab] = &[
    Tab { id: "tab.l07", title: "L07 Substitution", kind: NoteKind::Canvas },
    Tab { id: "tab.quantum", title: "Quantum Mechanics — Ch. 3", kind: NoteKind::Pdf },
    Tab { id: "tab.lab", title: "Lab 4 results", kind: NoteKind::Csv },
    Tab { id: "tab.sketch", title: "Bridge sketch", kind: NoteKind::Image },
];

pub const VERSIONS: &[Version] = &[
    Version { id: "v.now", when: "Just now", label: "Current" },
    Version { id: "v.1", when: "Today, 10:42", label: "Added worked example" },
    Version { id: "v.2", when: "Today, 09:15", label: "Lecture notes" },
    Version { id: "v.3", when: "Yesterday, 16:03", label: "Outline" },
    Version { id: "v.4", when: "Mon, 11:20", label: "Created" },
];

const FOLDERS: &[(&str, &str, Option<u8>, Option<usize>)] = &[
    ("f.calc", "Calculus II", Some(1), None),
    ("f.phys", "Physics 201", Some(3), None),
    ("f.chem", "Organic Chemistry", Some(5), None),
    ("f.cs", "Algorithms", None, None),
    ("f.hist", "History of Science", Some(7), None),
    ("f.calc.week", "Weekly problem sets", None, Some(0)),
    ("f.phys.labs", "Labs", None, Some(1)),
    ("f.cs.graphs", "Graphs", None, Some(3)),
    ("f.research", "Research", Some(2), None),
    ("f.personal", "Personal", None, None),
];

const TOPICS: &[&str] = &[
    "Substitution", "Integration by parts", "Series", "Kinematics", "Momentum", "Thermodynamics",
    "Alkenes", "Stereochemistry", "Dijkstra", "Dynamic programming", "Newton's Principia", "Reading list",
];

const EDITED: &[&str] = &["Just now", "5 min ago", "1 hour ago", "Yesterday", "Mon", "Last week", "Oct 12"];

/// Ten folders and 600 notes, enough to load-test lists and trees.
pub fn library() -> &'static Library {
    static LIB: OnceLock<Library> = OnceLock::new();
    LIB.get_or_init(|| {
        let folders = FOLDERS.iter().map(|&(id, name, color, parent)| Folder { id, name, color, parent }).collect();
        let notes = (0..600)
            .map(|i| Note {
                id: format!("note.{i}"),
                name: format!("L{:02} {}", i / TOPICS.len() + 1, TOPICS[i % TOPICS.len()]),
                folder: i % FOLDERS.len(),
                kind: [NoteKind::Canvas, NoteKind::Canvas, NoteKind::Canvas, NoteKind::Pdf, NoteKind::Image, NoteKind::Csv][i % 6],
                tags: [&[0, 1][..], &[2], &[], &[3, 4], &[5]][i % 5],
                edited: EDITED[i % EDITED.len()],
            })
            .collect();
        Library { folders, notes }
    })
}
