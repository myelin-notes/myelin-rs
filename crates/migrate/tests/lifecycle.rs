//! Every document Tauri wrote for `tests/fixtures/tauri` has to keep working after conversion.
mod common;

use common::Files;
use migrate::{Class, Converted, Legacy, Refused};
use myelin_core::{
    block::BlockKind,
    doc::{Document, ElementHandle, LayerId},
    node::{Kind, NodeData},
    shape::Shape,
};
use std::{collections::HashMap, fs, path::Path};
use yrs::{
    Any, Array, Assoc, IndexedSequence, Text, WriteTxn, XmlElementPrelim, XmlFragment,
    XmlTextPrelim, updates::encoder::Encode,
};

struct Fixture {
    name: String,
    legacy: Legacy,
    files: Files,
}

fn fixtures() -> Vec<Fixture> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tauri");
    let mut names: Vec<String> = fs::read_dir(&root)
        .unwrap()
        .filter_map(|e| {
            let name = e.unwrap().file_name().into_string().unwrap();
            name.strip_suffix(".yjs").map(str::to_owned)
        })
        .collect();
    names.sort();
    assert!(names.len() > 20);
    let read = |name: String| fs::read(root.join(name));
    names
        .into_iter()
        .map(|name| {
            let updates: Vec<_> = (1..)
                .map_while(|i| read(format!("{name}.{i}.update")).ok())
                .collect();
            let mut files = HashMap::new();
            for entry in fs::read_dir(root.join(format!("{name}.media")))
                .into_iter()
                .flatten()
            {
                let path = entry.unwrap().path();
                let digest = path.file_stem().unwrap().to_str().unwrap().to_owned();
                files.insert(digest, fs::read(path).unwrap());
            }
            let base = read(format!("{name}.yjs")).unwrap();
            Fixture {
                legacy: Legacy::open(Some(&base), &updates).unwrap(),
                files: Files(files),
                name,
            }
        })
        .collect()
}

/// What the document holds, whatever order its edits arrived in.
fn view(doc: &Document) -> Vec<String> {
    let mut out: Vec<_> = (doc.colors().iter())
        .map(|color| format!("{color:?}"))
        .collect();
    for layer in doc.layers() {
        out.push(format!("strokes {}", layer.strokes()));
        for b in doc.blocks(layer.id) {
            let handle = ElementHandle::Block(b.id);
            let (anchor, bounds) = (doc.anchored(&handle), doc.bounds(&handle));
            let text = format!("{} {anchor:?} {bounds:?} {:?}", b.id, b.kind);
            // Revision counters differ between copies of the same content.
            let mut parts = text.split("rev: ");
            let mut kept = parts.next().unwrap_or_default().to_owned();
            for part in parts {
                kept.push_str(part.trim_start_matches(|c: char| c.is_ascii_digit()));
            }
            out.push(kept);
        }
    }
    out.sort();
    out
}

/// One edit of each kind the document allows.
fn edit(doc: &mut Document, layer: LayerId, at: f32) {
    let shape = BlockKind::Shape {
        shape: Shape::Rect,
        color: 0,
        size: 2.,
        dashed: false,
        filled: false,
    };
    doc.add_block(layer, [at, at, 50., 40.], shape).unwrap();
    let blocks: Vec<_> = (doc.layers().iter())
        .flat_map(|l| doc.blocks(l.id))
        .filter(|b| !doc.is_locked(&ElementHandle::Block(b.id)))
        .map(|b| (b.id, b.rect, matches!(b.kind, BlockKind::Page(_))))
        .collect();
    for (id, [x, y, w, h], page) in blocks {
        if page {
            doc.insert_node(id, 0, NodeData::plain(Kind::Para, "typed"))
                .unwrap();
        }
        doc.set_rect(&ElementHandle::Block(id), [x + at, y, w, h]);
    }
}

