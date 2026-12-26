//! Compares a converted document with its source through its own readers. Old pages also go through
//! the converter's format upgrade, so `pages/kept.rs` checks what that leaves against the stored text.
mod colour;
#[path = "../../core/tests/contract_reader.rs"]
#[allow(clippy::all)]
mod contract_reader;
mod geometry;
mod media;
mod pages;
mod source;
mod style;
mod target;

use crate::{Category, Converted, Legacy, Media, What};
use myelin_core::{block::Id, doc::Document};
use std::{
    collections::{HashMap, HashSet},
    panic,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Approved,
    Unexpected,
    /// Could not be checked, with why. Never a success.
    Unavailable(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Finding {
    pub element: Option<Id>,
    pub field: &'static str,
    pub class: Class,
}

#[derive(Debug, Default)]
pub struct Verdict {
    pub exact: usize,
    pub equivalent: usize,
    /// Everything that is neither exact nor equivalent.
    pub findings: Vec<Finding>,
}

impl Verdict {
    pub fn passed(&self) -> bool {
        self.findings.iter().all(|f| f.class == Class::Approved)
    }
}

/// The element under comparison, by the UUID it has in the result.
type Who = Option<u128>;

#[derive(Default)]
struct Check(Verdict);

impl Check {
    fn push(&mut self, who: Who, field: &'static str, class: Class) {
        self.0.findings.push(Finding {
            element: who.map(Id::from_u128),
            field,
            class,
        });
    }

    fn eq(&mut self, who: Who, field: &'static str, same: bool) {
        if same {
            self.0.exact += 1;
        } else {
            self.push(who, field, Class::Unexpected);
        }
    }

    fn near(&mut self, who: Who, field: &'static str, got: f64, want: f64, tolerance: f64) {
        if got == want {
            self.0.exact += 1;
        } else if (got - want).abs() <= tolerance {
            self.0.equivalent += 1;
        } else {
            self.push(who, field, Class::Unexpected);
        }
    }

    fn points(
        &mut self,
        who: Who,
        field: &'static str,
        got: &[[f64; 2]],
        want: &[[f64; 2]],
        extra: f64,
    ) {
        let (mut exact, mut same) = (true, got.len() == want.len());
        for (g, w) in got.iter().zip(want) {
            for i in 0..2 {
                exact &= g[i] == w[i];
                same &= (g[i] - w[i]).abs() <= extra + 2. * ulp(w[i]);
            }
        }
        if !same {
            self.push(who, field, Class::Unexpected);
        } else if exact {
            self.0.exact += 1;
        } else {
            self.0.equivalent += 1;
        }
    }

    fn unavailable(&mut self, who: Who, field: &'static str, why: &'static str) {
        self.push(who, field, Class::Unavailable(why));
    }

    fn approved(&mut self, who: Who, field: &'static str) {
        self.push(who, field, Class::Approved);
    }
}

/// The f32 spacing at `v`.
fn ulp(v: f64) -> f64 {
    let v = (v.abs() as f32).max(1.);
    f64::from(f32::from_bits(v.to_bits() + 1) - v)
}

/// The notes that explain why an element is not in the result.
fn skipped(what: &What) -> bool {
    matches!(
        what,
        What::Unreadable(_)
            | What::Invisible(_)
            | What::Undecided(_)
            | What::MissingMedia
            | What::CorruptMedia
            | What::Lost(_)
    )
}

/// The fixed string of a note that explains a difference.
fn key(what: &What) -> &'static str {
    match what {
        What::EditorDeletes => "editor deletes",
        What::Repaired(s) | What::Undecided(s) => s,
        _ => "",
    }
}

fn why(category: Category) -> Class {
    match category {
        Category::Approved => Class::Approved,
        Category::Missing => Class::Unavailable("skipped: missing media"),
        Category::Invalid => Class::Unavailable("skipped: invalid"),
        Category::Unsupported => Class::Unavailable("skipped: unsupported"),
        Category::Loss => Class::Unavailable("skipped: lost"),
    }
}

pub fn verify(legacy: &Legacy, converted: &Converted, media: &dyn Media) -> Verdict {
    let mut check = Check::default();
    let run = panic::catch_unwind(panic::AssertUnwindSafe(|| {
        compare(&mut check, legacy, converted, media)
    }));
    if run.is_err() {
        check.unavailable(None, "document", "the validator stopped");
    }
    check.0
}

fn compare(check: &mut Check, legacy: &Legacy, converted: &Converted, media: &dyn Media) {
    check.eq(
        None,
        "loads in myelin_core",
        Document::load(&converted.bytes).is_ok(),
    );
    let Some(canvas) = contract_reader::read(&converted.bytes) else {
        check.unavailable(None, "document", "the contract reader refused it");
        return;
    };
    let txn = &legacy.read();
    let mut source = source::read(txn);
    check.eq(
        None,
        "element count",
        converted.report.elements == source.entries,
    );
    for e in &mut source.elements {
        match e.kind {
            2 => media::image_size(e, media),
            4 => media::pdf_sizes(e, media),
            _ => {}
        }
    }
    let target = target::read(check, &converted.bytes, &canvas);
    let mut skips = HashMap::new();
    let mut noted = HashSet::new();
    let mut canvas_noted = HashSet::new();
    let mut unknown = 0;
    for note in &converted.report.notes {
        unknown += usize::from(note.what == What::Undecided("unknown element"));
        if let Some(id) = note
            .element
            .and_then(|id| contract_reader::id_of(&id.to_string()))
        {
            noted.insert((id, key(&note.what)));
        } else if note.element.is_none() {
            canvas_noted.insert(key(&note.what));
        }
        // The note of a repeated UUID is about the earlier element, not about the one compared.
        if skipped(&note.what) && note.what != What::Undecided("repeated id") {
            let id = note
                .element
                .and_then(|id| contract_reader::id_of(&id.to_string()));
            skips.entry(id).or_insert(note.what.category());
        }
    }
    // Every entry Tauri shows nothing for needs its own note.
    if source.refused > 0 {
        check.eq(None, "element", source.refused <= unknown);
    }
    for e in source.elements.iter().filter(|e| e.repeated) {
        let told = e.id.is_some_and(|id| noted.contains(&(id, "repeated id")));
        check.eq(e.id, "repeated id", told);
    }
    let matched = target::identify(check, &source, &target, &skips);
    style::compare(check, txn, &canvas, &canvas_noted);
    // Keys no reader uses are dropped, which has to be said.
    for (e, _) in source.elements.iter().zip(&matched).filter(|(_, m)| **m) {
        let dropped = [
            (e.old_transcript, "old transcript"),
            (e.unknown, "unknown field"),
        ];
        for (_, what) in dropped.into_iter().filter(|d| d.0) {
            if e.id.is_some_and(|id| noted.contains(&(id, what))) {
                check.approved(e.id, what);
            } else {
                check.eq(e.id, what, false);
            }
        }
    }
    let mut used = media::Used::default();
    geometry::compare(check, txn, &source, &target, &matched, &noted, &mut used);
    media::compare(check, &used, converted, media);
}
