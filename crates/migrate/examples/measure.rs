//! `make <workload> <n> <directory>` writes a synthetic Tauri repository; `stages <directory>`
//! times each step of converting its documents. Peak memory comes from running the tool itself.
use migrate::{Legacy, output, repository::Repository};
use myelin_core::doc::Document;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fs, path::Path, sync::Arc, time::Instant};
use yrs::{
    Any, Array, Assoc, Doc, In, IndexedSequence, MapPrelim, OffsetKind, Options, ReadTxn,
    StateVector, Text, Transact, TransactionMut, XmlElementPrelim, XmlFragment, XmlFragmentRef,
    XmlTextPrelim, XmlTextRef, types::Delta, updates::encoder::Encode,
};

/// A repeatable source of bytes and numbers.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len.div_ceil(8))
            .flat_map(|_| self.next().to_le_bytes())
            .take(len)
            .collect()
    }
}

fn uuid(n: usize) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

fn num(v: f64) -> Any {
    Any::from(v)
}

struct Maker<'a> {
    root: &'a Path,
    random: Random,
    next: usize,
}

impl Maker<'_> {
    fn element(&mut self, kind: u8, at: [f64; 2], fields: Vec<(&str, Any)>) -> MapPrelim {
        let own = [
            ("type", num(f64::from(kind))),
            ("uuid", Any::from(uuid(self.next))),
            ("offsetX", num(at[0])),
            ("offsetY", num(at[1])),
            ("scaleX", num(1.)),
            ("scaleY", num(1.)),
        ];
        self.next += 1;
        MapPrelim::from_iter(own.into_iter().chain(fields).map(|(k, v)| (k, In::Any(v))))
    }

    fn stroke(&mut self, points: usize, anchor: Option<Any>) -> MapPrelim {
        let phase = self.random.unit() * 6.;
        let flat: Vec<Any> = (0..points)
            .flat_map(|i| {
                let t = i as f64;
                [
                    t * 2.1 + self.random.unit(),
                    (t * 0.3 + phase).sin() * 14.,
                    0.4,
                ]
            })
            .map(num)
            .collect();
        let at = [self.random.unit() * 9000., self.random.unit() * 9000.];
        let mut fields = vec![
            ("points", Any::Array(flat.into())),
            ("color", Any::from("#1a2b3c")),
            ("size", num(4.)),
        ];
        fields.extend(anchor.map(|a| ("pageAnchor", a)));
        self.element(0, at, fields)
    }

    /// Stores `bytes` beside the documents and returns the reference to it.
    fn media(&mut self, bytes: &[u8]) -> Any {
        let digest: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        fs::write(self.root.join(format!("files/{digest}.media")), bytes).unwrap();
        Any::Buffer(Arc::from(
            [b"\0myelin-media:".as_slice(), digest.as_bytes()].concat(),
        ))
    }

    fn page(&mut self) -> (MapPrelim, String) {
        let id = uuid(self.next);
        let fields = vec![
            ("contentFormat", num(3.)),
            ("pageWidth", num(680.)),
            ("pageHeight", num(880.)),
            ("pageMargin", num(48.)),
        ];
        let at = [0., self.next as f64 * 1000.];
        (self.element(3, at, fields), format!("pf-{id}"))
    }
}

fn paragraph(txn: &mut TransactionMut, to: &impl XmlFragment, text: &str) -> XmlTextRef {
    let p = to.push_back(txn, XmlElementPrelim::empty("paragraph"));
    p.push_back(txn, XmlTextPrelim::new(text))
}

/// Text with one bold word in each sentence, written in one pass.
fn prose(txn: &mut TransactionMut, to: &XmlTextRef, sentences: usize) {
    let bold = || [("bold".into(), Any::Map(Arc::new(HashMap::new())))].into();
    let delta = (0..sentences).flat_map(|_| {
        [
            Delta::insert("The quick fox jumps over a lazy dog and "),
            Delta::insert_with("never", bold()),
            Delta::insert(" looks back. "),
        ]
    });
    to.apply_delta(txn, delta);
}

fn anchor(txn: &mut TransactionMut, frame: &str, text: &XmlTextRef, at: u32) -> Any {
    let position = text
        .sticky_index(txn, at, Assoc::After)
        .unwrap()
        .encode_v1();
    let bytes = position
        .into_iter()
        .map(|b| num(f64::from(b)))
        .collect::<Vec<_>>();
    Any::Map(Arc::new(HashMap::from([
        (
            "frameId".into(),
            Any::from(frame.strip_prefix("pf-").unwrap()),
        ),
        ("position".into(), Any::Array(bytes.into())),
        ("x".into(), num(12.)),
        ("y".into(), num(8.)),
        ("spaceBefore".into(), num(0.)),
    ])))
}

