#[path = "contract_reader.rs"]
mod contract_reader;
use contract_reader::{self as raw, Anchor, Block as RawBlock, Item, Runs};
#[path = "contract/golden.rs"]
mod golden;
use myelin_core::{
    anchor::{BlockAnchorTarget, Hang, Slot, TextSpot},
    block::*,
    code::{Lang, RunItem, RunOutput, RunResult, Stream},
    doc::*,
    node::*,
    shape::Shape,
    stroke::*,
    table::{Align, Table},
    transform::Affine,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};
use yrs::{
    Any, Array, ArrayPrelim, In, Map, MapPrelim, ReadTxn, StateVector, Text, TextPrelim,
    Transact,
};

fn u(id: Id) -> u128 {
    u128::from_be_bytes(*id.as_bytes())
}

fn close(a: &[f32], b: &[f32]) -> bool {
    // Display rounds to a sixteenth, and more than one step may round.
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| (a - b).abs() <= 0.13 + 1e-5 * a.abs())
}

/// Drawn points: core rounds a position to a sixteenth once more, the reader does not.
fn near(a: &[f32], b: &[f32]) -> bool {
    (a[2] - b[2]).abs() <= 1e-5 * a[2].abs()
        && (a[..2].iter().zip(&b[..2])).all(|(a, b)| (a - b).abs() <= 1. / 32. + 4e-7 * a.abs())
}

struct Diff(Vec<String>);

impl Diff {
    fn check(&mut self, what: impl FnOnce() -> String, ok: bool) {
        if !ok {
            self.0.push(what());
        }
    }
    fn eq<T: PartialEq + std::fmt::Debug>(&mut self, what: &str, theirs: T, mine: T) {
        self.check(
            || format!("{what}: document {theirs:?}, reader {mine:?}"),
            theirs == mine,
        );
    }

    fn points(&mut self, what: &str, theirs: &[Sample], mine: &raw::Ink) {
        if mine.dashed {
            return;
        }
        let same = theirs.len() == mine.points.len()
            && theirs.iter().zip(&mine.points).all(|(a, b)| {
                a.color == b.palette
                    // The first point has nothing to connect to, whatever its flag says.
                    && (a.connected == b.connected || std::ptr::eq(b, &mine.points[0]))
                    && near(&a.point, &[b.at[0], b.at[1], b.radius])
            });
        self.check(
            || format!("{what}: {:?}\n  reader {:?}", theirs, mine.points),
            same,
        );
    }

    fn runs(&mut self, what: &str, theirs: &NodeData, mine: &Runs, rich: bool) {
        let mut text = String::new();
        let mut objects = Vec::new();
        let mut marks: Vec<(usize, Marks)> = Vec::new();
        for (content, attrs) in mine {
            let at = text.len();
            match content {
                Ok(s) => {
                    let s = s.replace('\u{1}', " ");
                    text += &if rich {
                        s.replace(['\n', '\r'], " ")
                    } else {
                        s
                    };
                }
                Err(Any::Map(m)) if m.contains_key("block") => text.push('\n'),
                Err(v) => {
                    objects.push((text.len(), v.clone()));
                    text.push(OBJECT);
                }
            }
            push_run(&mut marks, text.len() - at, marks_of(attrs));
        }
        self.eq(&format!("{what} text"), &theirs.text, &text);
        if marks.iter().any(|m| m.1 != Marks::default()) || !theirs.marks.is_empty() {
            self.eq(
                &format!("{what} marks"),
                cover(text.len(), &theirs.marks),
                cover(text.len(), &marks),
            );
        }
        let known: usize = theirs.objects.len() + theirs.inline.len();
        self.eq(&format!("{what} objects"), known, objects.len());
        for (at, latex) in &theirs.objects {
            let found = objects.iter().any(|(o, v)| {
                o == at && matches!(v, Any::Map(m) if m.get("latex") == Some(&Any::from(latex.as_str())))
            });
            self.check(|| format!("{what} formula {latex}"), found);
        }
        for (at, theirs) in &theirs.inline {
            let mine = objects.iter().find(|o| o.0 == *at).map(|o| &o.1);
            let same = mine.is_some_and(|v| match (theirs, inline_of(v)) {
                (InlineObject::Opaque(b), None) => {
                    let mut b = yrs::encoding::read::Cursor::new(b);
                    Any::decode(&mut b).ok().as_ref() == Some(v)
                }
                (theirs, mine) => Some(theirs) == mine.as_ref(),
            });
            self.check(|| format!("{what} {theirs:?}, reader {mine:?}"), same);
        }
    }
}

fn inline_of(v: &Any) -> Option<InlineObject> {
    let Any::Map(m) = v else { return None };
    let text = |k: &str| match m.get(k) {
        Some(Any::String(s)) => Some(s.to_string()),
        _ => None,
    };
    let maybe = |k: &str| match m.get(k)? {
        Any::Null => Some(None),
        _ => text(k).map(Some),
    };
    match (&*text("type")?, m.len()) {
        ("hardBreak", 1) => Some(InlineObject::HardBreak),
        ("mention", 3) => Some(InlineObject::Mention {
            id: text("id")?,
            label: text("label")?,
        }),
        ("noteLink", 4) => Some(InlineObject::NoteLink {
            title: text("title")?,
            note_id: maybe("noteId")?,
            page_frame_id: maybe("pageFrameId")?,
        }),
        _ => None,
    }
}

/// A text kind as the node table describes it, from a record's or a cell block's fields.
fn kind_of(name: &str, get: &dyn Fn(&str) -> Option<Any>) -> Option<Kind> {
    let text = |k: &str| match get(k) {
        Some(Any::String(s)) => s.to_string(),
        _ => String::new(),
    };
    let number = |k: &str| match get(k) {
        Some(Any::Number(n)) => n.as_f64().filter(|n| n.is_finite()),
        _ => None,
    };
    let level =
        |lo: f64, hi: f64| number("level").map_or(lo, |v| v.trunc().clamp(lo, hi)) as u8;
    Some(match name {
        "p" => Kind::Para,
        "h" => Kind::Heading(level(1., 6.)),
        "quote" => Kind::Quote {
            callout: Some(text("callout")).filter(|c| !c.is_empty()),
        },
        "bullet" => Kind::Bullet {
            level: level(0., 4.),
        },
        "ordered" => Kind::Ordered {
            level: level(0., 4.),
            start: number("start")
                .filter(|n| n.fract() == 0. && (0. ..=u32::MAX.into()).contains(n))
                .map_or(1, |n| n as u32),
        },
        "task" => Kind::Task {
            level: level(0., 4.),
            checked: get("checked") == Some(Any::Bool(true)),
        },
        "code" => Kind::Code {
            lang: text("lang"),
            id: None,
        },
        "math" => Kind::Math,
        "mermaid" => Kind::Mermaid,
        _ => return None,
    })
}

fn cell_kind(v: &Any) -> Kind {
    let get = |k: &str| match v {
        Any::Map(m) => m.get(k).cloned(),
        _ => None,
    };
    let mut kind = match get("kind") {
        Some(Any::String(name)) => kind_of(&name, &get),
        _ => None,
    }
    .unwrap_or(Kind::Para);
    if let (Kind::Code { id, .. }, Some(Any::String(s))) = (&mut kind, get("id")) {
        *id = raw::id_of(&s).map(Id::from_u128);
    }
    kind
}

fn props(p: &Props) -> BTreeMap<String, Any> {
    let value = |p: &Prop| match p {
        Prop::Num(n) => Any::from(*n),
        Prop::Str(s) => Any::from(s.as_str()),
        Prop::Bool(b) => Any::from(*b),
    };
    p.iter().map(|(k, p)| (k.clone(), value(p))).collect()
}

fn marks_of(attrs: &BTreeMap<String, Any>) -> Marks {
    let is = |k: &str, on: bool| attrs.get(k) == Some(&Any::Bool(on));
    let text = |v: Option<&Any>| match v {
        Some(Any::String(s)) => Some(s.clone()),
        _ => None,
    };
    let number = |k: &str| match attrs.get(k) {
        Some(Any::Number(n)) => n.as_f64(),
        _ => None,
    };
    Marks {
        bold: is("bold", true),
        italic: is("italic", true),
        strike: is("strike", true),
        underline: is("underline", true),
        code: is("code", true),
        unbold: is("bold", false),
        unitalic: is("italic", false),
        extra: None,
    }
    .with(|e| {
        (e.link, e.title) = match attrs.get("link") {
            Some(Any::Map(m)) => (text(m.get("href")), text(m.get("title"))),
            v => (text(v), None),
        };
        e.color = number("color").map(|v| v as u8);
        e.size = number("fontSize").map(|v| v as u16);
        e.family = text(attrs.get("fontFamily"));
    })
}

/// Every difference between the projection and what the independent reader makes of the snapshot.
fn differences(doc: &Document) -> Vec<String> {
    let canvas = raw::read(&doc.encode()).expect("the reader opens the snapshot");
    let mut d = Diff(Vec::new());
    d.eq(
        "layers",
        doc.layers()
            .iter()
            .map(|l| (u(l.id), l.visible, doc.layer_locked(l.id)))
            .collect::<Vec<_>>(),
        canvas
            .layers
            .iter()
            .map(|l| (l.id, l.visible, l.locked))
            .collect(),
    );
    d.eq(
        "palette",
        doc.colors(),
        canvas.palette.iter().map(|(k, v)| (*k, *v)).collect(),
    );
    let style = doc.canvas_style();
    let named = |k: &str| match canvas.style.get(k) {
        Some(Any::String(s)) => Some(s.to_string()),
        _ => None,
    };
    let one_of = |k: &str, known: &[&str]| named(k).filter(|v| known.contains(&&**v));
    let modes = ["theme", "custom"];
    d.eq(
        "canvas style",
        [
            style.pattern.map(|p| p.name().to_owned()),
            style.background_mode.map(|m| m.name().to_owned()),
            style.background,
            style.pattern_mode.map(|m| m.name().to_owned()),
            style.pattern_color,
        ],
        [
            one_of("pattern", &["grid", "dots", "lines", "blank", "image"]),
            one_of("backgroundMode", &modes),
            named("background"),
            one_of("patternMode", &modes),
            named("patternColor"),
        ],
    );
    let tile = match canvas.style.get("tile") {
        Some(Any::Null) => Some(None),
        Some(Any::Array(a)) => match &a[..] {
            [media, Any::Number(w), Any::Number(h)] => {
                let size = [w, h].map(|v| v.as_f64().unwrap() as f32);
                raw::digest(media)
                    .filter(|_| size.iter().all(|v| *v > 0. && *v <= 256.))
                    .map(|blob| Some((blob, size)))
            }
            _ => None,
        },
        _ => None,
    };
    let theirs = style
        .tile
        .map(|t| t.map(|t| (t.blob.to_string(), t.world_size)));
    d.eq("canvas tile", theirs, tile);
    for (l, mine) in doc.layers().iter().zip(&canvas.layers) {
        let mut theirs = Vec::new();
        for run in l.paint_order() {
            match run {
                PaintRun::Block(id) => theirs.push(Err(id)),
                PaintRun::Ink(_, ids) => theirs.extend(ids.iter().map(|&id| Err(id))),
                // A hidden record keeps its slot but has no UUID.
                PaintRun::Strokes(r) => {
                    theirs.extend(r.filter(|i| doc.stroke_id(l.id, *i).is_some()).map(Ok));
                }
            }
        }
        d.eq(
            "paint order",
            theirs
                .iter()
                .map(|i| match i {
                    Ok(i) => doc.stroke_id(l.id, *i).map_or(0, u),
                    Err(id) => u(*id),
                })
                .collect::<Vec<_>>(),
            mine.items
                .iter()
                .map(|i| match i {
                    Item::Stroke(s) => s.id,
                    Item::Block(b) => b.id,
                    Item::Attached(id) => *id,
                })
                .collect(),
        );
        for (theirs, mine) in theirs.iter().zip(&mine.items) {
            match (theirs, mine) {
                (Ok(index), Item::Stroke(s)) => {
                    let e = ElementHandle::Stroke {
                        layer: l.id,
                        index: *index,
                    };
                    let shown = doc.display_stroke(l.id, *index);
                    d.eq("drawn", shown.is_some(), s.drawn);
                    if let Some(shown) = shown.filter(|_| s.drawn) {
                        let shown: Vec<_> = shown.samples().collect();
                        d.points(&format!("stroke {:x}", s.id), &shown, s);
                    }
                    if let Some((pen, input)) = &s.pen {
                        let theirs = doc.stroke_source(l.id, *index).map(|(style, input)| {
                            let sample = |i: &InputSample| [i.pos[0], i.pos[1], i.pressure];
                            let input: Vec<_> = input.iter().map(sample).collect();
                            (style, input)
                        });
                        let mine = input.clone().filter(|i| !i.is_empty()).map(|input| {
                            let style = Style {
                                width: pen.width,
                                pressure: pen.pressure,
                                dashed: pen.dashed,
                                streamline_px: pen.streamline,
                                zoom: pen.zoom,
                                scale: pen.scale,
                                map: pen.map,
                                pipeline: pen.pipeline,
                            };
                            (style, input)
                        });
                        d.eq("pen input", theirs, mine);
                    }
                    d.eq(
                        "stroke lock",
                        doc.is_locked(&e),
                        doc.layer_locked(l.id) || s.locked,
                    );
                    let thickness = [doc.ink_thickness(&e), s.thickness];
                    d.check(
                        || format!("thickness {thickness:?}"),
                        close(
                            &thickness[0].map_or(vec![], |t| vec![t]),
                            &thickness[1].map_or(vec![], |t| vec![t]),
                        ),
                    );
                    for alias in &s.aliases {
                        let id = raw::id_text(*alias).parse().unwrap();
                        d.eq("alias", l.stroke_index(id), Some(*index));
                    }
                }
                (Err(id), Item::Block(b)) if u(*id) == b.id => block(&mut d, doc, *id, b),
                _ => {}
            }
        }
    }
    let pdf_ink: Vec<_> = canvas.pdf_ink.iter().filter(|i| i.1.drawn).collect();
    let theirs = doc.pdf_ink().into_iter().map(|i| (u(i.page), i));
    for (t, mine) in theirs.zip(&pdf_ink) {
        d.eq("PDF ink", (t.0, u(t.1.id)), (mine.0, mine.1.id));
        d.points("PDF ink", &samples(&t.1.points, &t.1.wide), &mine.1);
    }
    d.eq("PDF ink", doc.pdf_ink().len(), pdf_ink.len());
    let fallback: Vec<_> = canvas.fallback.iter().filter(|i| i.1.drawn).collect();
    d.eq("fallback ink", doc.fallback_ink().len(), fallback.len());
    for (t, mine) in doc.fallback_ink().iter().zip(&fallback) {
        d.eq("fallback ink", (u(t.layer), u(t.id)), (mine.0, mine.1.id));
        d.points("fallback ink", &samples(&t.points, &t.wide), &mine.1);
    }
    d.0
}