fn sync(a: &mut Document, b: &mut Document) {
    let format = Document::FORMAT;
    let (va, vb) = (
        a.session(format).unwrap().state_vector(),
        b.session(format).unwrap().state_vector(),
    );
    let ua = a.session(format).unwrap().update_since(&vb);
    let ub = b.session(format).unwrap().update_since(&va);
    a.session(format).unwrap().apply_update(&ub).unwrap();
    b.session(format).unwrap().apply_update(&ua).unwrap();
}

/// Saves, reloads, edits, undoes and syncs a converted document.
fn live(name: &str, bytes: &[u8]) {
    let mut a = Document::load(bytes).unwrap();
    let opened = view(&a);
    assert_eq!(
        view(&Document::load(&a.encode()).unwrap()),
        opened,
        "{name}: reload"
    );
    assert!(
        matches!(
            Legacy::open(Some(bytes), &[] as &[&[u8]]),
            Err(Refused::AlreadyMigrated)
        ),
        "{name}: a second run"
    );
    let mut b = Document::load(bytes).unwrap();
    let layer = a.layers()[0].id;

    a.enable_canvas_history();
    edit(&mut a, layer, 7.);
    a.canvas_undo_boundary();
    let edited = view(&a);
    assert_ne!(edited, opened, "{name}");
    while a.canvas_undo(false) {}
    assert_eq!(view(&a), opened, "{name}: undo");
    while a.canvas_undo(true) {}
    assert_eq!(view(&a), edited, "{name}: redo");

    edit(&mut b, layer, 11.);
    sync(&mut a, &mut b);
    assert_eq!(view(&a), view(&b), "{name}: two devices");
    assert_eq!(
        view(&Document::load(&a.encode()).unwrap()),
        view(&b),
        "{name}: saved"
    );
}