fn table(
    txn: &mut TransactionMut,
    to: &XmlFragmentRef,
    rows: usize,
    columns: usize,
) -> Vec<XmlTextRef> {
    let mut cells = Vec::with_capacity(rows * columns);
    let table = to.push_back(txn, XmlElementPrelim::empty("table"));
    for _ in 0..rows {
        let row = table.push_back(txn, XmlElementPrelim::empty("table_row"));
        for _ in 0..columns {
            let cell = row.push_back(txn, XmlElementPrelim::empty("table_cell"));
            cells.push(paragraph(txn, &cell, "cell text"));
        }
    }
    cells
}

fn png(random: &mut Random, len: usize) -> Vec<u8> {
    let mut out =
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x03\x20\0\0\x02\x58\x08\x06\0\0\0".to_vec();
    out.extend(random.bytes(len));
    out
}

fn pdf(random: &mut Random, pages: usize, filler: usize) -> Vec<u8> {
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", i + 3)).collect();
    let mut objects = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        format!("<</Type/Pages/Count {pages}/Kids[{kids}]>>"),
    ];
    objects.extend(
        (0..pages).map(|_| "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]>>".to_string()),
    );
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", i + 1).bytes());
    }
    // An unused stream stands in for the size of real pages.
    offsets.push(out.len());
    out.extend(format!("{} 0 obj\n<</Length {filler}>>stream\n", objects.len() + 1).bytes());
    out.extend(random.bytes(filler));
    out.extend(b"\nendstream\nendobj\n");
    let (xref, count) = (out.len(), offsets.len() + 1);
    out.extend(format!("xref\n0 {count}\n0000000000 65535 f \n").bytes());
    for offset in offsets {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    let trailer = format!("trailer\n<</Size {count}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n");
    out.extend(trailer.bytes());
    out
}

fn fill(maker: &mut Maker, doc: &Doc, workload: &str, n: usize) {
    let elements = doc.get_or_insert_array("elements");
    let mut pages = Vec::new();
    let paged = match workload {
        "pages" => n,
        "long-text" | "tables" | "anchored" | "anchored-cells" => 1,
        _ => 0,
    };
    for _ in 0..paged {
        let (page, name) = maker.page();
        pages.push((page, doc.get_or_insert_xml_fragment(name.as_str()), name));
    }
    let txn = &mut doc.transact_mut();
    match workload {
        "strokes" => {
            for _ in 0..n {
                let stroke = maker.stroke(60, None);
                elements.push_back(txn, stroke);
            }
        }
        "pages" => {
            for (page, body, _) in pages {
                elements.push_back(txn, page);
                for _ in 0..50 {
                    let text = paragraph(txn, &body, "");
                    prose(txn, &text, 5);
                }
            }
        }
        // `n` sentences in one paragraph.
        "long-text" => {
            let (page, body, _) = pages.remove(0);
            elements.push_back(txn, page);
            let text = paragraph(txn, &body, "");
            prose(txn, &text, n);
        }
        // `n` rows of 20 cells in one table.
        "tables" => {
            let (page, body, _) = pages.remove(0);
            elements.push_back(txn, page);
            table(txn, &body, n, 20);
        }
        // `n` strokes, each in its own cell of one table.
        "anchored-cells" => {
            let (page, body, name) = pages.remove(0);
            elements.push_back(txn, page);
            for cell in table(txn, &body, n.div_ceil(4), 4).iter().take(n) {
                let anchor = anchor(txn, &name, cell, 2);
                let stroke = maker.stroke(60, Some(anchor));
                elements.push_back(txn, stroke);
            }
        }
        "anchored" => {
            let (page, body, name) = pages.remove(0);
            elements.push_back(txn, page);
            let texts: Vec<_> = (0..500)
                .map(|_| {
                    let text = paragraph(txn, &body, "");
                    prose(txn, &text, 5);
                    text
                })
                .collect();
            for i in 0..n {
                let anchor = anchor(txn, &name, &texts[i % texts.len()], (i % 200) as u32);
                let stroke = maker.stroke(60, Some(anchor));
                elements.push_back(txn, stroke);
            }
        }
        // Every tenth element repeats the first file.
        "images" => {
            let mut first = None;
            for i in 0..n {
                let data = match &first {
                    Some(data) if i % 10 == 0 => Any::clone(data),
                    _ => {
                        let bytes = png(&mut maker.random, 1 << 20);
                        maker.media(&bytes)
                    }
                };
                first.get_or_insert_with(|| data.clone());
                let fields = vec![
                    ("imageData", data),
                    ("cropX", num(0.)),
                    ("cropY", num(0.)),
                    ("cropW", num(800.)),
                    ("cropH", num(600.)),
                    ("naturalWidth", num(800.)),
                    ("naturalHeight", num(600.)),
                ];
                let image = maker.element(2, [0., i as f64 * 700.], fields);
                elements.push_back(txn, image);
            }
        }
        // `n` files of 100 pages and 10 MB.
        "pdfs" => {
            for i in 0..n {
                let bytes = pdf(&mut maker.random, 100, 10 << 20);
                let data = maker.media(&bytes);
                let pdf = maker.element(4, [i as f64 * 900., 0.], vec![("pdfData", data)]);
                elements.push_back(txn, pdf);
            }
        }
        // `n` recordings of 5 MB with 200 transcript segments.
        "audio" => {
            for i in 0..n {
                let bytes = maker.random.bytes(5 << 20);
                let segments: Vec<Any> = (0..200)
                    .map(|s| {
                        Any::from_json(&format!(
                            r#"{{"startSeconds":{s},"endSeconds":{},"text":"spoken words"}}"#,
                            s + 1
                        ))
                        .unwrap()
                    })
                    .collect();
                let fields = vec![
                    ("audioData", maker.media(&bytes)),
                    ("mimeType", Any::from("audio/webm")),
                    ("duration", num(200.)),
                    ("transcriptSegments", Any::Array(segments.into())),
                ];
                let audio = maker.element(7, [0., i as f64 * 100.], fields);
                elements.push_back(txn, audio);
            }
        }
        // `n` widgets of 50 KB with 5 KB of state.
        "widgets" => {
            for i in 0..n {
                let html = format!(
                    "<!-- {i} -->{}",
                    "<div class=\"card\">text</div>".repeat(1800)
                );
                let fields = vec![
                    ("html", Any::from(html)),
                    ("state", Any::from("s".repeat(5000))),
                ];
                let widget = maker.element(10, [0., i as f64 * 500.], fields);
                elements.push_back(txn, widget);
            }
        }
        _ => panic!("unknown workload"),
    }
}