fn samples(packed: &[[u32; 2]], wide: &[Sample]) -> Vec<Sample> {
    let packed = packed.iter().map(|w| {
        let (point, color, connected) = unpack(*w);
        Sample {
            point,
            color,
            connected,
        }
    });
    packed.chain(wide.iter().copied()).collect()
}

fn block(d: &mut Diff, doc: &Document, id: Id, mine: &RawBlock) {
    let theirs = doc.find_block(id).unwrap().1;
    let what = format!("{} {id}", mine.kind);
    let number = |k: &str| match mine.fields.get(k) {
        Some(Any::Number(n)) => n.as_f64().unwrap() as f32,
        _ => f32::NAN,
    };
    // A block's colour is truncated and clamped, and anything invalid is 0.
    let shade = Some(number("color")).filter(|c| c.is_finite());
    let shade = shade.map_or(0., |c| c.trunc().clamp(0., u32::MAX as f32));
    let string = |k: &str| match mine.fields.get(k) {
        Some(Any::String(s)) => s.to_string(),
        _ => String::new(),
    };
    let yes = |k: &str| mine.fields.get(k) == Some(&Any::Bool(true));
    d.eq(
        &format!("{what} transform"),
        (
            theirs.transform.translation(),
            theirs.transform.scale(),
            theirs.transform.radians(),
        ),
        (mine.translation, mine.scale, mine.rotation),
    );
    // The layout of the text an anchored block hangs in is not stored.
    let laid_out = doc.origins().values().any(|o| *o != [0.; 2]);
    d.check(
        || format!("{what} rect {:?} {:?}", theirs.rect, mine.rect),
        close(&theirs.rect, &mine.rect) || theirs.anchor.is_some() && laid_out,
    );
    match (&theirs.anchor, &mine.anchor) {
        (None, None) => {}
        (
            Some(a),
            Some(Anchor::Pdf {
                frame,
                page,
                at,
                reference,
                world,
            }),
        ) => {
            let BlockAnchorTarget::Pdf(p) = &a.target else {
                panic!()
            };
            d.eq(
                "PDF anchor",
                (u(a.frame), u(p.page), p.point, p.reference_scale, p.world),
                (*frame, *page, *at, *reference, *world),
            );
        }
        (
            Some(a),
            Some(Anchor::Text {
                frame,
                node,
                spot,
                gap,
                before,
                shared,
                at,
                world,
            }),
        ) => {
            let BlockAnchorTarget::Text(p) = &a.target else {
                panic!()
            };
            d.eq(
                "anchor",
                (u(a.frame), a.d, a.fallback, p.space_before),
                (*frame, *at, *world, *before),
            );
            let theirs = p.shared.as_ref().map(|s| (u(s.id), s.height));
            d.eq(
                "anchor space",
                (p.makes_space, theirs),
                (gap.is_some(), shared.zip(gap.flatten())),
            );
            let slots = doc.page_slots(a.frame);
            if let Some(slot) = slots.iter().find(|s| s.id == id) {
                d.eq("anchor node", slot.node, node.unwrap_or(0));
                d.eq("anchor spot", spot_of(slot), *spot);
            }
        }
        (a, b) => d.0.push(format!("{what} anchor {a:?} {}", b.is_some())),
    }
    let e = ElementHandle::Block(id);
    let layer = doc.find_block(id).unwrap().0;
    d.eq(
        "block lock",
        doc.is_locked(&e),
        mine.locked || doc.layer_locked(layer),
    );
    match &theirs.kind {
        BlockKind::Text { text, size, color } => {
            let data = NodeData {
                marks: doc
                    .text_block_runs(id)
                    .unwrap()
                    .into_iter()
                    .map(|(s, m)| (s.len(), m))
                    .collect(),
                ..NodeData::plain(
                    Kind::Code {
                        lang: "".into(),
                        id: None,
                    },
                    text,
                )
            };
            d.runs(&what, &data, &mine.text, false);
            d.eq(&what, [*size, *color as f32], [number("size"), shade]);
            let face = doc.text_face(id);
            d.eq(
                &what,
                (face.family.as_deref().unwrap_or(""), face.bold, face.italic),
                (&*string("fontFamily"), yes("bold"), yes("italic")),
            );
        }
        BlockKind::Latex { src, color } => {
            d.eq(&what, (src.clone(), *color as f32), (string("src"), shade));
        }
        BlockKind::Flag { type_id, label } => d.eq(
            &what,
            (type_id.clone(), label.clone()),
            (string("flagTypeId"), string("label")),
        ),
        BlockKind::Image(i) => {
            d.eq(
                &what,
                i.blob.to_string(),
                raw::digest(&mine.fields["blob"]).unwrap(),
            );
            let crop = ["cropX", "cropY", "cropW", "cropH"].map(number);
            d.eq(&what, i.crop, crop);
            d.eq(
                &what,
                i.source_size.map(|v| v as f32),
                ["sourceWidth", "sourceHeight"].map(number),
            );
            let url = match mine.fields.get("sourceUrl") {
                Some(Any::String(s)) => Some(s.to_string()),
                _ => None,
            };
            d.eq(&what, &i.source_url, &url);
        }
        BlockKind::Shape {
            shape,
            color,
            size,
            dashed,
            filled,
        } => {
            d.eq(
                &what,
                (shape.name().to_owned(), *size, *color as f32),
                (string("shape"), number("size"), shade),
            );
            d.eq(&what, (*dashed, *filled), (yes("dashed"), yes("filled")));
            let points = match mine.fields.get("pts") {
                Some(Any::Buffer(b)) => b
                    .chunks(4)
                    .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
                    .collect(),
                _ => vec![],
            };
            d.eq(&what, shape.unit_points(), points);
        }
        BlockKind::Audio { transcript, .. } => {
            d.eq(
                &what,
                transcript
                    .iter()
                    .map(|s| (s.start, s.end, s.text.clone()))
                    .collect::<Vec<_>>(),
                mine.captions
                    .iter()
                    .map(|c| (c.1[0] as f32, c.1[1] as f32, c.2.clone()))
                    .collect(),
            );
            let theirs = doc.audio_source(id).map(|s| {
                let names = [s.codec, s.mime_type, s.file_name];
                (s.blob.to_string(), names, s.duration)
            });
            let source = match mine.fields.get("audio_source") {
                Some(Any::Array(a)) => raw::recording(a),
                _ => None,
            };
            d.eq(&what, theirs, source);
            let claim = Some(string("transcribingPeerId"))
                .filter(|c| !c.is_empty() && mine.captions.is_empty());
            d.eq(&what, doc.audio_claim(id).map(|c| c.to_string()), claim);
            let creator = string("creatorPeerId");
            let own = !creator.is_empty() && creator == doc.peer_id();
            d.eq(&what, doc.is_local_audio(id), own);
        }
        BlockKind::CodeOutput { source, sizing } => {
            let saved = Some(string("saved")).filter(|s| !s.is_empty());
            let link = raw::id_of(&string("page")).zip(raw::id_of(&string("code")));
            let pinned = saved.is_some() || yes("detached");
            let manual = mine.fields.get("auto_size") == Some(&Any::Bool(false));
            d.eq(
                &what,
                (
                    source.placement() == OutputPlacement::Pinned,
                    *sizing == Sizing::Manual,
                ),
                (pinned, manual),
            );
            let live = match source {
                OutputSource::Live { frame, node, .. } => Some((u(*frame), u(*node))),
                _ => None,
            };
            d.eq(&what, live, link.filter(|_| saved.is_none()));
            if let OutputSource::Snapshot(run) = source {
                let mine = saved.as_deref().map(|s| serde_json::from_str(s).unwrap());
                d.eq(&what, serde_json::to_value(run).ok(), mine);
            }
            d.eq(&what, doc.saved_output_payload(id), saved);
            let authored = match mine.fields.get("provenance") {
                Some(Any::Buffer(b)) if b.len() == 32 => {
                    let id = |b: &[u8]| u128::from_be_bytes(b.try_into().unwrap());
                    Some((id(&b[..16]), id(&b[16..]))).filter(|p| p.0 != 0 && p.1 != 0)
                }
                _ => None,
            };
            let theirs = doc.output_provenance(id).map(|p| (u(p.frame), u(p.node)));
            d.eq(&what, theirs, authored.or(live));
        }
        BlockKind::Widget {
            html,
            state,
            sizing,
        } => {
            let stored = |k: &str| match mine.fields.get(k) {
                Some(Any::String(s)) => Some(s.to_string()),
                _ => None,
            };
            let manual = mine.fields.get("auto_size") == Some(&Any::Bool(false));
            d.eq(
                &what,
                (
                    html.to_string(),
                    state.as_deref().map(str::to_owned),
                    *sizing == Sizing::Manual,
                ),
                (string("html"), stored("state"), manual),
            );
        }
        BlockKind::Pdf { blob, .. } => {
            let media = match &mine.fields["pdfSource"] {
                Any::Array(a) => raw::digest(&a[0]),
                _ => None,
            };
            d.eq(&what, Some(blob.to_string()), media);
            let name = doc.pdf_file_name(id).unwrap_or_default();
            d.eq(&what, name, string("pdfFileName"));
            let row = string("pdfLayout") == "horizontal";
            d.eq(&what, doc.pdf_horizontal(id), row);
            for p in doc.pdf_original_pages(id).unwrap() {
                let mine = match mine.page_text.get(&p.id.to_string()) {
                    Some(Any::String(s)) => Some(s.to_string()),
                    _ => None,
                };
                d.eq(&what, doc.pdf_extracted_text(id, p.id), mine);
            }
            let pages = doc.pdf_pages(id).unwrap();
            d.eq(
                &what,
                pages
                    .iter()
                    .map(|p| {
                        let source = match p.source {
                            PdfPageSource::Original(i) => Some(i as usize),
                            PdfPageSource::Blank => None,
                        };
                        (u(p.id), source, p.size)
                    })
                    .collect::<Vec<_>>(),
                mine.pages.clone(),
            );
            for p in &pages {
                let theirs = doc.pdf_page_rect(id, p.id).map_or(vec![], |r| r.0.to_vec());
                let mine = raw::page_rect(mine, u(p.id)).map_or(vec![], |r| r.to_vec());
                d.check(
                    || format!("{what} {theirs:?} {mine:?}"),
                    close(&theirs, &mine),
                );
            }
        }
        BlockKind::Page(p) => {
            d.eq(
                &what,
                (p.page_h, p.margin),
                (
                    number("page_h"),
                    Some(number("margin"))
                        .filter(|m| (0. ..=192.).contains(m))
                        .unwrap_or(48.),
                ),
            );
            let name = Some(string("name")).filter(|n| !n.trim().is_empty());
            let spacing = LineSpacing::parse(&string("lineSpacing"));
            let layout = match string("layout").as_str() {
                "continuous" => Layout::Continuous,
                _ => Layout::Vertical,
            };
            let preset = match string("preset").as_str() {
                "letter" => Some(Preset::Letter),
                "a4" => Some(Preset::A4),
                _ => None,
            };
            d.eq(
                &what,
                (&*p.name, p.preset, p.layout, p.page_numbers, p.line_spacing),
                (
                    name.as_deref().unwrap_or("Page Frame"),
                    preset,
                    layout,
                    yes("page_numbers"),
                    spacing.unwrap_or_default(),
                ),
            );
            d.eq(
                &what,
                p.nodes.iter().map(|n| u(n.id)).collect::<Vec<_>>(),
                mine.nodes.iter().map(|n| n.id).collect(),
            );
            for (n, m) in p.nodes.iter().zip(&mine.nodes) {
                node(d, n, m);
            }
            let ink_slots = mine
                .ink
                .iter()
                .map(|i| (i.ink.id, i.node, i.gap, i.shared, i.ink.dashed, i.spot));
            let slots: Vec<Slot> = doc.page_slots(id);
            let own: Vec<_> = slots.iter().take(p.ink.len()).collect();
            d.eq("page ink", own.len(), ink_slots.len());
            for (s, m) in own.iter().zip(ink_slots) {
                d.eq("slot", (u(s.id), s.node, s.shared.map(u)), (m.0, m.1, m.3));
                d.eq("spot", spot_of(s), m.5);
                let gaps = [s.gap, m.2].map(|g| g.map_or(vec![], |g| vec![g]));
                d.check(|| format!("gap {gaps:?}"), m.4 || close(&gaps[0], &gaps[1]));
            }
            for (i, m) in p.ink.iter().zip(&mine.ink) {
                d.points("page ink", &samples(&i.points, &i.wide), &m.ink);
            }
        }
    }
}

fn spot_of(s: &Slot) -> Option<raw::Spot> {
    s.spot.map(|t| (t.cell, t.at, t.drop))
}

fn node(d: &mut Diff, n: &Node, m: &raw::Node) {
    let what = format!("node {}", n.id);
    let (name, level) = match &n.kind {
        Kind::Para => ("p", 0),
        Kind::Heading(l) => ("h", *l),
        Kind::Quote { .. } => ("quote", 0),
        Kind::Bullet { level } => ("bullet", *level),
        Kind::Ordered { level, .. } => ("ordered", *level),
        Kind::Task { level, .. } => ("task", *level),
        Kind::Code { .. } => ("code", 0),
        Kind::Math => ("math", 0),
        Kind::Mermaid => ("mermaid", 0),
        Kind::Figure { .. } => ("figure", 0),
        Kind::Rule => ("rule", 0),
        Kind::Break => ("break", 0),
        Kind::Table(_) => ("table", 0),
    };
    d.eq(&what, (name, level), (&*m.kind, m.level));
    // Kinds that are not rich ignore attributes a concurrent edit left on their text.
    let mut shown = m.runs.clone();
    if !n.kind.is_rich() {
        shown.iter_mut().for_each(|run| run.1.clear());
    }
    d.runs(&what, &n.data(), &shown, n.kind.is_rich());
    d.eq(&what, props(&n.style), m.style.clone());
    let field = |k: &str| m.fields.get(k).cloned();
    if let Some(kind) = kind_of(&m.kind, &field) {
        d.eq(&what, &n.kind, &kind);
    }
    if let Kind::Figure {
        src,
        alt,
        width,
        aspect,
        caption,
    } = &n.kind
    {
        d.runs("caption", caption, &m.caption, true);
        let text = |k: &str| match field(k) {
            Some(Any::String(s)) => s.to_string(),
            Some(v) => raw::digest(&v).map_or(String::new(), |d| format!("blob:{d}")),
            None => String::new(),
        };
        let number = |k: &str| match field(k) {
            Some(Any::Number(n)) => n.as_f64().map(|v| v as f32),
            _ => None,
        };
        d.eq(
            &what,
            (src, alt, *width, *aspect),
            (
                &text("src"),
                &text("alt"),
                number("width").filter(|w| (0.15..1.).contains(w)),
                number("aspect").filter(|a| a.is_finite() && *a > 0.),
            ),
        );
    }
    let (Kind::Table(t), Some(m)) = (&n.kind, &m.table) else {
        return;
    };
    d.eq("columns", &t.columns, &m.columns);
    d.eq("ratios", &t.ratios, &m.ratios);
    d.eq("head", &t.head, &m.head);
    let align = t.align.iter().map(|a| match a {
        Align::None => "",
        Align::Left => "left",
        Align::Center => "center",
        Align::Right => "right",
    });
    d.eq("align", align.collect::<Vec<_>>(), {
        let known = |a: &'_ String| ["left", "center", "right"].into_iter().find(|k| k == a);
        m.align.iter().map(|a| known(a).unwrap_or("")).collect()
    });
    d.eq(
        "column style",
        t.col_style.iter().map(props).collect(),
        m.style.clone(),
    );
    let widths = m.widths.iter().map(|((r, c), w)| (*r, *c, *w)).collect();
    d.eq("widths", &t.widths, &widths);
    d.eq("rows", t.row_count(), m.rows.len().max(1));
    for (r, row) in m.cells.iter().enumerate() {
        for (c, cell) in row.iter().enumerate() {
            if cell.span != [0, 0] {
                d.eq(&format!("span {r},{c}"), t.span(r, c), cell.span);
            }
            d.runs(
                &format!("cell {r},{c}"),
                &t.content(r, c),
                &cell.runs,
                false,
            );
            let data = t.data(r, c);
            d.eq("cell header", data.and_then(|d| d.header), cell.header);
            let spacing = data.and_then(|d| d.spacing).map(|s| s.as_str().to_owned());
            d.eq("cell spacing", spacing, cell.spacing.clone());
            let mut at = 0;
            let mut kinds = vec![(0, cell.kind.as_ref().map_or(Kind::Para, cell_kind))];
            for (content, _) in &cell.runs {
                if let Err(Any::Map(m)) = content
                    && let Some(kind) = m.get("block")
                {
                    kinds.push((at, cell_kind(kind)));
                }
                at += content.as_ref().map_or(1, String::len);
            }
            let first = data.and_then(|d| d.kind.clone()).unwrap_or(Kind::Para);
            let breaks = data.into_iter().flat_map(|d| d.breaks.iter().cloned());
            d.eq(
                "cell kinds",
                [(0, first)].into_iter().chain(breaks).collect(),
                kinds,
            );
        }
    }
}