/// What could not be checked, without repeats. Panics on a difference nobody expects.
fn unchecked(
    name: &str,
    legacy: &Legacy,
    done: &Converted,
    files: &Files,
) -> Vec<&'static str> {
    let mut found = Vec::new();
    for f in migrate::verify(legacy, done, files).findings {
        match f.class {
            Class::Approved => {}
            Class::Unexpected => panic!("{name}: {f:?}\n{:?}", done.report.notes),
            Class::Unavailable(why) => found.push(why),
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

#[test]
fn converted_documents_open_edit_undo_and_sync() {
    for Fixture {
        name,
        legacy,
        files,
    } in fixtures()
    {
        let done = migrate::convert(&legacy, &files).unwrap();
        let allowed: &[&str] = match name.as_str() {
            "23-invalid" | "23-invalid-null-points" => &["skipped: invalid"],
            _ => &[],
        };
        assert_eq!(unchecked(&name, &legacy, &done, &files), allowed, "{name}");
        live(&name, &done.bytes);
        if let Some(dir) = std::env::var_os("MYELIN_CONVERTED_FIXTURES") {
            use std::io::Write;
            fs::File::create_new(Path::new(&dir).join(format!("{name}.myelin")))
                .unwrap()
                .write_all(&done.bytes)
                .unwrap();
        }
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }

    fn within(&mut self, from: f64, to: f64) -> f64 {
        from + (to - from) * self.below(1 << 40) as f64 / (1u64 << 40) as f64
    }

    fn text(&mut self) -> String {
        const PARTS: [&str; 8] = ["word ", "é", "中文 ", "😀", "👩‍👩‍👧", "$x$ ", "** ", "a-b "];
        (0..self.below(12))
            .map(|_| PARTS[self.below(8) as usize])
            .collect()
    }
}

fn num(v: f64) -> Any {
    Any::from(v)
}

/// A document of strokes, shapes, text boxes and widgets, some of them attached to one page.
fn random_document(r: &mut Random) -> Vec<u8> {
    let page = common::uuid(1);
    let size = r.within(0.5, 2.);
    let frame = common::element(
        3,
        1,
        [
            ("contentFormat", num(3.)),
            ("offsetX", num(r.within(-3000., 3000.))),
            ("offsetY", num(r.within(-3000., 3000.))),
            ("scaleX", num(size)),
            ("scaleY", num(size)),
        ],
    );
    common::legacy(vec![frame], |doc, txn| {
        let body = txn.get_or_insert_xml_fragment(format!("pf-{page}").as_str());
        let texts: Vec<_> = (0..1 + r.below(5))
            .map(|_| {
                let p = body.push_back(txn, XmlElementPrelim::empty("paragraph"));
                p.push_back(txn, XmlTextPrelim::new(r.text()))
            })
            .collect();
        let elements = txn.get_or_insert_array("elements");
        for n in 2..2 + r.below(12) as u32 {
            let coordinates = |r: &mut Random, n: u64| -> Any {
                let list: Vec<_> = (0..n).map(|_| num(r.within(-400., 400.))).collect();
                Any::Array(list.into())
            };
            let (kind, own) = match r.below(4) {
                0 => {
                    let points: Vec<_> = (0..3 * (1 + r.below(30)))
                        .map(|i| {
                            num(if i % 3 == 2 {
                                r.within(0., 1.)
                            } else {
                                r.within(-200., 200.)
                            })
                        })
                        .collect();
                    (
                        0,
                        vec![
                            ("points", Any::Array(points.into())),
                            ("size", num(r.within(0.5, 40.))),
                        ],
                    )
                }
                1 => {
                    let (name, n) =
                        [("line", 4), ("rect", 8), ("triangle", 6)][r.below(3) as usize];
                    (
                        5,
                        vec![("shapeType", name.into()), ("geom", coordinates(r, n))],
                    )
                }
                2 => (
                    1,
                    vec![
                        ("text", r.text().into()),
                        ("fontSize", num(r.within(4., 90.))),
                    ],
                ),
                _ => (
                    10,
                    vec![
                        ("html", r.text().into()),
                        ("autoSize", (r.below(2) == 0).into()),
                    ],
                ),
            };
            let mut fields = vec![
                ("offsetX", num(r.within(-20_000., 20_000.))),
                ("offsetY", num(r.within(-20_000., 20_000.))),
                ("zOrder", num(r.within(-5., 5.))),
                ("locked", (r.below(5) == 0).into()),
            ];
            if kind != 10 {
                let sign = if r.below(4) == 0 { -1. } else { 1. };
                fields.push(("scaleX", num(sign * r.within(0.2, 3.))));
                fields.push(("scaleY", num(r.within(0.2, 3.))));
                fields.push((
                    "color",
                    ["#191c1e", "red", "rgb(1, 2, 3)", "#abc"][r.below(4) as usize].into(),
                ));
            }
            if matches!(kind, 0 | 5) {
                fields.push(("rotation", num(r.within(-3., 3.))));
            }
            if r.below(2) == 0 {
                let text = &texts[r.below(texts.len() as u64) as usize];
                let at = r.below(u64::from(text.len(txn)) + 1) as u32;
                let place = text
                    .sticky_index(txn, at, Assoc::After)
                    .unwrap()
                    .encode_v1();
                let place = place
                    .into_iter()
                    .map(|b| num(f64::from(b)))
                    .collect::<Vec<_>>();
                let anchor = HashMap::from([
                    ("frameId".to_string(), page.as_str().into()),
                    ("position".into(), Any::Array(place.into())),
                    ("x".into(), num(r.within(-300., 300.))),
                    ("y".into(), num(r.within(-300., 300.))),
                    ("spaceBefore".into(), num(r.within(0., 30.))),
                ]);
                fields.push(("pageAnchor", Any::from(anchor)));
                fields.push(("makesSpace", (r.below(2) == 0).into()));
            }
            elements.push_back(txn, common::element(kind, n, own.into_iter().chain(fields)));
        }
        let _ = doc;
    })
}

#[test]
fn random_documents_convert_without_an_unexpected_difference() {
    let mut r = Random(0x9e37_79b9_7f4a_7c15);
    for round in 0..300 {
        let name = format!("round {round}");
        let legacy = Legacy::open(Some(&random_document(&mut r)), &[] as &[&[u8]]).unwrap();
        let files = Files::default();
        let done = migrate::convert(&legacy, &files).unwrap();
        assert_eq!(unchecked(&name, &legacy, &done, &files), [""; 0], "{name}");
        live(&name, &done.bytes);
    }
}