fn make(workload: &str, n: usize, root: &Path) {
    fs::create_dir_all(root.join("files")).unwrap();
    fs::write(root.join("manifest.json"), br#"{"version":4}"#).unwrap();
    let mut maker = Maker {
        root,
        random: Random(0x9e37_79b9_7f4a_7c15),
        next: 1,
    };
    let doc = Doc::with_options(Options {
        client_id: yrs::ClientID::new(7),
        offset_kind: OffsetKind::Utf16,
        ..Options::default()
    });
    fill(&mut maker, &doc, workload, n);
    let id = uuid(0xffff_ffff);
    let bytes = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    fs::write(root.join(format!("files/{id}.myelin")), bytes).unwrap();
    let node = json!({
        "id": id, "name": "note", "type": "file", "fileType": "mcanvas", "parentId": null,
        "tags": [], "createdAt": 1, "modifiedAt": 1,
    });
    let record = json!({"version": 1, "node": node, "links": [], "restoredFrom": null});
    fs::write(
        root.join(format!("files/{id}.meta.json")),
        record.to_string(),
    )
    .unwrap();
}

fn stages(root: &Path) {
    fn timed<T>(name: &str, work: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let done = work();
        print!("{name} {:.0} ms, ", started.elapsed().as_secs_f64() * 1e3);
        done
    }
    let repository = Repository::open(root).unwrap();
    let id = &repository.list().unwrap().documents[0].id;
    let source = timed("read", || repository.load(id).unwrap());
    let legacy = timed("decode", || {
        Legacy::open(source.base.as_deref(), &source.updates).unwrap()
    });
    let done = timed("convert", || {
        migrate::convert(&legacy, &repository).unwrap()
    });
    let validation = timed("validate", || output::validate(&legacy, &done, &repository));
    let loaded = timed("open", || Document::load(&done.bytes).unwrap());
    let blocks: usize = (loaded.layers().iter())
        .map(|l| loaded.blocks(l.id).len())
        .sum();
    println!(
        "{:.2} MB to {:.2} MB, {blocks} blocks, {} notes, {validation:?}",
        source.base.unwrap_or_default().len() as f64 / 1e6,
        done.bytes.len() as f64 / 1e6,
        done.report.notes.len(),
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["make", workload, n, root] => make(workload, n.parse().unwrap(), Path::new(root)),
        ["stages", root] => stages(Path::new(root)),
        _ => panic!("usage: measure make <workload> <n> <directory> | stages <directory>"),
    }
}