#[track_caller]
fn agree(doc: &Document) {
    let found = differences(doc);
    assert!(found.is_empty(), "{}", found.join("\n"));
    let reopened = Document::load(&doc.encode()).unwrap();
    let found = differences(&reopened);
    assert!(found.is_empty(), "after reopening: {}", found.join("\n"));
}

fn sync(a: &mut Document, b: &mut Document) {
    let (ua, ub) = (a.encode(), b.encode());
    a.apply_snapshot(&ub).unwrap();
    b.apply_snapshot(&ua).unwrap();
}

fn pen(points: &[P3], color: u8, dashed: bool) -> Encoded {
    let style = Style {
        width: 6.,
        pressure: true,
        dashed,
        streamline_px: 4.,
        zoom: 1.5,
        scale: 1.,
        map: None,
        pipeline: PIPELINE,
    };
    let input = points.iter().map(|p| InputSample {
        pos: [p[0], p[1]],
        pressure: 0.5,
    });
    let line = from_pen_points(points, color, None).unwrap();
    encode_record(Some(style), &line, &input.collect::<Vec<_>>())
}

fn stroke(layer: LayerId, index: u32) -> ElementHandle {
    ElementHandle::Stroke { layer, index }
}

fn find(doc: &Document, id: Id) -> ElementHandle {
    let at = |l: &Layer| Some(stroke(l.id, l.stroke_index(id)?));
    doc.layers().iter().find_map(at).unwrap()
}

/// Two layers of ink edited and cut by two people who only meet at the end.
#[test]
fn ink_from_two_replicas_reads_the_same_without_our_codecs() {
    let mut a = Document::new();
    let (low, high) = (a.add_layer(), a.add_layer());
    for i in 0..4 {
        let y = i as f32 * 40.;
        a.add_stroke(
            low,
            &pack_stroke(&[[0., y, 1.], [240.5, y + 7., 2.]], 1 | HIGHLIGHT),
        );
    }
    let line: Vec<P3> = (0..9)
        .map(|i| [i as f32 * 25., 200. + i as f32, 20.])
        .collect();
    a.add_stroke_geometry(low, &pen(&line, 3, false)).unwrap();
    a.add_stroke_geometry(low, &pen(&line, 4, true)).unwrap();
    let far = from_pen_points(&[[200_000., 5., 90.], [200_300., 60., 90.]], 2, None).unwrap();
    a.add_stroke_geometry(high, &far).unwrap();
    a.add_block(
        low,
        [10., 10., 50., 50.],
        BlockKind::Shape {
            shape: Shape::Line([[0., 0.], [1., 1.]]),
            color: 2,
            size: 3.,
            dashed: true,
            filled: false,
        },
    )
    .unwrap();
    a.enable_canvas_history();
    let mut b = Document::load(&a.encode()).unwrap();
    b.enable_canvas_history();
    agree(&a);

    let pen_id = a.stroke_id(low, 4).unwrap();
    a.translate_strokes(low, &[0, 1], [3.5, -2.]);
    a.cut_strokes(low, &[([80., 0.], 6.), ([90., 203.], 6.)]);
    a.cut_strokes(low, &[([160., 5.], 4.)]);
    b.cut_strokes(
        low,
        &[([84., 2.], 6.), ([150., 85.], 9.), ([150., 45.], 5.)],
    );
    b.recolor_strokes(low, &[0, 2], 5);
    let e = find(&b, pen_id);
    b.set_ink_thickness(&[e], 11.);
    let colour = b.declare_color([1, 2, 3, 255]);
    b.add_stroke(
        low,
        &pack_stroke(&[[0., 300., 1.], [50., 300., 1.]], colour),
    );
    agree(&a);
    agree(&b);
    sync(&mut a, &mut b);
    agree(&a);
    agree(&b);

    // Moves, stacking, a stretch, a nested cut, an undo and a layer that goes away.
    let first = a.stroke_id(low, 0).unwrap();
    let shape = a.blocks(low)[0].id;
    assert!(a.move_to_layer(&find(&a, first), high));
    assert!(a.reorder(low, &[ElementHandle::Block(shape)], false));
    let turned = Affine::between([0., 0., 10., 10.], [5., 5., 20., 10.]);
    let i = b.layers()[0].strokes() - 1;
    assert_eq!(b.transform_strokes(low, &[2, i], turned), 2);
    b.cut_strokes(low, &[([60., 40.], 5.), ([100., 40.], 5.)]);
    let e = stroke(low, 2);
    b.set_locked(&e, true);
    let far = b.stroke_id(high, 0).unwrap();
    assert!(b.move_to_layer(&find(&b, far), low));
    assert!(b.reorder(low, &[find(&b, far)], false));
    b.remove_stroke(low, 0);
    assert!(b.canvas_undo(false));
    sync(&mut a, &mut b);
    agree(&a);
    agree(&b);
    a.move_layer(low, 1);
    b.remove_layer(high);
    sync(&mut a, &mut b);
    agree(&a);
    agree(&b);
}

fn edit_ink(d: &mut Document, pick: &mut dyn FnMut(usize) -> usize) {
    let layers: Vec<_> = d.layers().iter().map(|l| (l.id, l.strokes())).collect();
    let (layer, n) = layers[pick(layers.len())];
    let other = layers[pick(layers.len())].0;
    let [x, y] = [pick(300) as f32, pick(200) as f32];
    if n < 3 {
        let line = [[x, y, 2.], [x + 120., y + 30., 3.], [x + 40., y + 90., 1.]];
        if pick(2) == 0 {
            d.add_stroke(layer, &pack_stroke(&line, pick(9) as u8));
        } else {
            d.add_stroke_geometry(layer, &pen(&line, pick(9) as u8, pick(4) == 0));
        }
        return;
    }
    let i = pick(n as usize) as u32;
    let e = stroke(layer, i);
    let affine = Affine::between([0., 0., 10., 10.], [x / 9., 3., 5. + x / 20., 5. + y / 20.]);
    match pick(9) {
        0 => _ = d.translate_strokes(layer, &[i], [x - 150., y - 100.]),
        1 => _ = d.recolor_strokes(layer, &[i], pick(9) as u8),
        2 => _ = d.transform_strokes(layer, &[i], affine),
        3 => _ = d.move_to_layer(&e, other),
        4 => _ = d.reorder(layer, &[e], pick(2) == 0),
        5 => d.set_ink_thickness(&[e], 1. + x / 10.),
        6 => _ = d.canvas_undo(pick(3) == 0),
        _ => _ = d.cut_strokes(layer, &[([x, y], 12.), ([y, x], 12.)]),
    }
}

fn figure() -> Kind {
    Kind::Figure {
        src: "https://example.com/a.png".into(),
        alt: "alt".into(),
        width: Some(0.5),
        aspect: Some(1.5),
        caption: Box::new(NodeData::plain(Kind::Para, "caption")),
    }
}

fn merged() -> Table {
    let mut t = Table::blank(2, 3);
    t.data_mut(0, 1).span = [2, 2];
    t.widths = vec![(0, 0, 70), (0, 1, 80), (0, 2, 90)];
    t
}

fn add_media(
    d: &mut Document,
    layer: LayerId,
    [x, y]: [f32; 2],
    page: Id,
    pick: &mut dyn FnMut(usize) -> usize,
) {
    let kind = match pick(5) {
        0 => BlockKind::Shape {
            shape: [
                Shape::Line([[0., 1.], [1., 0.25]]),
                Shape::Triangle([[0., 1.], [1., 1.], [0.3, 0.]]),
                Shape::Quad([[0., 0.2], [1., 0.], [0.9, 1.], [0.1, 0.8]]),
                Shape::Ellipse,
            ][pick(4)]
            .clone(),
            color: pick(9) as u32,
            size: 1. + y,
            dashed: pick(2) == 0,
            filled: pick(2) == 0,
        },
        1 => BlockKind::Image(ImageBlock {
            blob: d.blobs.insert(b"image".as_slice().into()),
            source_size: [640, 480],
            crop: [x, y, 20.5, 30.],
            source_url: (pick(2) == 0).then(|| format!("https://a.b/{x}.png")),
        }),
        2 => BlockKind::Audio {
            blob: None,
            transcript: vec![],
        },
        3 => BlockKind::Widget {
            html: format!("<p>{x}</p>").into(),
            state: (pick(2) == 0).then(|| y.to_string().into()),
            sizing: Sizing::Automatic,
        },
        _ => {
            let node = d
                .find_block(page)
                .and_then(|_| d.nodes(page).first().map(|n| n.id));
            let placement = OutputPlacement::Attached;
            BlockKind::CodeOutput {
                source: match node {
                    Some(node) => OutputSource::Live {
                        frame: page,
                        node,
                        placement,
                    },
                    None => OutputSource::Empty { placement },
                },
                sizing: Sizing::Automatic,
            }
        }
    };
    d.add_block(layer, [x, y, 40., 30.], kind);
}

fn edit_media(d: &mut Document, pick: &mut dyn FnMut(usize) -> usize) {
    let media: Vec<_> = d
        .layers()
        .iter()
        .flat_map(|l| d.blocks(l.id))
        .cloned()
        .filter(|b| {
            matches!(
                b.kind,
                BlockKind::Audio { .. }
                    | BlockKind::CodeOutput { .. }
                    | BlockKind::Widget { .. }
            )
        })
        .collect();
    let Some(b) = media.get(pick(media.len().max(1))) else {
        return;
    };
    let rect = [b.rect[0], b.rect[1] + 3., b.rect[2] + 5., b.rect[3]];
    match (&b.kind, pick(3)) {
        (BlockKind::Audio { blob: None, .. }, 0) => _ = d.claim_audio_transcription(b.id),
        (
            BlockKind::Audio {
                blob: Some(blob), ..
            },
            0 | 1,
        ) => {
            let said = |start: f32| Segment {
                start,
                end: start + 1.25,
                text: format!("at {start}"),
            };
            d.publish_audio_transcript(b.id, &blob, &[said(0.), said(2.5)]);
        }
        (BlockKind::Audio { .. }, i) => {
            let source = AudioSource {
                blob: d.blobs.insert([b'a', i as u8].as_slice().into()),
                codec: "encoded".into(),
                mime_type: "audio/mpeg".into(),
                file_name: format!("{i}.mp3"),
                duration: 3.75,
            };
            d.set_audio_source(b.id, source);
        }
        (BlockKind::Widget { .. }, 0) => {
            let state = format!("[{}]", rect[1]);
            assert!(d.set_widget_state(b.id, (pick(3) > 0).then_some(&*state)));
        }
        (BlockKind::Widget { state, sizing, .. }, 1) => d.set_kind(
            b.id,
            BlockKind::Widget {
                html: format!("<b>{}</b>", rect[2]).into(),
                state: state.clone(),
                sizing: *sizing,
            },
        ),
        (BlockKind::Widget { .. }, _) => d.set_output_rect(b.id, rect, OutputEdit::Resize),
        (_, 0) => d.set_output_rect(b.id, rect, OutputEdit::Pin),
        (_, 1) => d.set_output_rect(b.id, rect, OutputEdit::Resize),
        _ => _ = d.snapshot_output(b.id, rect, run()),
    }
}

fn run() -> RunOutput {
    RunOutput {
        language: Lang::Python,
        items: vec![RunItem::Line {
            stream: Stream::Stderr,
            text: "héllo".into(),
        }],
        dropped: 2,
        result: Some(RunResult {
            exit_code: Some(1),
            duration_ms: 1234,
            error: Some("failed".into()),
            cancelled: false,
        }),
    }
}

fn style_edit(d: &mut Document, pick: &mut dyn FnMut(usize) -> usize) -> CanvasStyleEdit {
    let mode = [
        None,
        Some(CanvasColorMode::Theme),
        Some(CanvasColorMode::Custom),
    ][pick(3)];
    let color = (pick(3) > 0).then(|| format!("#0000{:02x}", pick(256)));
    let tile = CanvasTile {
        blob: d.blobs.insert(b"tile".as_slice().into()),
        world_size: [1. + pick(200) as f32, 12.5],
    };
    match pick(6) {
        0 => CanvasStyleEdit::Pattern([None, Some(CanvasPattern::Image)][pick(2)]),
        1 => CanvasStyleEdit::BackgroundMode(mode),
        2 => CanvasStyleEdit::Background(color),
        3 => CanvasStyleEdit::PatternMode(mode),
        4 => CanvasStyleEdit::PatternColor(color),
        _ => CanvasStyleEdit::Tile([None, Some(None), Some(Some(tile))][pick(3)].clone()),
    }
}

