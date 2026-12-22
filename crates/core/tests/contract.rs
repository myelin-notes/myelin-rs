#[path = "contract_reader.rs"]
mod contract_reader;
use contract_reader::{self as raw, Anchor, Block as RawBlock, Item, Runs};
use myelin_core::{
    anchor::{BlockAnchorTarget, Slot},
    block::*,
    doc::*,
    node::*,
    shape::Shape,
    stroke::*,
    table::Table,
    transform::Affine,
};
use std::collections::BTreeMap;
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
                    && a.connected == b.connected
                    && close(&a.point, &[b.at[0], b.at[1], b.radius])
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
    }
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
    d.eq(
        "pattern",
        style.pattern.map(|p| p.name().to_owned()),
        named("pattern"),
    );
    d.eq("background", style.background.clone(), named("background"));
    for (l, mine) in doc.layers().iter().zip(&canvas.layers) {
        let mut theirs = Vec::new();
        for run in l.paint_order() {
            match run {
                PaintRun::Block(id) => theirs.push(Err(id)),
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
                    let shown = doc.display_stroke(l.id, *index).unwrap();
                    let shown: Vec<_> = shown.samples().collect();
                    d.points(&format!("stroke {:x}", s.id), &shown, s);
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
                (Err(id), Item::Block(b)) => block(&mut d, doc, *id, b),
                _ => {}
            }
        }
    }
    let theirs = doc.pdf_ink().into_iter().map(|i| (u(i.page), i));
    for (t, mine) in theirs.zip(&canvas.pdf_ink) {
        d.eq("PDF ink", (t.0, u(t.1.id)), (mine.0, mine.1.id));
        d.points("PDF ink", &samples(&t.1.points, &t.1.wide), &mine.1);
    }
    d.eq("PDF ink", doc.pdf_ink().len(), canvas.pdf_ink.len());
    d.eq(
        "fallback ink",
        doc.fallback_ink().len(),
        canvas.fallback.len(),
    );
    for (t, mine) in doc.fallback_ink().iter().zip(&canvas.fallback) {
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
    let string = |k: &str| match mine.fields.get(k) {
        Some(Any::String(s)) => s.to_string(),
        _ => String::new(),
    };
    d.eq(
        &format!("{what} transform"),
        (
            theirs.transform.translation(),
            theirs.transform.scale(),
            theirs.transform.radians(),
        ),
        (mine.translation, mine.scale, mine.rotation),
    );
    match (&theirs.anchor, &mine.anchor) {
        (None, None) => {
            d.check(
                || format!("{what} rect {:?} {:?}", theirs.rect, mine.rect),
                close(&theirs.rect, &mine.rect),
            );
        }
        (Some(a), Some(Anchor::Pdf { frame, page, .. })) => {
            let BlockAnchorTarget::Pdf(p) = &a.target else {
                panic!()
            };
            d.eq("PDF anchor", (u(a.frame), u(p.page)), (*frame, *page));
        }
        (
            Some(a),
            Some(Anchor::Text {
                frame, at, world, ..
            }),
        ) => {
            d.eq(
                "anchor",
                (u(a.frame), a.d, a.fallback),
                (*frame, *at, *world),
            );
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
                ..NodeData::plain(Kind::Code { lang: "".into() }, text)
            };
            d.runs(&what, &data, &mine.text, false);
            d.eq(
                &what,
                [*size, *color as f32],
                [number("size"), number("color")],
            );
        }
        BlockKind::Latex { src, color } => {
            d.eq(
                &what,
                (src.clone(), *color as f32),
                (string("src"), number("color")),
            );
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
        }
        BlockKind::Shape { shape, size, .. } => {
            d.eq(
                &what,
                (shape.name().to_owned(), *size),
                (string("shape"), number("size")),
            );
        }
        BlockKind::Audio { transcript, .. } => d.eq(
            &what,
            transcript
                .iter()
                .map(|s| (s.start, s.text.clone()))
                .collect::<Vec<_>>(),
            mine.captions
                .iter()
                .map(|c| (c.1[0] as f32, c.2.clone()))
                .collect(),
        ),
        BlockKind::CodeOutput { .. } => {}
        BlockKind::Pdf { .. } => {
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
                let theirs = doc.pdf_page_rect(id, p.id).unwrap().0;
                let mine = raw::page_rect(mine, u(p.id)).unwrap();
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
                (number("page_h"), number("margin")),
            );
            d.eq(
                &what,
                p.nodes.iter().map(|n| u(n.id)).collect::<Vec<_>>(),
                mine.nodes.iter().map(|n| n.id).collect(),
            );
            for (n, m) in p.nodes.iter().zip(&mine.nodes) {
                node(d, n, m);
            }
            let ink_slots = mine.ink.iter().map(|i| (i.ink.id, i.node, i.gap, i.shared));
            let slots: Vec<Slot> = doc.page_slots(id);
            let own: Vec<_> = slots.iter().take(p.ink.len()).collect();
            d.eq("page ink", own.len(), ink_slots.len());
            for (s, m) in own.iter().zip(ink_slots) {
                d.eq("slot", (u(s.id), s.node, s.shared.map(u)), (m.0, m.1, m.3));
                let gaps = [s.gap, m.2].map(|g| g.map_or(vec![], |g| vec![g]));
                d.check(|| format!("gap {gaps:?}"), close(&gaps[0], &gaps[1]));
            }
            for (i, m) in p.ink.iter().zip(&mine.ink) {
                d.points("page ink", &samples(&i.points, &i.wide), &m.ink);
            }
        }
    }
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
    d.eq(
        &what,
        n.style.iter().map(|s| s.0.clone()).collect::<Vec<_>>(),
        m.style.keys().cloned().collect(),
    );
    if let Kind::Figure { caption, .. } = &n.kind {
        d.runs("caption", caption, &m.caption, true);
    }
    let (Kind::Table(t), Some(m)) = (&n.kind, &m.table) else {
        return;
    };
    d.eq("columns", &t.columns, &m.columns);
    d.eq("ratios", &t.ratios, &m.ratios);
    d.eq("head", &t.head, &m.head);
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
        4 => _ = d.reorder(layer, &[e], false),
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
        },
        Kind::Math,
        Kind::Rule,
        Kind::Table(Box::new(Table::blank(1, 2))),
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
    let op = pick(28);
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
            _ = d.anchor(
                &stroke(layer, pick(n as usize) as u32),
                page,
                node,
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
                d.anchor(&ElementHandle::Block(b), page, node, origin, pick(2) == 0);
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
        26 => _ = d.insert_object(page, Pos { node, at: 0 }, "y"),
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
            match pick(10) {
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
    live: bool,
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
            for d in if live {
                vec![&ra, &rb, &a, &b]
            } else {
                vec![&ra, &rb]
            } {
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

// The live stack of pieces that inherit a layer can differ from a reload, so ink checks reloads only.
#[test]
fn random_concurrent_ink_edits_read_the_same_without_our_codecs() {
    let start = || {
        let mut d = Document::new();
        (d.add_layer(), d.add_layer());
        d
    };
    meet_at_random(start, false, edit_ink);
}

#[test]
fn random_concurrent_block_and_page_edits_read_the_same_without_our_codecs() {
    let frames = std::cell::Cell::new(None);
    let start = || {
        let (d, ids) = canvas_with_blocks();
        frames.set(Some(ids));
        d
    };
    meet_at_random(start, true, |d, pick| {
        edit_blocks(d, frames.get().unwrap(), pick)
    });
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
            "pageInk",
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
    assert_eq!(shown, [1, 3, 5, 7, 9, 12]);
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
                ("sourceUrl", Any::Null.into()),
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
                ("filled", on(false)),
            ],
        )
    };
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
                ],
            ),
        ),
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
    let expect = [0x10, 0x12, 0x14, 0x15, 0x17, 0x19, 0x1a, 0x1c, 0x1d];
    let doc = write(
        vec![],
        blocks,
        vec![("placements", keyed([(0x14, b([0; 16]))]))],
        |txn, layers| {
            let style = m([
                ("pattern", t("dots")),
                ("background", t("#123456")),
                ("patternMode", t("later")),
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
    let rows = keyed([
        row(
            vec![
                (c[0], y("a")),
                (c[1], y("b")),
                (":head", on(true)),
                (key(c[0], "h"), on(false)),
                (key(c[1], "ls"), t("double")),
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
            vec![(c[2], y("z")), (key(c[2], "cols"), t("nonsense"))],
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
            ("name".into(), t("P")),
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