/// A place in the page, half the time inside the node's text or a cell of its table.
fn hang(d: &Document, page: Id, node: usize, pick: &mut dyn FnMut(usize) -> usize) -> Hang {
    let nodes = if d.find_block(page).is_some() {
        d.nodes(page)
    } else {
        &[]
    };
    let cell = match nodes.get(node).map(|n| &n.kind) {
        Some(Kind::Table(t)) => {
            let at = (pick(t.row_count().max(1)), pick(t.columns.len().max(1)));
            Some(t.anchor(at.0, at.1))
        }
        _ => None,
    };
    let spot = TextSpot {
        cell,
        at: pick(16),
        drop: pick(50) as f32,
    };
    Hang {
        node,
        spot: (pick(2) == 0).then_some(spot),
    }
}

fn edit_blocks(d: &mut Document, frames: [Id; 3], pick: &mut dyn FnMut(usize) -> usize) {
    let [page, pdf, text] = frames;
    let layers: Vec<_> = d.layers().iter().map(|l| (l.id, l.strokes())).collect();
    let (layer, n) = layers[pick(layers.len())];
    let [x, y] = [pick(300) as f32, pick(200) as f32];
    let origin = [x / 3., y / 3.];
    let kinds = [
        Kind::Para,
        Kind::Heading(2),
        Kind::Bullet { level: 3 },
        Kind::Task {
            level: 1,
            checked: true,
        },
        Kind::Quote {
            callout: Some("note".into()),
        },
        Kind::Code {
            lang: "rust".into(),
            id: None,
        },
        Kind::Math,
        Kind::Rule,
        Kind::Table(Box::new(merged())),
    ];
    let kind = kinds[pick(9)].clone();
    let nodes = if d.find_block(page).is_some() {
        d.nodes(page).len()
    } else {
        0
    };
    let blocks: Vec<Id> = d.blocks(layer).iter().map(|b| b.id).collect();
    let loose = blocks
        .iter()
        .copied()
        .filter(|b| *b != page && *b != pdf)
        .nth(pick(4));
    let op = pick(46);
    let node = pick(nodes.max(1));
    match op {
        0 | 1 => {
            _ = d.add_stroke(
                layer,
                &pack_stroke(&[[x, y, 2.], [x + 90., y + 20., 2.]], 3),
            )
        }
        2 => {
            _ = d.add_block(
                layer,
                [x, y, 40., 30.],
                BlockKind::Flag {
                    type_id: "todo".into(),
                    label: "l".into(),
                },
            )
        }
        3 => {
            _ = d.add_block(
                layer,
                [x, y, 40., 30.],
                BlockKind::Latex {
                    src: "x^2".into(),
                    color: 3,
                },
            )
        }
        4 if n > 0 => {
            let at = hang(d, page, node, pick);
            _ = d.anchor(
                &stroke(layer, pick(n as usize) as u32),
                page,
                at,
                origin,
                pick(2) == 0,
            )
        }
        5 => {
            _ = d.add_pdf_ink(
                pdf,
                pdf_page(d, pdf, pick(9)).unwrap_or(pdf),
                layer,
                &pen(&[[x, y, 2.], [x + 50., y, 2.]], 2, false),
            )
        }
        6 if n > 0 => {
            if let Some(p) = pdf_page(d, pdf, pick(9)) {
                d.anchor_ink_to_pdf(&stroke(layer, pick(n as usize) as u32), pdf, p);
            }
        }
        7 => {
            if let (Some(p), Some(b)) = (pdf_page(d, pdf, pick(9)), loose) {
                d.anchor_block_to_pdf(b, pdf, p);
            }
        }
        8 => {
            if let Some(b) = loose {
                let at = hang(d, page, node, pick);
                d.anchor(&ElementHandle::Block(b), page, at, origin, pick(2) == 0);
            }
        }
        9 => {
            if let Some(b) = loose {
                d.edit_block_transform(b, Some([x, 2.]), Some([2., 0.5]), Some(0.3));
            }
        }
        10 => {
            if let Some(b) = blocks.get(pick(5)) {
                d.move_to_layer(&ElementHandle::Block(*b), layers[pick(layers.len())].0);
            }
        }
        11 if nodes > 0 => _ = d.remove_node(page, node),
        12 | 13 => _ = d.insert_node(page, node, NodeData::plain(kind, "héllo wörld")),
        14 if nodes > 0 => _ = d.move_node(page, node, pick(nodes)),
        15 if nodes > 0 => {
            _ = d.insert(
                page,
                Pos { node, at: 0 },
                "typed ",
                &Marks {
                    bold: true,
                    ..Marks::default()
                },
            )
        }
        16 if nodes > 0 => _ = d.split(page, Pos { node, at: 0 }),
        17 if nodes > 0 => {
            _ = d.set_marks(
                page,
                Pos { node, at: 0 },
                Pos {
                    node,
                    at: d.nodes(page)[node].text.len(),
                },
                &[
                    MarkEdit::Italic(true),
                    MarkEdit::Color(Some(4)),
                    MarkEdit::Link(Some("https://a.b".into())),
                    MarkEdit::Code(true),
                ][pick(4)],
            )
        }
        18 if nodes > 0 => _ = d.insert_object(page, Pos { node, at: 0 }, "e=mc^2"),
        19 => _ = d.insert_node(page, node, NodeData::new(figure())),
        20 => _ = d.insert_pdf_blank(pdf, pick(3), [100. + x, 200.]),
        21 => {
            if let Some(p) = pdf_page(d, pdf, pick(9)) {
                if pick(2) == 0 {
                    d.move_pdf_page(pdf, p, pick(3));
                } else {
                    d.remove_pdf_page(pdf, p);
                }
            }
        }
        22 => {
            if let Some(b) = loose {
                d.remove_block(b);
            }
        }
        23 => {
            d.edit_text_block(text, 0..0, "word ");
            d.format_text_block(text, 0..3, &MarkEdit::Bold(true));
        }
        24 => {
            let on = pick(2) == 0;
            if let Some(b) = loose {
                d.set_locked(&ElementHandle::Block(b), on);
            }
        }
        25 => _ = d.set_node_kind(page, node, kind),
        45 => {
            let id = if pick(3) == 0 {
                loose.unwrap_or(pdf)
            } else {
                pdf
            };
            if pick(3) == 0 {
                let rect = [x, y, 60. + x, 80. + y];
                d.set_rect(&ElementHandle::Block(id), rect);
            } else {
                let scale = [0.5, 1., 2., -1.5, 0.];
                let scale = [scale[pick(5)], scale[pick(5)]];
                d.edit_block_transform(id, None, Some(scale), None);
            }
        }
        26 => _ = d.insert_object(page, Pos { node, at: 0 }, "y"),
        28..=33 => add_media(d, layer, [x, y], page, pick),
        34 | 35 => edit_media(d, pick),
        36 => {
            let edit = style_edit(d, pick);
            d.edit_canvas_style(edit);
        }
        37 => {
            let spacing = [None, Some(LineSpacing::Compact), Some(LineSpacing::Relaxed)];
            d.set_node_line_spacing(page, node, spacing[pick(3)]);
            d.set_node_style(page, node, "later", Some(Prop::Num(x.into())));
        }
        38 => {
            let family = MarkEdit::Family(Some("serif".into()));
            let edits = [family, MarkEdit::Bold(true), MarkEdit::Italic(pick(2) == 0)];
            d.style_text_block(text, &edits[pick(3)]);
        }
        39 => {
            d.set_pdf_file_name(pdf, ["a.pdf", "b.pdf"][pick(2)]);
            d.set_pdf_horizontal(pdf, pick(2) == 0);
            if let Some(p) = d
                .pdf_original_pages(pdf)
                .and_then(|p| p.get(pick(3)).copied())
            {
                d.set_pdf_extracted_text(pdf, &[(p.id, format!("page {x}"))]);
            }
        }
        40 => {
            let mut p = [Page::custom(), Page::preset(Preset::Letter)][pick(2)].clone();
            (p.name, p.margin, p.page_numbers) = (format!("P{x}"), x / 2., pick(2) == 0);
            if pick(2) == 0 {
                (p.layout, p.line_spacing) = (Layout::Continuous, LineSpacing::Double);
            }
            d.set_kind(page, BlockKind::Page(p));
        }
        41 => {
            let object = [
                InlineObject::HardBreak,
                InlineObject::Mention {
                    id: "m".into(),
                    label: "Ada".into(),
                },
                InlineObject::NoteLink {
                    title: "Lab".into(),
                    note_id: Some("n".into()),
                    page_frame_id: None,
                },
            ][pick(3)]
            .clone();
            d.insert_inline_object(page, Pos { node, at: 0 }, object);
        }
        42 => {
            d.set_figure_width(page, node, Some(x / 300.));
            d.set_figure_aspect(page, node, y / 100.);
        }
        _ => {
            let table = (0..nodes).find(|i| matches!(d.nodes(page)[*i].kind, Kind::Table(_)));
            let Some(node) = table else {
                d.insert_table(page, node, 2, 3);
                return;
            };
            let Kind::Table(t) = &d.nodes(page)[node].kind else {
                unreachable!()
            };
            let (rows, cols) = (t.row_count(), t.columns.clone());
            let (row, c) = (pick(rows), pick(cols.len().max(1)));
            let Some(col) = cols.get(c) else { return };
            match pick(17) {
                16 => _ = d.identify_table_cell_code(page, node, row, col, 0),
                0 => _ = d.table_add_row(page, node, row),
                1 => _ = d.table_remove_row(page, node, row),
                2 => _ = d.table_move_row(page, node, row, pick(rows)),
                3 => _ = d.table_add_col(page, node, c),
                4 => _ = d.table_remove_col(page, node, col),
                5 => _ = d.table_move_col(page, node, col, pick(cols.len())),
                6 => _ = d.table_set_align(page, node, col, myelin_core::table::Align::Center),
                7 => {
                    _ = d.set_table_spacing(page, node, &[(row, c)], Some(LineSpacing::Double))
                }
                8 => {
                    _ = d.set_table_ratios(
                        page,
                        node,
                        &vec![1. / cols.len() as f64; cols.len()],
                    )
                }
                9 | 10 => _ = d.set_table_cell_kind(page, node, row, col, 0, &kind),
                11 | 12 => _ = d.split_table_cell(page, node, row, col, 0, &kind),
                13 => {
                    _ = d.set_table_width(page, node, row, c, NonZeroU32::new(pick(200) as u32))
                }
                14 => _ = d.set_col_style(page, node, col, "later", Some(Prop::Num(x.into()))),
                _ => _ = d.edit_table_cell(page, node, row, col, 0..0, "cell\n"),
            }
        }
    }
}

fn pdf_page(d: &Document, pdf: Id, i: usize) -> Option<Id> {
    let pages = d.pdf_pages(pdf)?;
    Some(pages[i % pages.len()].id)
}

fn canvas_with_blocks() -> (Document, [Id; 3]) {
    let mut d = Document::new();
    let layer = d.add_layer();
    d.add_layer();
    let blob = d.blobs.insert(b"pdf".as_slice().into());
    let mut add = |rect, kind| d.add_block(layer, rect, kind).unwrap();
    let page = add(
        [0., 0., 300., 400.],
        BlockKind::Page(Page::preset(Preset::A4)),
    );
    let pdf = add(
        [400., 0., 300., 900.],
        BlockKind::Pdf {
            blob,
            pages: vec![[200., 300.], [150., 100.], [200., 200.]],
        },
    );
    let text = add(
        [0., 500., 80., 30.],
        BlockKind::Text {
            text: "héy".into(),
            size: 14.,
            color: 2,
        },
    );
    d.insert_node(page, 0, NodeData::plain(Kind::Para, "first"));
    d.insert_table(page, 1, 2, 3);
    (d, [page, pdf, text])
}

/// Two people edit at random and meet now and then; every meeting is read back independently.
/// `SEEDS=<n>` runs more.
fn meet_at_random(
    start: impl Fn() -> Document,
    mut edit: impl FnMut(&mut Document, &mut dyn FnMut(usize) -> usize),
) {
    let seeds: u64 = std::env::var("SEEDS").map_or(30, |s| s.parse().unwrap());
    for seed in 0..seeds {
        let mut state = seed;
        let mut pick = |n: usize| {
            state = state
                .wrapping_mul(0x5851_f42d_4c95_7f2d)
                .wrapping_add(0x1405_7b7e_f767_814f);
            (state >> 33) as usize % n
        };
        let mut a = start();
        let mut b = Document::load(&a.encode()).unwrap();
        a.enable_canvas_history();
        b.enable_canvas_history();
        for round in 0..12 {
            for _ in 0..5 {
                edit(&mut a, &mut pick);
                edit(&mut b, &mut pick);
            }
            sync(&mut a, &mut b);
            let [ra, rb] = [&a, &b].map(|d| Document::load(&d.encode()).unwrap());
            let stacked = painted(&a);
            for (which, d) in [&ra, &rb, &a, &b].into_iter().enumerate() {
                if painted(d) != stacked {
                    let kinds: Vec<_> = a.layers().iter().map(|l| l.paint_order()).collect();
                    panic!(
                        "seed {seed} round {round}: order of {which}\n{kinds:?}\n{:?}",
                        d.layers()
                            .iter()
                            .map(|l| l.paint_order())
                            .collect::<Vec<_>>()
                    );
                }
                let found = differences(d);
                assert!(
                    found.is_empty(),
                    "seed {seed} round {round}: {}",
                    found.join("\n")
                );
            }
        }
    }
}

#[test]
fn random_concurrent_ink_edits_read_the_same_without_our_codecs() {
    let start = || {
        let mut d = Document::new();
        (d.add_layer(), d.add_layer());
        d
    };
    meet_at_random(start, edit_ink);
}

#[test]
fn random_concurrent_block_and_page_edits_read_the_same_without_our_codecs() {
    let frames = std::cell::Cell::new(None);
    let start = || {
        let (d, ids) = canvas_with_blocks();
        frames.set(Some(ids));
        d
    };
    meet_at_random(start, |d, pick| edit_blocks(d, frames.get().unwrap(), pick));
}

#[test]
fn a_cell_block_id_is_read_beside_malformed_ones() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let page = d
        .add_block(layer, [0., 0., 600., 800.], BlockKind::Page(Page::custom()))
        .unwrap();
    d.insert_table(page, 0, 0, 7).unwrap();
    let Kind::Table(t) = &d.nodes(page)[0].kind else {
        unreachable!()
    };
    let columns = t.columns.clone();
    let good = "0a1b2c3d-0000-4000-8000-00000000000a";
    let upper = good.to_uppercase();
    // (kind, id) of each cell's first block and of its second.
    let cases: [(&str, Any); 7] = [
        ("code", good.into()),
        ("code", upper.as_str().into()),
        ("code", "0a1b2c3d".into()),
        ("code", "00000000-0000-0000-0000-000000000000".into()),
        ("code", 7.0.into()),
        ("math", good.into()),
        ("code", Any::Null),
    ];
    let value = |(kind, id): &(&str, Any)| {
        object([
            ("kind".to_owned(), Any::from(*kind)),
            ("lang".to_owned(), Any::from("bash")),
            ("id".to_owned(), id.clone()),
        ])
    };
    let yd = yrs::Doc::new();
    yd.transact_mut()
        .apply_update(
            <yrs::Update as yrs::updates::decoder::Decode>::decode_v1(&d.encode()[8..])
                .unwrap(),
        )
        .unwrap();
    let before = yd.transact().state_vector();
    let record = raw_row(&yd.transact(), layer, page, d.nodes(page)[0].id);
    {
        let mut txn = yd.transact_mut();
        for (col, case) in columns.iter().zip(&cases) {
            let Some(yrs::Out::YText(text)) = record.get(&txn, col) else {
                panic!("cell text")
            };
            text.insert(&mut txn, 0, "ab");
            let later = object([("block".to_owned(), value(case))]);
            text.insert_embed(&mut txn, 1, later);
            record.insert(&mut txn, format!("{col}:k"), value(case));
        }
    }
    let update = yd.transact().encode_state_as_update_v1(&before);
    d.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    let Kind::Table(t) = &d.nodes(page)[0].kind else {
        unreachable!()
    };
    let named = Some(good.parse::<Id>().unwrap());
    let read: Vec<_> = t.code_blocks().map(|c| (c.column, c.id)).collect();
    let code_columns = [0, 1, 2, 3, 4, 6];
    let expected: Vec<_> = code_columns
        .iter()
        .flat_map(|&c| [(c, named.filter(|_| c == 0)); 2])
        .collect();
    assert_eq!(read, expected);
    for c in 0..7 {
        assert_eq!(t.cell(0, c), Some("a\nb"), "nothing is hidden");
    }
    agree(&d);
}

/// The `n` of every block embed in the table's cells, with how often each occurs.
fn block_embeds(d: &Document) -> BTreeMap<String, usize> {
    fn walk(t: &impl yrs::ReadTxn, value: yrs::Out, out: &mut BTreeMap<String, usize>) {
        match value {
            yrs::Out::YMap(m) => m.iter(t).for_each(|(_, v)| walk(t, v, out)),
            yrs::Out::YText(x) => {
                for run in x.diff(t, |_| ()) {
                    if let yrs::Out::Any(Any::Map(embed)) = run.insert
                        && embed.contains_key("block")
                    {
                        *out.entry(embed["n"].to_string()).or_default() += 1;
                    }
                }
            }
            _ => {}
        }
    }
    let yd = yrs::Doc::new();
    let update = <yrs::Update as yrs::updates::decoder::Decode>::decode_v1(&d.encode()[8..]);
    yd.transact_mut().apply_update(update.unwrap()).unwrap();
    let buckets = yd.get_or_insert_map("buckets");
    let mut out = BTreeMap::new();
    let t = yd.transact();
    walk(&t, yrs::Out::YMap(buckets), &mut out);
    out
}

/// One random change to a cell of several blocks; returns whether it may add or remove one.
fn edit_cell(d: &mut Document, page: Id, pick: &mut dyn FnMut(usize) -> usize) -> bool {
    let Kind::Table(t) = &d.nodes(page)[0].kind else {
        unreachable!()
    };
    let (row, col) = (pick(2), t.columns[0].clone());
    let len = t.cell(row, 0).unwrap().len();
    let breaks: Vec<usize> = t
        .data(row, 0)
        .map_or_else(Vec::new, |c| c.breaks.iter().map(|b| b.0).collect());
    let starts: Vec<usize> = std::iter::once(0)
        .chain(breaks.iter().map(|at| at + 1))
        .collect();
    let at = starts[pick(starts.len())];
    let kind = [
        Kind::Para,
        Kind::Math,
        Kind::Task {
            level: 0,
            checked: true,
        },
        Kind::Task {
            level: 0,
            checked: false,
        },
        Kind::Code {
            lang: "bash".into(),
            id: None,
        },
        Kind::Code {
            lang: "python".into(),
            id: None,
        },
    ][pick(6)]
    .clone();
    d.page_undo_boundary(page);
    let op = pick(16);
    match op {
        0..5 => _ = d.set_table_cell_kind(page, 0, row, &col, at, &kind),
        5 | 6 => _ = d.identify_table_cell_code(page, 0, row, &col, at),
        7 => _ = d.split_table_cell(page, 0, row, &col, pick(len + 1), &kind),
        8 if !breaks.is_empty() => {
            let at = breaks[pick(breaks.len())];
            d.edit_table_cell(page, 0, row, &col, at..at + 1, "");
        }
        9 | 10 => {
            let at = pick(len + 1);
            d.edit_table_cell(page, 0, row, &col, at..at, "z");
        }
        11 => {
            let at = pick(len + 1);
            let blocks = [NodeData::plain(Kind::Para, "p"), NodeData::plain(kind, "q")];
            d.replace_table_cell(page, 0, row, &col, at..at, &blocks);
        }
        12 | 13 => _ = d.page_undo(page, false),
        14 => _ = d.page_undo(page, true),
        _ => {}
    }
    matches!(op, 7 | 8 | 11..15)
}

#[test]
fn random_concurrent_cell_block_edits_add_and_remove_only_what_was_asked() {
    let seeds: u64 = std::env::var("SEEDS").map_or(30, |s| s.parse().unwrap());
    for seed in 0..seeds {
        let mut state = seed;
        let mut pick = |n: usize| {
            state = state
                .wrapping_mul(0x5851_f42d_4c95_7f2d)
                .wrapping_add(0x1405_7b7e_f767_814f);
            (state >> 33) as usize % n
        };
        let mut a = Document::new();
        let layer = a.add_layer();
        let page = a
            .add_block(layer, [0., 0., 600., 800.], BlockKind::Page(Page::custom()))
            .unwrap();
        a.insert_table(page, 0, 1, 1).unwrap();
        let Kind::Table(t) = &a.nodes(page)[0].kind else {
            unreachable!()
        };
        let col = t.columns[0].clone();
        for row in 0..2 {
            for i in 0..3 {
                a.split_table_cell(page, 0, row, &col, i, &Kind::Para);
            }
        }
        // Reopened, so that undo cannot reach the setup.
        let [mut a, mut b] = [(), ()].map(|()| Document::load(&a.encode()).unwrap());
        a.enable_canvas_history();
        b.enable_canvas_history();
        for round in 0..10 {
            let base = block_embeds(&a);
            // Per peer and embed: whether it removed the original, and how many copies it added.
            let mut removed: BTreeSet<String> = BTreeSet::new();
            let mut added: BTreeMap<String, usize> = BTreeMap::new();
            for d in [&mut a, &mut b] {
                let mut gone: BTreeSet<String> = BTreeSet::new();
                for _ in 0..4 {
                    let before = block_embeds(d);
                    let structural = edit_cell(d, page, &mut pick);
                    let now = block_embeds(d);
                    if !structural {
                        assert_eq!(now, before, "seed {seed} round {round}");
                    }
                    gone.extend(base.keys().filter(|n| !now.contains_key(*n)).cloned());
                }
                for (n, count) in block_embeds(d) {
                    // Undo brings a removed embed back as a new item, so it counts as added.
                    let kept = base.get(&n).filter(|_| !gone.contains(&n)).copied();
                    let new = count.saturating_sub(kept.unwrap_or(0));
                    if new > 0 {
                        *added.entry(n).or_default() += new;
                    }
                }
                removed.extend(gone);
            }
            sync(&mut a, &mut b);
            let [da, db] = [&a, &b].map(block_embeds);
            assert_eq!(da, db);
            let mut expected = added;
            for (n, count) in &base {
                if !removed.contains(n) {
                    *expected.entry(n.clone()).or_default() += count;
                }
            }
            let what = format!("seed {seed} round {round}");
            // Two peers who each undo their removal of one block get it back twice, as with any text;
            // which copy a later removal took cannot be told from the outside.
            if base.values().all(|&n| n == 1) {
                assert_eq!(block_embeds(&a), expected, "{what}");
            }
            assert_eq!(a.nodes(page)[0].kind, b.nodes(page)[0].kind, "{what}");
            let [ra, rb] = [&a, &b].map(|d| Document::load(&d.encode()).unwrap());
            assert_eq!(ra.nodes(page)[0].kind, a.nodes(page)[0].kind, "{what}");
            let stacked = painted(&a);
            for (which, d) in [&ra, &rb, &a, &b].into_iter().enumerate() {
                if painted(d) != stacked {
                    let kinds: Vec<_> = a.layers().iter().map(|l| l.paint_order()).collect();
                    panic!(
                        "seed {seed} round {round}: order of {which}\n{kinds:?}\n{:?}",
                        d.layers()
                            .iter()
                            .map(|l| l.paint_order())
                            .collect::<Vec<_>>()
                    );
                }
                let found = differences(d);
                assert!(found.is_empty(), "{what}: {}", found.join("\n"));
            }
        }
    }
}

#[test]
fn only_a_well_formed_change_under_its_own_name_replaces_a_block_embeds_kind() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let page = d
        .add_block(layer, [0., 0., 600., 800.], BlockKind::Page(Page::custom()))
        .unwrap();
    d.insert_table(page, 0, 0, 1).unwrap();
    let map =
        |fields: &[(&str, Any)]| object(fields.iter().map(|(k, v)| (k.to_string(), v.clone())));
    let math = map(&[("kind", "math".into())]);
    let quote = ("block", map(&[("kind", "quote".into())]));
    let numbered = map(&[quote.clone(), ("n", 4294967295u32.into())]);
    let bare = map(&[quote]);
    // Each block's attribute, and whether it takes effect.
    let cases: [(&str, Any, bool); 7] = [
        ("block:4294967295", math.clone(), true),
        ("block:4294967295", "math".into(), false),
        ("block:4294967295", map(&[("lang", "sh".into())]), false),
        ("block:1", math.clone(), false),
        ("block", math.clone(), false),
        // An embed without a number answers to 0.
        ("block:0", math.clone(), true),
        ("block:1", math.clone(), false),
    ];
    let yd = yrs::Doc::new();
    let update = <yrs::Update as yrs::updates::decoder::Decode>::decode_v1(&d.encode()[8..]);
    yd.transact_mut().apply_update(update.unwrap()).unwrap();
    let before = yd.transact().state_vector();
    let record = raw_row(&yd.transact(), layer, page, d.nodes(page)[0].id);
    let Kind::Table(t) = &d.nodes(page)[0].kind else {
        unreachable!()
    };
    {
        let mut txn = yd.transact_mut();
        let Some(yrs::Out::YText(text)) = record.get(&txn, &t.columns[0]) else {
            panic!("cell text")
        };
        for (i, (key, value, _)) in cases.iter().enumerate() {
            let at = text.len(&txn);
            let embed = if i < 5 { &numbered } else { &bare };
            let attrs = yrs::types::Attrs::from([((*key).into(), value.clone())]);
            text.insert_embed_with_attributes(&mut txn, at, embed.clone(), attrs);
            // The same attribute on text is no mark.
            let attrs = yrs::types::Attrs::from([((*key).into(), value.clone())]);
            text.insert_with_attributes(&mut txn, at + 1, &i.to_string(), attrs);
        }
    }
    let update = yd.transact().encode_state_as_update_v1(&before);
    d.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    let Kind::Table(t) = &d.nodes(page)[0].kind else {
        unreachable!()
    };
    let cell = t.data(0, 0).unwrap();
    let read: Vec<bool> = cell.breaks.iter().map(|b| b.1 == Kind::Math).collect();
    assert_eq!(read, cases.map(|c| c.2));
    assert!(cell.runs.is_empty(), "no marks: {:?}", cell.runs);
    agree(&d);
}

// Documents written from the text alone, through yrs.

fn n(v: f64) -> In {
    Any::from(v).into()
}
fn b(v: impl AsRef<[u8]>) -> In {
    Any::Buffer(v.as_ref().into()).into()
}
fn t(v: &str) -> In {
    Any::from(v).into()
}
fn on(v: bool) -> In {
    Any::Bool(v).into()
}
fn y(v: &str) -> In {
    TextPrelim::new(v).into()
}
fn list(v: impl IntoIterator<Item = In>) -> In {
    ArrayPrelim::from_iter(v).into()
}
fn m<const N: usize>(v: [(&str, In); N]) -> In {
    MapPrelim::from_iter(v).into()
}
fn uuids(v: impl IntoIterator<Item = u128>) -> In {
    Any::from(
        v.into_iter()
            .map(|v| Any::from(raw::id_text(v)))
            .collect::<Vec<_>>(),
    )
    .into()
}
fn object(v: impl IntoIterator<Item = (String, Any)>) -> Any {
    Any::from(v.into_iter().collect::<std::collections::HashMap<_, _>>())
}
fn floats(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn ids(v: &[u128]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_be_bytes()).collect()
}
/// A marker for `id` with token `id + 1`, and the register entry that makes it win.
fn mark(id: u128) -> In {
    b([&[1][..], &ids(&[id, id + 1])].concat())
}
fn token(id: u128) -> In {
    b(ids(&[id + 1]))
}
fn media() -> In {
    b([&b"MYELIN-MEDIA\x01"[..], &[7; 32]].concat())
}
fn packed(x: f32, y: f32, colour: u32) -> Vec<u8> {
    let word = |v: f32| (v * 16.) as i32 as u32 & 0x3f_ffff;
    let at = |x: f32, joined: u32| [word(x) | 32 << 22, word(y) | colour << 22 | joined << 30];
    [at(x, 0), at(x + 100., 1)]
        .iter()
        .flatten()
        .flat_map(|w| w.to_le_bytes())
        .collect()
}
fn stored(id: u128, body: &[u8]) -> In {
    b([&ids(&[id]), body].concat())
}

const LAYER: u128 = 0xa000;
const UPPER: u128 = 0xb000;

/// One layer holding `strokes`, `blocks` and `extra` bucket entries, under an empty second layer.
fn write(
    strokes: Vec<In>,
    blocks: Vec<(u128, In)>,
    extra: Vec<(&str, In)>,
    more: impl FnOnce(&mut yrs::TransactionMut, &yrs::MapRef),
) -> Document {
    let doc = yrs::Doc::new();
    let [layers, buckets, destinations] =
        ["layers", "buckets", "destinations"].map(|r| doc.get_or_insert_map(r));
    let order = doc.get_or_insert_array("layerOrder");
    let mut txn = doc.transact_mut();
    for id in [LAYER, UPPER] {
        layers.insert(&mut txn, raw::id_text(id), m([("placement", token(id))]));
        order.push_back(&mut txn, mark(id));
    }
    let bucket = |strokes: Vec<In>, blocks: Vec<(u128, In)>, extra: Vec<(&str, In)>| {
        let blocks =
            MapPrelim::from_iter(blocks.into_iter().map(|(k, v)| (raw::id_text(k), v)));
        let mut fields: BTreeMap<String, In> = [
            "placements",
            "strokeOffsets",
            "strokeColors",
            "strokeGeometry",
            "strokeWidths",
            "strokeCuts",
            "inkPlacement",
        ]
        .map(|k| (k.to_owned(), m([])))
        .into();
        fields.insert("strokes".into(), list(strokes));
        fields.insert("blocks".into(), blocks.into());
        fields.extend(extra.into_iter().map(|(k, v)| (k.to_owned(), v)));
        MapPrelim::from_iter(fields)
    };
    buckets.insert(
        &mut txn,
        raw::id_text(LAYER),
        bucket(strokes, blocks, extra),
    );
    buckets.insert(
        &mut txn,
        raw::id_text(UPPER),
        bucket(vec![], vec![], vec![]),
    );
    layers.insert(&mut txn, "not a layer", m([("placement", n(1.))]));
    destinations.insert(&mut txn, raw::id_text(0xdead), b([1; 47]));
    more(&mut txn, &layers);
    let update = txn.encode_state_as_update_v1(&StateVector::default());
    Document::load(&[&b"MYELIN\x01\x01"[..], &update].concat()).unwrap()
}

fn keyed(v: impl IntoIterator<Item = (u128, In)>) -> In {
    MapPrelim::from_iter(v.into_iter().map(|(k, v)| (raw::id_text(k), v))).into()
}

#[test]
fn a_malformed_stroke_value_does_not_reach_its_neighbours() {
    let line = |i: u128| packed(0., i as f32 * 10., 1);
    let styled = |version: u8, map: &[f32], tail: &[u8]| {
        let bits = if map.is_empty() { 1 } else { 9 };
        let head = [
            &b"IKS"[..],
            &[version, 3, bits, 0, 0x80],
            &floats(&[20., 4., 1.]),
            &floats(map),
        ];
        [&head.concat(), &[16][..], &line(5), tail].concat()
    };
    let wide = |x: f32, first: u32| {
        let point =
            |x: f32, bits: u32| [floats(&[x, 90., 30.]), bits.to_le_bytes().to_vec()].concat();
        [
            b"IKW\x01".to_vec(),
            point(x, first),
            point(200_100., 3 | 256),
        ]
        .concat()
    };
    let strokes = vec![
        stored(1, &line(1)),
        stored(2, &line(2)[..12]),
        stored(3, &line(3)),
        stored(4, &line(4)[..8]),
        n(4.),
        b([]),
        stored(5, &styled(1, &[], &[1, 2, 2, 8])),
        stored(6, &styled(2, &[], &[0])),
        stored(7, &styled(1, &[2., 0., 0., -0.5], &[9, 9])),
        stored(8, &styled(1, &[f32::NAN, 0., 0., 1.], &[0])),
        stored(9, &wide(200_000., 3)),
        stored(10, &wide(200_000., 3 | 256)),
        stored(11, &wide(9e6, 3)),
        mark(1),
        b([[2; 33].as_slice()].concat()),
        stored(12, &line(12)),
        // Its first point packs to the four bytes that open wide ink.
        stored(
            13,
            &[0x0157_4b49, 1 << 22, 0x0157_4b59, 1 << 22 | 1 << 30]
                .map(u32::to_le_bytes)
                .concat(),
        ),
    ];
    let extra = vec![
        ("placements", keyed([(1, token(1)), (3, b([1; 3]))])),
        (
            "strokeOffsets",
            keyed([
                (1, b(floats(&[4., 5.]))),
                (3, b([0; 7])),
                (12, b(floats(&[f32::NAN, 1.]))),
            ]),
        ),
        (
            "strokeColors",
            keyed([(1, n(127.)), (3, n(128.)), (12, n(2.5))]),
        ),
        ("strokeWidths", keyed([(5, n(60.)), (7, n(0.)), (1, n(9.))])),
        (
            "strokeGeometry",
            keyed([(3, b(packed(500., 0., 4))), (12, b([1; 9]))]),
        ),
        ("locked:00000000-0000-0000-0000-000000000003", on(true)),
        ("locked:00000000-0000-0000-0000-000000000001", n(1.)),
        ("a later key", n(1.)),
    ];
    let doc = write(strokes, vec![], extra, |_, _| {});
    agree(&doc);
    let layer = doc.layers()[0].id;
    let shown: Vec<_> = (0..doc.layers()[0].strokes())
        .filter_map(|i| Some(u(doc.stroke_id(layer, i)?)))
        .collect();
    assert_eq!(shown, [1, 3, 5, 7, 9, 12, 13]);
    let first = |id: u128| {
        let index = doc.layers()[0]
            .stroke_index(raw::id_text(id).parse().unwrap())
            .unwrap();
        let sample = doc
            .display_stroke(layer, index)
            .unwrap()
            .samples()
            .next()
            .unwrap();
        (sample.point, sample.color)
    };
    assert_eq!(first(1), ([4., 15., 2.], 127));
    assert_eq!(first(3), ([500., 0., 2.], 4));
    assert_eq!(first(12), ([0., 120., 2.], 1));
    assert_eq!(first(13), ([95_412.5625, 0., 0.3125], 1));
}

#[test]
fn cuts_written_from_the_text_split_a_stroke() {
    use sha2::{Digest, Sha256};
    let body = packed(0., 0., 1);
    let digest: String = Sha256::digest(&body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let source = format!("{}/{digest}", raw::id_text(1));
    let longs = |v: &[u64]| v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
    let start = |at: u64, id: u128| [longs(&[at]), ids(&[id])].concat();
    let cut = |gaps: In, starts: In, more: Vec<(&str, Any)>| {
        let (In::Any(gaps), In::Any(starts)) = (gaps, starts) else {
            unreachable!()
        };
        let mut fields = vec![
            ("source", Any::from(source.as_str())),
            ("gaps", gaps),
            ("starts", starts),
        ];
        fields.extend(more);
        In::Any(object(fields.into_iter().map(|(k, v)| (k.to_owned(), v))))
    };
    // 100 units is 51 samples: the first point and 50 steps of two.
    let extra = vec![
        (
            "strokeCuts",
            keyed([
                (
                    90,
                    cut(
                        b(longs(&[10, 20])),
                        b(start(20, 5)),
                        vec![("color", Any::from(6.))],
                    ),
                ),
                (91, cut(b(longs(&[15, 25])), b(start(25, 6)), vec![])),
                (92, cut(b(longs(&[30, 30])), b(start(30, 7)), vec![])),
                (93, cut(b(longs(&[40, 45])), b([0; 23]), vec![])),
                (94, n(1.)),
            ]),
        ),
        ("strokeOffsets", keyed([(5, b(floats(&[0., 50.])))])),
    ];
    let doc = write(vec![stored(1, &body)], vec![], extra, |_, _| {});
    agree(&doc);
    let layer = doc.layers()[0].id;
    let shown = |i| {
        doc.display_stroke(layer, i)
            .unwrap()
            .samples()
            .map(|s| s.point)
            .collect::<Vec<_>>()
    };
    assert_eq!(doc.layers()[0].strokes(), 2);
    assert_eq!(shown(0), [[0., 0., 2.], [18., 0., 2.]]);
    // Piece 5 lost its boundary to 6 and stays as its alias, bringing its offset.
    assert_eq!(shown(1), [[50., 50., 2.], [100., 50., 2.]]);
    assert_eq!(u(doc.stroke_id(layer, 1).unwrap()), 6);
}

fn common(kind: &str, order: f64) -> BTreeMap<String, In> {
    let mut f: BTreeMap<String, In> = ["x", "y", "w", "h"].map(|k| (k.into(), n(100.))).into();
    f.insert("kind".into(), t(kind));
    f.insert("order".into(), n(order));
    f
}
fn block_of<const N: usize>(kind: &str, order: f64, fields: [(&str, In); N]) -> In {
    let mut f = common(kind, order);
    f.extend(fields.map(|(k, v)| (k.to_owned(), v)));
    MapPrelim::from_iter(f).into()
}

#[test]
fn every_block_kind_written_from_the_key_table_is_shown_beside_a_broken_one() {
    let image = |crop: f64| {
        block_of(
            "image",
            2.,
            [
                ("blob", media()),
                ("sourceWidth", n(64.)),
                ("sourceHeight", n(32.)),
                ("cropX", n(4.)),
                ("cropY", n(0.)),
                ("cropW", n(crop)),
                ("cropH", n(32.)),
                ("sourceUrl", t("https://a.b/i.png")),
            ],
        )
    };
    let source = |size: f32| {
        let pages: Vec<u8> = [0x51u128, 0x52]
            .iter()
            .flat_map(|p| [ids(&[*p]), floats(&[200., size])].concat())
            .collect();
        let In::Any(media) = media() else {
            unreachable!()
        };
        In::Any(Any::from(vec![media, Any::Buffer(pages.into())]))
    };
    let blank = |first: u128| b([ids(&[first]), floats(&[50., 60.])].concat());
    let placed = |id: u128, before: u128| b([&[1][..], &ids(&[id, id + 1, before])].concat());
    let order = m([
        (
            "markers",
            list([
                placed(0x53, 0x52),
                placed(0x51, 0),
                b([1; 48]),
                placed(0x54, 0x51),
                placed(0x53, 0),
            ]),
        ),
        (
            "active",
            keyed([
                (0x53, token(0x53)),
                (0x51, token(0x51)),
                (0x54, token(0x54)),
            ]),
        ),
        ("removed", keyed([(0x99, on(true)), (0x52, n(1.))])),
        (
            "blanks",
            keyed([
                (0x53, blank(0x51)),
                (0x54, blank(0x52)),
                (0x55, blank(0x51)),
            ]),
        ),
    ]);
    let caption =
        |start: f64, text: &str| m([("start", n(start)), ("end", n(9.)), ("text", y(text))]);
    let digest = "07".repeat(32);
    let captions = MapPrelim::from_iter([
        (
            format!("{digest}/{}", raw::id_text(3)),
            caption(2., "second"),
        ),
        (
            format!("{digest}/{}", raw::id_text(4)),
            caption(1., "first"),
        ),
        (
            format!("{digest}/{}", raw::id_text(5)),
            caption(10., "backwards"),
        ),
        (
            format!("{}/{}", "08".repeat(32), raw::id_text(6)),
            caption(0., "another recording"),
        ),
        (format!("{digest}/nonsense"), caption(0., "no id")),
    ]);
    let In::Any(blob) = media() else {
        unreachable!()
    };
    let recording = [
        blob,
        Any::from("pcm"),
        Any::from("audio/wav"),
        Any::from("a.wav"),
        Any::from(3.),
    ];
    let mut unnamed = recording.clone();
    unnamed[1] = Any::from("");
    let shape = |points: &[f32]| {
        block_of(
            "shape",
            5.,
            [
                ("shape", t("line")),
                ("pts", b(floats(points))),
                ("color", n(1.)),
                ("size", n(2.)),
                ("dashed", on(false)),
                ("filled", on(true)),
            ],
        )
    };
    let card = |page: In, saved: &str| {
        block_of(
            "code_output",
            7.,
            [
                ("page", page),
                ("code", t(&raw::id_text(1))),
                ("detached", on(true)),
                ("saved", t(saved)),
                ("auto_size", on(false)),
                ("provenance", b(ids(&[0x20, 2]))),
            ],
        )
    };
    let frame = || t(&raw::id_text(0x20));
    let run = r#"{"language":"python","items":[{"kind":"line","stream":"stdout","text":"hi"}],"dropped":3,"result":{"exitCode":null,"durationMs":5,"error":"killed","cancelled":true}}"#;
    let anchor = |bits: u8, node: u128, d: f32| {
        let numbers = floats(&[d, 2., 3., 4., 1.]);
        b([
            &[1, 1, bits][..],
            &ids(&[0x20]),
            &numbers,
            &ids(&[node]),
            &[0, 0],
        ]
        .concat())
    };
    let blocks = vec![
        (
            0x10,
            block_of(
                "text",
                1.,
                [
                    ("text", y("héllo")),
                    ("size", n(12.)),
                    ("color", n(3.)),
                    ("bold", on(true)),
                    ("fontFamily", t("serif")),
                ],
            ),
        ),
        (
            0x11,
            block_of("text", 1., [("text", y("no size")), ("color", n(3.))]),
        ),
        (0x12, image(60.)),
        (0x13, image(61.)),
        (
            0x14,
            block_of("flag", 3., [("flagTypeId", t("todo")), ("label", t("x"))]),
        ),
        (
            0x15,
            block_of(
                "latex",
                3.,
                [
                    ("src", t("x^2")),
                    ("color", n(0.)),
                    ("anchorTarget", anchor(0, 0, 1.)),
                ],
            ),
        ),
        (
            0x16,
            block_of("latex", 3., [("color", n(0.)), ("src", n(1.))]),
        ),
        (
            0x17,
            block_of(
                "pdf",
                4.,
                [
                    ("pdfSource", source(300.)),
                    ("pdfOrder", order),
                    ("pdfFileName", t("a.pdf")),
                    (
                        "pdfPageText",
                        keyed([(0x51, t("one")), (0x52, n(2.)), (0x99, t("unknown"))]),
                    ),
                    ("pdfLayout", t("horizontal")),
                ],
            ),
        ),
        (0x18, block_of("pdf", 4., [("pdfSource", source(0.))])),
        (
            0x19,
            block_of(
                "shape",
                5.,
                [
                    ("shape", t("ellipse")),
                    ("pts", b([])),
                    ("color", n(1.)),
                    ("size", n(2.)),
                    ("transformRotation", n(0.5)),
                    ("transformScale", b(floats(&[2., 3.]))),
                    ("transformTranslation", b([0; 3])),
                    ("locked", on(true)),
                ],
            ),
        ),
        (0x1a, shape(&[0., 0., 1., 1.])),
        (0x1b, shape(&[0., 0., 1.])),
        (
            0x1c,
            block_of(
                "audio",
                6.,
                [
                    ("audio_source", Any::from(recording.to_vec()).into()),
                    ("audioCaptions", captions.into()),
                    ("creatorPeerId", t("laptop")),
                    ("transcribingPeerId", t("phone")),
                ],
            ),
        ),
        (
            0x22,
            block_of(
                "audio",
                6.,
                [
                    ("audio_source", Any::from(unnamed.to_vec()).into()),
                    ("transcribingPeerId", t("phone")),
                ],
            ),
        ),
        (0x23, card(frame(), "")),
        (0x24, card(frame(), run)),
        (0x25, card(t("junk"), r#"{"later":[1]}"#)),
        (0x26, card(t(""), "")),
        (0x27, card(t("junk"), "")),
        (0x28, card(frame(), "not JSON")),
        (
            0x1d,
            block_of(
                "code_output",
                7.,
                [
                    ("page", t("")),
                    ("code", t("")),
                    ("detached", on(false)),
                    ("saved", t("")),
                    ("auto_size", on(true)),
                ],
            ),
        ),
        (0x1e, block_of("a later kind", 0., [])),
        (
            0x1f,
            block_of(
                "flag",
                f64::NAN,
                [
                    ("x", n(f64::NAN)),
                    ("flagTypeId", t("todo")),
                    ("label", t("x")),
                ],
            ),
        ),
    ];
    let expect = [
        0x10, 0x12, 0x14, 0x15, 0x17, 0x19, 0x1a, 0x1c, 0x1d, 0x22, 0x23, 0x24, 0x25,
    ];
    let In::Any(blob) = media() else {
        unreachable!()
    };
    let tile = Any::from(vec![blob, Any::from(256.), Any::from(0.5)]);
    let doc = write(
        vec![],
        blocks,
        vec![("placements", keyed([(0x14, b([0; 16]))]))],
        |txn, layers| {
            let style = m([
                ("pattern", t("dots")),
                ("background", t("#123456")),
                ("patternMode", t("later")),
                ("backgroundMode", t("custom")),
                ("patternColor", t("#abcdef")),
                ("tile", tile.into()),
            ]);
            let colors = m([
                ("9", b([1, 2, 3, 4])),
                ("8", b([1, 2, 3, 4])),
                ("10", b([1, 2, 3])),
                ("127", b([5; 4])),
            ]);
            layers.insert(
                txn,
                "_metadata",
                m([("style", style), ("colors", colors), ("later", n(1.))]),
            );
        },
    );
    agree(&doc);
    let layer = doc.layers()[0].id;
    let mut shown: Vec<_> = doc.blocks(layer).iter().map(|b| u(b.id)).collect();
    shown.sort();
    assert_eq!(shown, expect);
    let get = |id: u128| raw::id_text(id).parse::<Id>().unwrap();
    // A blank before the second page, and the first page moved to the end.
    let pages: Vec<_> = doc
        .pdf_pages(get(0x17))
        .unwrap()
        .iter()
        .map(|p| u(p.id))
        .collect();
    assert_eq!(pages, [0x53, 0x52, 0x51]);
    let heard: Vec<_> = doc
        .audio_transcript(get(0x1c))
        .into_iter()
        .map(|s| s.segment.text)
        .collect();
    assert_eq!(heard, ["first", "second"]);
    assert_eq!(doc.colors(), [(9, [1, 2, 3, 4]), (127, [5; 4])]);
    assert_eq!(doc.canvas_style().pattern_mode, None);
    assert_eq!(doc.audio_source(get(0x22)), None);
    let live = |id| u(doc.output_provenance(get(id)).unwrap().node);
    assert_eq!([live(0x23), live(0x24)], [2, 2]);
}

#[test]
fn page_nodes_written_from_the_key_table_are_shown_beside_broken_ones() {
    let node = |id: u128, kind: &str, fields: Vec<(&str, In)>| {
        let mut f: BTreeMap<String, In> =
            [("kind".into(), t(kind)), ("placement".into(), token(id))].into();
        f.extend(fields.into_iter().map(|(k, v)| (k.to_owned(), v)));
        (id, MapPrelim::from_iter(f).into())
    };
    let row = |fields: Vec<(&str, In)>, id: u128| {
        let mut f: BTreeMap<String, In> = [("placement".into(), token(id))].into();
        f.extend(fields.into_iter().map(|(k, v)| (k.to_owned(), v)));
        (id, MapPrelim::from_iter(f).into())
    };
    let [c1, c2, c3] = [0xc1u128, 0xc2, 0xc3].map(raw::id_text);
    let key = |c: &str, field: &str| -> &'static str { format!("{c}:{field}").leak() };
    let c = [c1.clone().leak(), c2.clone().leak(), c3.clone().leak()].map(|c: &mut str| &*c);
    let kind = |name: &str, level: f64| {
        let fields = [
            ("kind", name.into()),
            ("level", level.into()),
            ("checked", true.into()),
        ];
        object(fields.map(|(k, v): (&str, Any)| (k.to_owned(), v)))
    };
    let rows = keyed([
        row(
            vec![
                (c[0], y("a")),
                (c[1], y("b")),
                (":head", on(true)),
                (key(c[0], "h"), on(false)),
                (key(c[1], "ls"), t("double")),
                (key(c[1], "w"), n(120.)),
                (key(c[2], "w"), n(0.)),
                (key(c[0], "k"), In::Any(kind("task", 3.))),
            ],
            0xd1,
        ),
        row(
            vec![
                (c[0], y("wide")),
                (key(c[0], "cols"), uuids([0xc2, 0xee])),
                (key(c[0], "rows"), uuids([0xd3])),
            ],
            0xd2,
        ),
        row(
            vec![
                (c[2], y("z")),
                (key(c[2], "cols"), t("nonsense")),
                (key(c[0], "w"), n(33.)),
            ],
            0xd3,
        ),
        row(vec![(c[0], y("deleted")), (":gone", on(true))], 0xd4),
    ]);
    let table = vec![
        ("columns", list([t(&c1), t(&c2), t(&c1), t(&c3)])),
        (
            "rowOrder",
            list([mark(0xd1), mark(0xd2), mark(0xd4), mark(0xd3)]),
        ),
        ("rowRecords", rows),
        (format!("align.{c2}").leak() as &str, t("right")),
        (format!("align.{c3}").leak(), t("later")),
        (format!("col.{c1}.shade").leak(), n(0.5)),
        (format!("col.{c1}.map").leak(), m([])),
        (
            "colRatios",
            In::Any(object([
                (c1.clone(), Any::from(0.5)),
                (c2.clone(), Any::from(0.5)),
            ])),
        ),
    ];
    let nodes = keyed([
        node(1, "p", vec![("text", y("rich"))]),
        node(2, "h", vec![("text", y("nine")), ("level", n(9.))]),
        node(3, "quote", vec![("text", y("q")), ("callout", t("note"))]),
        node(
            4,
            "task",
            vec![
                ("text", y("t")),
                ("level", n(2.)),
                ("checked", on(true)),
                ("style.lineSpacing", t("double")),
            ],
        ),
        node(5, "ordered", vec![("text", y("o")), ("start", n(4.))]),
        node(6, "code", vec![("text", y("a\nb")), ("lang", t("rust"))]),
        node(
            7,
            "figure",
            vec![
                ("src", t("https://a.b/c.png")),
                ("alt", t("")),
                ("width", n(0.5)),
                ("aspect", n(-1.)),
                ("caption", y("cap")),
            ],
        ),
        node(8, "rule", vec![]),
        node(9, "a later kind", vec![("text", y("?"))]),
        node(10, "p", vec![]),
        node(11, "table", table),
        (12, m([("placement", token(12)), ("text", y("no kind"))])),
        (
            13,
            m([
                ("placement", n(1.)),
                ("kind", t("p")),
                ("text", y("unplaced")),
            ]),
        ),
    ]);
    let order = list(
        [2, 1, 3, 4, 5, 6, 9, 7, 8, 10, 11, 12, 13]
            .map(mark)
            .into_iter()
            .chain([mark(2), b([1; 9])]),
    );
    let page = |fields: Vec<(&str, In)>| {
        let mut f = common("page", 0.);
        f.extend([
            ("page_h".into(), n(400.)),
            ("margin".into(), n(20.)),
            ("name".into(), t(" ")),
            ("preset".into(), t("a4")),
            ("layout".into(), t("continuous")),
            ("lineSpacing".into(), t("relaxed")),
            ("page_numbers".into(), on(true)),
        ]);
        f.extend(fields.into_iter().map(|(k, v)| (k.to_owned(), v)));
        In::from(MapPrelim::from_iter(f))
    };
    let blocks = vec![
        (0x20, page(vec![("nodes", nodes), ("nodeOrder", order)])),
        (0x21, page(vec![])),
    ];
    let ink = |bits: u8, order: u32, node: u128, gap: f32| {
        let head = [
            &[2, 1, bits, 0][..],
            &ids(&[0x20, LAYER]),
            &floats(&[5., 6., 7., 8., gap]),
        ]
        .concat();
        b([&head, &order.to_le_bytes()[..], &ids(&[node]), &[0, 0]].concat())
    };
    let extra = vec![(
        "inkPlacement",
        keyed([
            (31, ink(1, 7, 3, 2.)),
            (32, ink(8, 1, 3, 0.)),
            (33, ink(0, 0, 3, -1.)),
            (34, ink(9, 9, 99, 0.)),
            (35, ink(32, 0, 1, 0.)),
        ]),
    )];
    let strokes = (31..36)
        .map(|i| stored(i, &packed(0., i as f32, 1)))
        .collect();
    let doc = write(strokes, blocks, extra, |txn, _| {
        let page = raw_page(txn);
        let Some(yrs::Out::YMap(first)) = page.get(txn, &raw::id_text(1)) else {
            unreachable!()
        };
        let Some(yrs::Out::YText(text)) = first.get(txn, "text") else {
            unreachable!()
        };
        let marks = |v: Vec<(&str, Any)>| v.into_iter().map(|(k, v)| (k.into(), v)).collect();
        text.format(
            txn,
            0,
            2,
            marks(vec![
                ("bold", Any::Bool(true)),
                ("color", Any::from(300.)),
                ("fontSize", Any::from(18.)),
                ("later", Any::Bool(true)),
            ]),
        );
        text.format(
            txn,
            2,
            2,
            marks(vec![
                ("italic", Any::Bool(false)),
                ("strike", Any::from(1.)),
                ("link", Any::from("https://a.b")),
            ]),
        );
        text.insert_embed(txn, 4, object([("latex".to_owned(), Any::from("x"))]));
        text.insert_embed(
            txn,
            5,
            object([("type".to_owned(), Any::from("hardBreak"))]),
        );
        text.insert_embed(txn, 6, object([("type".to_owned(), Any::from("later"))]));
        let typed = |fields: Vec<(&str, Any)>| {
            object(fields.into_iter().map(|(k, v)| (k.to_owned(), v)))
        };
        let mention = vec![
            ("type", "mention".into()),
            ("id", "1".into()),
            ("label", "Ada".into()),
        ];
        let link = vec![
            ("type", "noteLink".into()),
            ("title", "Lab".into()),
            ("noteId", Any::Null),
            ("pageFrameId", "f".into()),
        ];
        // One key too many makes it a later form.
        let extra = [link.clone(), vec![("more", Any::Null)]].concat();
        for (i, fields) in [mention, link, extra].into_iter().enumerate() {
            text.insert_embed(txn, 7 + i as u32, typed(fields));
        }
        let mut at = page;
        for key in [&raw::id_text(11), "rowRecords", &raw::id_text(0xd1)] {
            let Some(yrs::Out::YMap(next)) = at.get(txn, key) else {
                unreachable!()
            };
            at = next;
        }
        let Some(yrs::Out::YText(cell)) = at.get(txn, &raw::id_text(0xc1)) else {
            unreachable!()
        };
        cell.insert_embed(txn, 1, object([("block".to_owned(), kind("h", 9.))]));
        cell.insert(txn, 2, "tail");
    });
    agree(&doc);
    let page = raw::id_text(0x20).parse().unwrap();
    let shown: Vec<_> = doc.nodes(page).iter().map(|n| u(n.id)).collect();
    assert_eq!(shown, [2, 1, 3, 4, 5, 6, 7, 8, 11, 13]);
    let Kind::Table(table) = &doc.nodes(page)[8].kind else {
        unreachable!()
    };
    assert_eq!(table.columns, [c1, c2, c3]);
    assert_eq!((table.row_count(), table.span(1, 0)), (3, [2, 2]));
    // Order 1 trails quote 3, order 7 leads it; an unknown node falls back and malformed ink stays free.
    let slots: Vec<_> = doc
        .page_slots(page)
        .iter()
        .map(|s| (u(s.id), s.node))
        .collect();
    assert_eq!(slots, [(32, 3), (31, 2)]);
    assert_eq!(
        doc.fallback_ink()
            .iter()
            .map(|i| u(i.id))
            .collect::<Vec<_>>(),
        [34]
    );
    assert_eq!(doc.layers()[0].strokes(), 2);
}

/// The first row record of the table at `node`.
fn raw_row(t: &impl yrs::ReadTxn, layer: Id, page: Id, node: Id) -> yrs::MapRef {
    let map = |m: &yrs::MapRef, k: String| match m.get(t, &k) {
        Some(yrs::Out::YMap(m)) => m,
        _ => panic!("no map at {k}"),
    };
    let buckets = t.get_map("buckets").unwrap();
    let blocks = map(&map(&buckets, layer.to_string()), "blocks".into());
    let nodes = map(&map(&blocks, page.to_string()), "nodes".into());
    let rows = map(&map(&nodes, node.to_string()), "rowRecords".into());
    let (_, row) = rows.iter(t).next().unwrap();
    let yrs::Out::YMap(row) = row else {
        panic!("row record")
    };
    row
}

fn raw_page(txn: &yrs::TransactionMut) -> yrs::MapRef {
    let mut at = txn.get_map("buckets").unwrap();
    for key in [&raw::id_text(LAYER), "blocks", &raw::id_text(0x20), "nodes"] {
        let Some(yrs::Out::YMap(next)) = at.get(txn, key) else {
            unreachable!()
        };
        at = next;
    }
    at
}

/// Every layer's paint order by UUID; hidden records have none.
fn painted(d: &Document) -> Vec<Vec<Id>> {
    d.layers()
        .iter()
        .map(|l| {
            l.paint_order()
                .into_iter()
                .flat_map(|run| match run {
                    PaintRun::Block(id) => vec![id],
                    PaintRun::Strokes(r) => r.filter_map(|i| d.stroke_id(l.id, i)).collect(),
                    PaintRun::Ink(_, ids) => ids.to_vec(),
                })
                .collect()
        })
        .collect()
}

/// One random edit to ink attached to a page or PDF, or to what it stacks with.
fn edit_attached(d: &mut Document, frames: [Id; 3], pick: &mut dyn FnMut(usize) -> usize) {
    let [page, pdf, _] = frames;
    let layers: Vec<_> = d.layers().iter().map(|l| l.id).collect();
    let layer = layers[pick(layers.len())];
    let [x, y] = [pick(300) as f32, pick(200) as f32];
    let points = pack_stroke(&[[x, y, 2.], [x + 120., y + 30., 3.]], pick(9) as u8);
    let mut elements = Vec::new();
    for l in d.layers() {
        for run in l.paint_order() {
            match run {
                PaintRun::Block(id) => elements.push((l.id, ElementHandle::Block(id))),
                PaintRun::Strokes(r) => elements.extend(
                    r.map(|index| (l.id, ElementHandle::Stroke { layer: l.id, index })),
                ),
                PaintRun::Ink(page, ids) => elements.extend(
                    ids.iter()
                        .map(|&id| (l.id, ElementHandle::Ink { page, id })),
                ),
            }
        }
    }
    let some = (!elements.is_empty()).then(|| elements[pick(elements.len())].clone());
    let inks: Vec<_> = elements
        .iter()
        .filter(|e| matches!(e.1, ElementHandle::Ink { .. }))
        .collect();
    let ink = (!inks.is_empty()).then(|| inks[pick(inks.len())].clone());
    match pick(16) {
        0 | 1 => {
            if pick(2) == 0 {
                d.add_anchored_stroke(page, &points, 0, [0.; 2], pick(4) == 0, 0.);
            } else if let Some(at) = pdf_page(d, pdf, pick(3)) {
                d.add_pdf_ink(pdf, at, layer, &Geometry::Packed(points));
            }
        }
        2 => {
            let blob = d.blobs.insert(b"image".as_slice().into());
            let image = BlockKind::Image(ImageBlock {
                blob,
                source_size: [10, 10],
                crop: [0., 0., 10., 10.],
                source_url: None,
            });
            d.add_block(layer, [x, y, 90., 60.], image);
        }
        3 => d.add_stroke(layer, &points),
        4..=6 => {
            if let Some((l, e)) = some {
                d.reorder(l, &[e], pick(2) == 0);
            }
        }
        7 => {
            let frame = [page, pdf][pick(2)];
            d.move_to_layer(&ElementHandle::Block(frame), layer);
        }
        8 => {
            if let Some((_, e @ ElementHandle::Stroke { .. })) = some {
                if pick(2) == 0 {
                    d.anchor(&e, page, 0, [0.; 2], false);
                } else if let Some(at) = pdf_page(d, pdf, pick(3)) {
                    d.anchor_ink_to_pdf(&e, pdf, at);
                }
            }
        }
        9 => {
            if let Some((_, e)) = ink {
                d.unanchor(&e);
            }
        }
        10 => {
            if let Some((_, ElementHandle::Ink { page, id })) = ink {
                d.cut_registered_ink(page, id, &[([x, y], 12.), ([y, x], 12.)]);
            }
        }
        11 => {
            if let Some((_, ElementHandle::Ink { page, id })) = ink {
                d.remove_ink(page, id);
            }
        }
        12 => _ = d.canvas_undo(pick(3) == 0),
        13 => {
            if let Some(at) = pdf_page(d, pdf, pick(3)) {
                match pick(8) {
                    0 => _ = d.remove_pdf_page(pdf, at),
                    1 => _ = d.insert_pdf_blank(pdf, pick(2), [300., 400.]),
                    2 => _ = d.move_pdf_page(pdf, at, pick(2)),
                    3 => _ = d.set_pdf_horizontal(pdf, pick(2) == 0),
                    4 if pick(4) == 0 => {
                        let blob = d.blobs.insert(b"other".as_slice().into());
                        let pages = vec![[300., 400.]; 2];
                        d.set_kind(pdf, BlockKind::Pdf { blob, pages });
                    }
                    _ => {}
                }
            }
        }
        14 => {
            if pick(3) == 0 {
                let frame = [page, pdf][pick(2)];
                let mut picked = vec![ElementHandle::Block(frame)];
                picked.extend(some.map(|s| s.1));
                let clip = d.copy_elements(&picked, &Default::default());
                if d.layers().iter().map(|l| l.strokes()).sum::<u32>() < 60 {
                    d.paste_elements(&clip, layer, [30., 40.]);
                }
            }
        }
        _ => {
            if pick(3) == 0 {
                d.set_visible(layer, pick(3) != 0);
            } else {
                d.set_layer_locked(layer, pick(4) == 0);
            }
        }
    }
}

#[test]
fn random_concurrent_attached_ink_and_stacking_edits_read_the_same_without_our_codecs() {
    let frames = std::cell::Cell::new(None);
    let start = || {
        let (d, ids) = canvas_with_blocks();
        frames.set(Some(ids));
        d
    };
    meet_at_random(start, |d, pick| {
        edit_attached(d, frames.get().unwrap(), pick)
    });
}

/// Every value below `at` that a peer could write, with the path to it.
fn values(
    t: &impl ReadTxn,
    at: yrs::Out,
    path: String,
    out: &mut Vec<(String, yrs::Out, String)>,
) {
    let inner: Vec<_> = match &at {
        yrs::Out::YMap(m) => m.iter(t).map(|(k, v)| (k.to_owned(), v)).collect(),
        yrs::Out::YArray(a) => a
            .iter(t)
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        _ => return,
    };
    for (key, value) in inner {
        out.push((path.clone(), at.clone(), key.clone()));
        values(t, value, format!("{path}/{key}"), out);
    }
}

/// `value` as another writer might have got it wrong.
fn damaged(value: yrs::Out, pick: &mut dyn FnMut(usize) -> usize) -> Option<Any> {
    let near = |n: f64, pick: &mut dyn FnMut(usize) -> usize| {
        let all = [
            -n,
            n + 0.5,
            0.,
            -1.,
            f64::NAN,
            1e30,
            4294967296.,
            128.,
            n + 1.,
            n / 2.,
        ];
        Any::from(all[pick(all.len())])
    };
    let odd = |pick: &mut dyn FnMut(usize) -> usize| match pick(7) {
        0 => Any::Null,
        1 => Any::Undefined,
        2 => Any::from(""),
        3 => Any::from("nonsense"),
        4 => Any::Bool(pick(2) == 0),
        5 => near(3., pick),
        _ => Any::Buffer([1; 16].as_slice().into()),
    };
    Some(match value {
        yrs::Out::Any(Any::Buffer(b)) if !b.is_empty() && pick(4) > 0 => {
            let mut b = b.to_vec();
            match pick(4) {
                0 => b.truncate(pick(b.len())),
                1 => b.push(pick(256) as u8),
                2 => {
                    let at = pick(b.len().min(40));
                    b[at] = [0, 1, 2, 255][pick(4)];
                }
                _ => {
                    let at = pick(b.len());
                    b[at] ^= 1 << pick(8);
                }
            }
            Any::Buffer(b.into())
        }
        yrs::Out::Any(Any::Number(n)) if pick(3) > 0 => near(n.as_f64()?, pick),
        yrs::Out::Any(Any::Map(m)) if !m.is_empty() && pick(4) > 0 => {
            let mut m = (*m).clone();
            let mut keys: Vec<_> = m.keys().cloned().collect();
            keys.sort();
            let key = keys.swap_remove(pick(keys.len()));
            match damaged(yrs::Out::Any(m[&key].clone()), pick).filter(|_| pick(4) > 0) {
                Some(v) => _ = m.insert(key, v),
                None => _ = m.remove(&key),
            }
            Any::from(m)
        }
        yrs::Out::Any(Any::Array(a)) if !a.is_empty() && pick(4) > 0 => {
            let mut a = a.to_vec();
            let at = pick(a.len());
            match damaged(yrs::Out::Any(a[at].clone()), pick).filter(|_| pick(4) > 0) {
                Some(v) => a[at] = v,
                None => _ = a.remove(at),
            }
            Any::from(a)
        }
        _ => odd(pick),
    })
}

/// A stranger damages one value at a time in a document in use. `SEEDS=<n>` runs more.
#[test]
fn random_damage_inside_a_document_reads_the_same_without_our_codecs() {
    random_damage(false);
}

#[test]
fn layers_going_from_a_document_with_repeated_uuids_read_the_same_without_our_codecs() {
    random_damage(true);
}

/// Copies strokes with their registers, and simple blocks, into other buckets.
fn repeat(txn: &mut yrs::TransactionMut, pick: &mut dyn FnMut(usize) -> usize) {
    use yrs::{Out, ReadTxn};
    let buckets = txn.get_map("buckets").unwrap();
    let mut all: Vec<(String, yrs::MapRef)> = buckets
        .iter(txn)
        .filter_map(|(k, v)| match v {
            Out::YMap(m) => Some((k.to_owned(), m)),
            _ => None,
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    let inner = |txn: &yrs::TransactionMut, m: &yrs::MapRef, k: &str| match m.get(txn, k) {
        Some(Out::YMap(m)) => Some(m),
        _ => None,
    };
    for (from, to) in [(0, 1), (1, 0)] {
        let [Some(a), Some(b)] = [all.get(from), all.get(to)] else {
            return;
        };
        let (Some(Out::YArray(records)), Some(Out::YArray(into))) =
            (a.1.get(txn, "strokes"), b.1.get(txn, "strokes"))
        else {
            continue;
        };
        let found: Vec<_> = records
            .iter(txn)
            .filter_map(|v| match v {
                Out::Any(Any::Buffer(x)) if x.len() > 33 => Some(x),
                _ => None,
            })
            .collect();
        let owner: Id = b.0.parse().unwrap();
        for record in found {
            if pick(3) != 0 {
                continue;
            }
            let id = raw::id_text(u128::from_be_bytes(record[..16].try_into().unwrap()));
            let at = pick(into.len(txn) as usize + 1) as u32;
            into.insert(txn, at, Any::Buffer(record));
            let entry = inner(txn, &a.1, "inkPlacement").and_then(|m| m.get(txn, &id));
            let (Some(Out::Any(Any::Buffer(value))), Some(register)) =
                (entry, inner(txn, &b.1, "inkPlacement"))
            else {
                continue;
            };
            let mut value = value.to_vec();
            // A route names its own bucket.
            if value.len() == 48 {
                value[..16].copy_from_slice(owner.as_bytes());
            }
            register.insert(txn, id, Any::Buffer(value.into()));
        }
        let (Some(blocks), Some(into)) =
            (inner(txn, &a.1, "blocks"), inner(txn, &b.1, "blocks"))
        else {
            continue;
        };
        let mut found: Vec<_> = blocks
            .iter(txn)
            .filter_map(|(k, v)| match v {
                Out::YMap(m) => Some((k.to_owned(), m)),
                _ => None,
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        for (key, block) in found {
            let fields: Option<Vec<(String, Any)>> = block
                .iter(txn)
                .map(|(k, v)| match v {
                    Out::Any(v) => Some((k.to_owned(), v)),
                    _ => None,
                })
                .collect();
            if let Some(fields) = fields.filter(|_| pick(3) == 0) {
                into.insert(txn, key, MapPrelim::from_iter(fields));
            }
        }
    }
}

/// Deletes a layer's record, or puts back one that is gone.
fn toggle_layer(txn: &mut yrs::TransactionMut, pick: &mut dyn FnMut(usize) -> usize) -> String {
    use yrs::ReadTxn;
    let layers = txn.get_map("layers").unwrap();
    let mut keys: Vec<String> = (txn.get_map("buckets").unwrap().keys(txn))
        .map(str::to_owned)
        .collect();
    keys.sort();
    if keys.is_empty() {
        return "no bucket left".into();
    }
    let key = keys[pick(keys.len())].clone();
    if layers.remove(txn, &key).is_some() {
        format!("layers/{key} removed")
    } else {
        let id: Id = key.parse().unwrap();
        let record = [("placement", Any::Buffer(id.as_bytes().as_slice().into()))];
        layers.insert(txn, key.clone(), MapPrelim::from_iter(record));
        format!("layers/{key} added")
    }
}

fn random_damage(repeats: bool) {
    let seeds: u64 = std::env::var("SEEDS").map_or(30, |s| s.parse().unwrap());
    let mut wrong = Vec::new();
    for seed in 0..seeds {
        let mut state = seed;
        let mut pick = |n: usize| {
            state = state
                .wrapping_mul(0x5851_f42d_4c95_7f2d)
                .wrapping_add(0x1405_7b7e_f767_814f);
            (state >> 33) as usize % n
        };
        let (mut d, frames) = canvas_with_blocks();
        for _ in 0..40 {
            // A little of everything, but never a document without layers.
            for kind in 0..3 {
                let was = d.encode();
                match kind {
                    0 => edit_blocks(&mut d, frames, &mut pick),
                    1 => edit_attached(&mut d, frames, &mut pick),
                    _ => edit_ink(&mut d, &mut pick),
                }
                if d.layers().is_empty() {
                    d = Document::load(&was).unwrap();
                }
            }
        }
        // Reopened, because the edits left the layout of a text here that is not stored.
        let mut d = Document::load(&d.encode()).unwrap();
        let stranger = raw::open(&d.encode()).unwrap();
        if repeats {
            let before = stranger.transact().state_vector();
            repeat(&mut stranger.transact_mut(), &mut pick);
            let update = stranger.transact().encode_state_as_update_v1(&before);
            d.session(Document::FORMAT)
                .unwrap()
                .apply_update(&update)
                .unwrap();
        }
        for step in 0..40 {
            let before = stranger.transact().state_vector();
            let what = if repeats && pick(3) == 0 {
                toggle_layer(&mut stranger.transact_mut(), &mut pick)
            } else {
                let mut txn = stranger.transact_mut();
                let mut all = Vec::new();
                for root in ["layers", "buckets", "destinations"] {
                    let map = yrs::Out::YMap(txn.get_map(root).unwrap());
                    values(&txn, map, root.into(), &mut all);
                }
                let order = yrs::Out::YArray(txn.get_array("layerOrder").unwrap());
                values(&txn, order, "layerOrder".into(), &mut all);
                all.sort_by(|a, b| (&a.0, &a.2).cmp(&(&b.0, &b.2)));
                if all.is_empty() {
                    break;
                }
                let (path, parent, key) = all.swap_remove(pick(all.len()));
                let gone = pick(6) == 0;
                // Admission refuses anything but bytes directly in these two roots.
                let allowed = |v: &Any| {
                    matches!(v, Any::Buffer(_))
                        || !["layerOrder", "destinations"].contains(&&*path)
                };
                let change = match parent {
                    yrs::Out::YMap(m) => {
                        let new = damaged(m.get(&txn, &key).unwrap(), &mut pick);
                        match new.filter(|v| !gone && allowed(v)) {
                            Some(v) => _ = m.insert(&mut txn, key.clone(), v.clone()),
                            None => _ = m.remove(&mut txn, &key),
                        }
                        m.get(&txn, &key)
                    }
                    yrs::Out::YArray(a) => {
                        let at = key.parse().unwrap();
                        let old = a.get(&txn, at).unwrap();
                        let new = damaged(old, &mut pick);
                        a.remove(&mut txn, at);
                        if let Some(v) = new.filter(|v| !gone && allowed(v)) {
                            a.insert(&mut txn, at, v);
                        }
                        a.get(&txn, at)
                    }
                    _ => unreachable!(),
                };
                format!("{path}/{key} = {change:?}")
            };
            let update = stranger.transact().encode_state_as_update_v1(&before);
            let apply = std::panic::AssertUnwindSafe(|| {
                d.session(Document::FORMAT)
                    .unwrap()
                    .apply_update(&update)
                    .unwrap();
            });
            if std::panic::catch_unwind(apply).is_err() {
                wrong.push(format!(
                    "seed {seed} step {step} {what}\napplying it panicked"
                ));
                break;
            }
            let reopened = Document::load(&d.encode()).unwrap();
            let compare = |d: &Document| {
                let run = std::panic::AssertUnwindSafe(|| differences(d));
                std::panic::catch_unwind(run).unwrap_or_else(|_| vec!["panicked".into()])
            };
            let mut found = compare(&reopened);
            if found.is_empty() {
                found = compare(&d);
                if painted(&d) != painted(&reopened) {
                    found.push("order".into());
                }
                found
                    .iter_mut()
                    .for_each(|f| f.insert_str(0, "only before reopening: "));
            }
            if !found.is_empty() {
                wrong.push(format!(
                    "seed {seed} step {step} {what}\n{}",
                    found.join("\n")
                ));
                break;
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {seeds}\n{}",
        wrong.len(),
        wrong.join("\n\n")
    );
}
