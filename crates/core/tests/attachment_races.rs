use myelin_core::{
    block::{BlockKind, Id, Page},
    doc::{Document, ElementHandle, HistoryResult, PaintRun},
    node::{Kind, NodeData},
    stroke,
};
use yrs::{Any, Array, Doc, Map, Out, StateVector, Transact, Update, updates::decoder::Decode};

struct Fix {
    doc: Document,
    owner: Id,
    side: Id,
    frames: Id,
    bystander: Id,
    pdf: Id,
    pages: [Id; 2],
    text: [Id; 3],
}

fn line(y: f32) -> Vec<[u32; 2]> {
    stroke::pack_stroke(&[[20., y, 2.], [220., y, 2.]], 5)
}

fn text_page(doc: &mut Document, layer: Id, x: f32) -> Id {
    let page = doc
        .add_block(layer, [x, 0., 300., 300.], BlockKind::Page(Page::custom()))
        .unwrap();
    doc.insert_node(page, 0, NodeData::plain(Kind::Para, "text"))
        .unwrap();
    page
}

fn pdf_block(doc: &mut Document, layer: Id) -> Id {
    let blob = doc.blobs.insert(b"source".as_slice().into());
    doc.add_block(
        layer,
        [5., 7., 317., 700.],
        BlockKind::Pdf {
            blob,
            pages: vec![[200., 200.]; 2],
        },
    )
    .unwrap()
}

fn fix() -> Fix {
    let mut doc = Document::new();
    let owner = doc.add_layer();
    let side = doc.add_layer();
    let frames = doc.add_layer();
    let bystander = doc.add_layer();
    doc.add_stroke(bystander, &line(900.));
    let pdf = pdf_block(&mut doc, frames);
    let pages = doc.pdf_pages(pdf).unwrap();
    let pages = [pages[0].id, pages[1].id];
    let text = [500., 900., 1300.].map(|x| text_page(&mut doc, frames, x));
    Fix {
        doc,
        owner,
        side,
        frames,
        bystander,
        pdf,
        pages,
        text,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Born {
    Free,
    Page,
}

fn born(f: &mut Fix, born: Born, y: f32) -> Id {
    match born {
        Born::Free => {
            f.doc.add_stroke(f.owner, &line(y));
            let layer = &f.doc.layers()[0];
            f.doc.stroke_id(f.owner, layer.strokes() - 1).unwrap()
        }
        Born::Page => {
            let ElementHandle::Ink { id, .. } = f
                .doc
                .add_anchored_stroke(f.text[0], &line(y), 0, [0.; 2], false, 0.)
                .unwrap()
            else {
                panic!("expected ink");
            };
            id
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    Free(Id),
    Text(Id),
    Pdf(Id, Id),
    Fallback(Id),
}

type Seen = (At, [f32; 4]);

fn handle(doc: &Document, at: At, id: Id) -> ElementHandle {
    match at {
        At::Free(layer) => {
            let index = doc
                .layers()
                .iter()
                .find(|l| l.id == layer)
                .unwrap()
                .stroke_index(id)
                .unwrap();
            ElementHandle::Stroke { layer, index }
        }
        At::Text(page) | At::Pdf(page, _) | At::Fallback(page) => {
            ElementHandle::Ink { page, id }
        }
    }
}

fn places(doc: &Document, id: Id) -> Vec<At> {
    let mut found = Vec::new();
    for layer in doc.layers() {
        if layer.stroke_index(id).is_some() {
            found.push(At::Free(layer.id));
        }
        let mut painted = 0;
        for run in layer.paint_order() {
            match run {
                PaintRun::Strokes(run) => {
                    painted += run
                        .filter(|&i| doc.stroke_id(layer.id, i) == Some(id))
                        .count();
                }
                PaintRun::Ink(block, ids) => {
                    if let BlockKind::Page(page) = &doc.find_block(block).unwrap().1.kind {
                        found.extend(
                            page.ink
                                .iter()
                                .filter(|ink| ink.id == id && ids.contains(&id))
                                .map(|_| At::Text(block)),
                        );
                    }
                }
                PaintRun::Block(_) => {}
            }
        }
        assert!(painted <= 1, "painted twice");
    }
    found.extend(
        doc.pdf_ink()
            .iter()
            .filter(|ink| ink.id == id)
            .map(|ink| At::Pdf(ink.page, doc.pdf_ink_target(ink.page, id).unwrap())),
    );
    found.extend(
        doc.fallback_ink()
            .iter()
            .filter(|ink| ink.id == id)
            .map(|ink| At::Fallback(ink.page)),
    );
    found
}

#[track_caller]
fn seen(doc: &Document, id: Id) -> Seen {
    let found = places(doc, id);
    assert_eq!(found.len(), 1, "visible representations of {id}: {found:?}");
    let bounds = doc.bounds(&handle(doc, found[0], id)).unwrap();
    (found[0], bounds)
}

/// Independent reader: array records holding `id`.
fn backings(doc: &Document, id: Id) -> usize {
    let raw = Doc::new();
    let buckets = raw.get_or_insert_map("buckets");
    raw.transact_mut()
        .apply_update(Update::decode_v1(&doc.encode()[8..]).unwrap())
        .unwrap();
    let txn = raw.transact();
    let mut count = 0;
    for (_, bucket) in buckets.iter(&txn) {
        let Out::YMap(bucket) = bucket else { continue };
        if let Some(Out::YArray(strokes)) = bucket.get(&txn, "strokes") {
            count += strokes
                .iter(&txn)
                .filter(|value| {
                    matches!(value, Out::Any(Any::Buffer(b)) if b.len() != 33 && b.starts_with(id.as_bytes()))
                })
                .count();
        }
    }
    count
}

fn records(doc: &Document, ids: &[Id]) -> Vec<usize> {
    ids.iter().map(|&id| backings(doc, id)).collect()
}

fn load(doc: &Document) -> Document {
    Document::load(&doc.encode()).unwrap()
}

fn sv(doc: &mut Document) -> StateVector {
    doc.session(Document::FORMAT).unwrap().state_vector()
}

fn delta(doc: &mut Document, since: &StateVector) -> Vec<u8> {
    doc.session(Document::FORMAT).unwrap().update_since(since)
}

fn deliver(doc: &mut Document, updates: &[&[u8]]) {
    let mut session = doc.session(Document::FORMAT).unwrap();
    for update in updates {
        session.apply_update(update).unwrap();
    }
}

fn sync(a: &mut Document, b: &mut Document) {
    let (va, vb) = (sv(a), sv(b));
    let (ua, ub) = (delta(a, &vb), delta(b, &va));
    deliver(a, &[&ub, &ub]);
    deliver(b, &[&ua, &ua]);
}

#[track_caller]
fn near(a: [f32; 4], b: [f32; 4], tolerance: f32) {
    assert!(
        a.iter().zip(b).all(|(a, b)| (a - b).abs() <= tolerance),
        "{a:?} != {b:?}"
    );
}

#[track_caller]
fn same(a: Seen, b: Seen) {
    assert_eq!(a.0, b.0);
    near(a.1, b.1, 0.1);
}

fn epoch(doc: &Document, layer: Id) -> u64 {
    doc.layers().iter().find(|l| l.id == layer).unwrap().epoch()
}

#[derive(Clone, Copy, Debug)]
enum Place {
    Route(Id),
    Text(Id),
    Pdf(Id),
}

fn place(f: &Fix, doc: &mut Document, id: Id, to: Place) {
    let from = handle(doc, seen(doc, id).0, id);
    match to {
        Place::Route(layer) => {
            let free = match from {
                ElementHandle::Ink { .. } => doc.unanchor(&from).unwrap(),
                free => free,
            };
            // Releasing page-born ink can already land on the destination.
            let there = matches!(free, ElementHandle::Stroke { layer: l, .. } if l == layer);
            assert!(doc.move_to_layer(&free, layer) != there);
        }
        Place::Text(page) => {
            doc.anchor(&from, page, 0, [0.; 2], false).unwrap();
        }
        Place::Pdf(page) => {
            doc.anchor_ink_to_pdf(&from, f.pdf, page).unwrap();
        }
    }
}

#[test]
fn every_pair_of_concurrent_placements_converges_on_one_representation() {
    for birth in [Born::Free, Born::Page] {
        let mut f = fix();
        let id = born(&mut f, birth, 40.);
        let [_, t1, t2] = f.text;
        let route = [Place::Route(f.side), Place::Route(f.frames)];
        let text = [Place::Text(t1), Place::Text(t2)];
        let pdf = [Place::Pdf(f.pages[0]), Place::Pdf(f.pages[1])];
        let pairs = [
            (route[0], route[1]),
            (text[0], text[1]),
            (pdf[0], pdf[1]),
            (route[0], text[0]),
            (route[0], pdf[0]),
            (text[0], pdf[0]),
        ];
        for (pa, pb) in pairs {
            let mut base = load(&f.doc);
            let start = sv(&mut base);
            let (mut a, mut b) = (load(&base), load(&base));
            place(&f, &mut a, id, pa);
            place(&f, &mut b, id, pb);
            let (x, y) = (delta(&mut a, &start), delta(&mut b, &start));
            let (sa, sb) = (seen(&a, id), seen(&b, id));
            let (mut c, mut d) = (load(&base), load(&base));
            let epochs = [&a, &b, &c, &d].map(|doc| epoch(doc, f.bystander));
            deliver(&mut a, &[&y, &y]);
            deliver(&mut b, &[&x, &x]);
            deliver(&mut c, &[&x, &y, &x, &y]);
            deliver(&mut d, &[&y, &x, &y, &x]);
            let won = seen(&a, id);
            assert!(
                [sa, sb]
                    .iter()
                    .any(|s| s.0 == won.0
                        && s.1.iter().zip(won.1).all(|(a, b)| (a - b).abs() < 0.1)),
                "{birth:?} {pa:?} {pb:?}: {won:?} is neither {sa:?} nor {sb:?}"
            );
            for (doc, before) in [&a, &b, &c, &d].into_iter().zip(epochs) {
                same(seen(doc, id), won);
                same(seen(&load(doc), id), won);
                assert_eq!(backings(doc, id), 1, "{birth:?} {pa:?} {pb:?}");
                assert_eq!(epoch(doc, f.bystander), before);
            }
        }
    }
}

fn visible_ids(doc: &Document, skip: Id) -> Vec<Id> {
    let mut ids = Vec::new();
    for layer in doc.layers().iter().filter(|l| l.id != skip) {
        ids.extend((0..layer.strokes()).filter_map(|i| doc.stroke_id(layer.id, i)));
        for run in layer.paint_order() {
            if let PaintRun::Block(block) = run
                && let BlockKind::Page(page) = &doc.find_block(block).unwrap().1.kind
            {
                ids.extend(page.ink.iter().map(|ink| ink.id));
            }
        }
    }
    ids.extend(doc.pdf_ink().iter().map(|ink| ink.id));
    ids.extend(doc.fallback_ink().iter().map(|ink| ink.id));
    ids.sort();
    ids
}

#[track_caller]
fn agree(f: &Fix, docs: [&Document; 2]) -> Vec<Id> {
    let ids = visible_ids(docs[0], f.bystander);
    assert!(
        ids.windows(2).all(|w| w[0] != w[1]),
        "duplicate UUID: {ids:?}"
    );
    for doc in [docs[1], &load(docs[0]), &load(docs[1])] {
        assert_eq!(visible_ids(doc, f.bystander), ids);
        for &id in &ids {
            same(seen(doc, id), seen(docs[0], id));
        }
    }
    ids
}

#[test]
fn concurrent_precise_cut_and_pdf_attachment_keep_each_survivor_once() {
    for birth in [Born::Free, Born::Page] {
        for cut_wins_delivery in [false, true] {
            let mut f = fix();
            let id = born(&mut f, birth, 40.);
            let (mut a, mut b) = (load(&f.doc), load(&f.doc));
            place(&f, &mut a, id, Place::Pdf(f.pages[0]));
            match birth {
                Born::Free => b.cut_strokes(f.owner, &[([120., 40.], 5.)]),
                Born::Page => b.cut_registered_ink(f.text[0], id, &[([120., 40.], 5.)]),
            }
            if cut_wins_delivery {
                sync(&mut b, &mut a);
            } else {
                sync(&mut a, &mut b);
            }
            let ids = agree(&f, [&a, &b]);
            assert_eq!(ids.len(), 2, "{birth:?}");
            for &piece in &ids {
                assert_eq!(seen(&a, piece).0, At::Pdf(f.pdf, f.pages[0]), "{birth:?}");
            }
        }
    }
}

#[test]
fn split_alias_routes_race_a_pdf_attachment_without_duplicates() {
    for exchanged in [false, true] {
        for swap in [false, true] {
            let mut f = fix();
            born(&mut f, Born::Free, 40.);
            let (mut a, mut b) = (load(&f.doc), load(&f.doc));
            a.cut_strokes(f.owner, &[([120., 40.], 5.)]);
            b.cut_strokes(f.owner, &[([124., 40.], 5.)]);
            let aliases = [
                a.stroke_id(f.owner, 1).unwrap(),
                b.stroke_id(f.owner, 1).unwrap(),
            ];
            assert_ne!(aliases[0], aliases[1]);
            if exchanged {
                sync(&mut a, &mut b);
            }
            if swap {
                std::mem::swap(&mut a, &mut b);
            }
            let right = |doc: &Document| ElementHandle::Stroke {
                layer: f.owner,
                index: 1.min(doc.layers()[0].strokes() - 1),
            };
            let (ha, hb) = (right(&a), right(&b));
            a.anchor_ink_to_pdf(&ha, f.pdf, f.pages[0]).unwrap();
            assert!(b.move_to_layer(&hb, f.side));
            sync(&mut a, &mut b);
            let ids = agree(&f, [&a, &b]);
            assert_eq!(ids.len(), 2, "exchanged={exchanged} swap={swap}: {ids:?}");
            let survivor = *ids.iter().find(|id| aliases.contains(id)).unwrap();
            let at = seen(&a, survivor).0;
            assert!(
                at == At::Free(f.side) || at == At::Pdf(f.pdf, f.pages[0]),
                "{at:?}"
            );
        }
    }
}

#[test]
fn placement_delivered_before_its_backing_or_target_resolves_when_it_arrives() {
    #[derive(Clone, Copy, Debug)]
    enum Late {
        BackingForPdf,
        BackingForRoute,
        Frame,
        PdfPage,
        TextPage,
        FrameForPageBorn,
    }
    for late in [
        Late::BackingForPdf,
        Late::BackingForRoute,
        Late::Frame,
        Late::PdfPage,
        Late::TextPage,
        Late::FrameForPageBorn,
    ] {
        let mut f = fix();
        let birth = if matches!(late, Late::FrameForPageBorn) {
            Born::Page
        } else {
            Born::Free
        };
        let mut id = None;
        if !matches!(late, Late::BackingForPdf | Late::BackingForRoute) {
            id = Some(born(&mut f, birth, 40.));
        }
        let mut c = load(&f.doc);
        let start = sv(&mut f.doc);
        // The missing half, authored by `first`.
        let mut first = load(&f.doc);
        let (mut frame, mut page, mut text) = (f.pdf, f.pages[0], f.text[1]);
        match late {
            Late::BackingForPdf | Late::BackingForRoute => {
                first.add_stroke(f.owner, &line(40.));
                id = first.stroke_id(f.owner, 0);
            }
            Late::Frame | Late::FrameForPageBorn => {
                frame = pdf_block(&mut first, f.frames);
                page = first.pdf_pages(frame).unwrap()[0].id;
            }
            Late::PdfPage => {
                page = first.insert_pdf_blank(f.pdf, 2, [200., 200.]).unwrap();
            }
            Late::TextPage => text = text_page(&mut first, f.frames, 1700.),
        }
        let id = id.unwrap();
        let missing = delta(&mut first, &start);
        let seen_first = sv(&mut first);
        let mut second = load(&first);
        let from = handle(&second, seen(&second, id).0, id);
        match late {
            Late::BackingForRoute => assert!(second.move_to_layer(&from, f.side)),
            Late::TextPage => {
                second.anchor(&from, text, 0, [0.; 2], false).unwrap();
            }
            _ => {
                second.anchor_ink_to_pdf(&from, frame, page).unwrap();
            }
        }
        let placed = delta(&mut second, &seen_first);
        deliver(&mut c, &[&placed, &placed]);
        let early = places(&c, id);
        assert!(early.len() <= 1, "{late:?}: {early:?}");
        match late {
            Late::BackingForPdf | Late::BackingForRoute => {
                assert!(early.is_empty(), "{late:?}")
            }
            _ => assert_eq!(early.len(), 1, "{late:?}"),
        }
        let mut reloaded = load(&c);
        for doc in [&mut c, &mut reloaded] {
            deliver(doc, &[&missing, &placed, &missing]);
            same(seen(doc, id), seen(&second, id));
            same(seen(&load(doc), id), seen(&second, id));
            assert_eq!(backings(doc, id), 1, "{late:?}");
        }
    }
}

/// Free-born, page-born and a two-piece cut stroke, all attached to the first PDF page.
fn attached(f: &mut Fix) -> Vec<Id> {
    let free = born(f, Born::Free, 40.);
    let page = born(f, Born::Page, 60.);
    let cut = born(f, Born::Free, 80.);
    let index = f.doc.layers()[0].stroke_index(cut).unwrap();
    f.doc.cut_strokes(f.owner, &[([120., 80.], 5.)]);
    let tail = f.doc.stroke_id(f.owner, index + 1).unwrap();
    let ids = vec![free, page, cut, tail];
    let mut doc = load(&f.doc);
    for &id in &ids {
        place(f, &mut doc, id, Place::Pdf(f.pages[0]));
    }
    f.doc = doc;
    ids
}

#[test]
fn source_replacement_and_page_removal_fall_back_and_return_on_undo() {
    for replace in [true, false] {
        let mut f = fix();
        let ids = attached(&mut f);
        f.doc
            .set_rect(&ElementHandle::Block(f.pdf), [5., 7., 500., 1100.])
            .unwrap();
        let resolved: Vec<_> = ids.iter().map(|&id| seen(&f.doc, id)).collect();
        let mut peer = load(&f.doc);
        f.doc.enable_canvas_history();
        f.doc.canvas_undo_boundary();
        if replace {
            let blob = f.doc.blobs.insert(b"replacement".as_slice().into());
            f.doc.set_kind(
                f.pdf,
                BlockKind::Pdf {
                    blob,
                    pages: vec![[200., 200.]; 2],
                },
            );
        } else {
            assert!(f.doc.remove_pdf_page(f.pdf, f.pages[0]));
        }
        sync(&mut f.doc, &mut peer);
        agree(&f, [&f.doc, &peer]);
        for (&id, resolved) in ids.iter().zip(&resolved) {
            let (at, bounds) = seen(&f.doc, id);
            assert_eq!(at, At::Fallback(f.pdf), "replace={replace}");
            // Authored fallback keeps the size from before the frame was resized.
            assert!(bounds[2] < resolved.1[2]);
        }
        assert_eq!(records(&f.doc, &ids), [1, 1, 1, 0]);
        for (redo, expect_resolved) in [(false, true), (true, false), (false, true)] {
            assert_eq!(f.doc.replay_canvas_history(redo), HistoryResult::Applied);
            sync(&mut f.doc, &mut peer);
            agree(&f, [&f.doc, &peer]);
            for (&id, &resolved) in ids.iter().zip(&resolved) {
                if expect_resolved {
                    same(seen(&f.doc, id), resolved);
                } else {
                    assert_eq!(seen(&f.doc, id).0, At::Fallback(f.pdf));
                }
            }
        }
    }
}

#[test]
fn frame_and_layer_deletion_take_resolved_ink_atomically_and_keep_the_rest() {
    for by_layer in [false, true] {
        let mut f = fix();
        let ids = attached(&mut f);
        let unresolved = born(&mut f, Born::Free, 100.);
        place(&f, &mut load(&f.doc), unresolved, Place::Pdf(f.pages[1]));
        let mut doc = load(&f.doc);
        place(&f, &mut doc, unresolved, Place::Pdf(f.pages[1]));
        assert!(doc.remove_pdf_page(f.pdf, f.pages[1]));
        let unseen = {
            f.doc = doc;
            born(&mut f, Born::Free, 120.)
        };
        let delete = |doc: &mut Document| {
            if by_layer {
                doc.remove_layer(f.frames);
            } else {
                doc.remove_block(f.pdf);
            }
        };

        // Any locked resolved piece refuses the whole deletion.
        for &id in &ids {
            let mut locked = load(&f.doc);
            let ink = handle(&locked, seen(&locked, id).0, id);
            assert!(locked.set_locked(&ink, true));
            let before = locked.encode();
            delete(&mut locked);
            assert_eq!(locked.encode(), before, "by_layer={by_layer}");
        }

        let mut a = load(&f.doc);
        let mut b = load(&f.doc);
        let resolved: Vec<_> = ids.iter().map(|&id| seen(&a, id)).collect();
        let kept = seen(&a, unresolved);
        assert_eq!(kept.0, At::Fallback(f.pdf));
        let epochs = [epoch(&a, f.bystander), epoch(&b, f.bystander)];
        a.enable_canvas_history();
        a.canvas_undo_boundary();
        delete(&mut a);
        place(&f, &mut b, unseen, Place::Pdf(f.pages[0]));
        let attached_unseen = seen(&b, unseen);
        sync(&mut a, &mut b);
        for doc in [&a, &b, &load(&a)] {
            for &id in &ids {
                assert!(places(doc, id).is_empty(), "by_layer={by_layer}");
            }
            // An erased cut source stays as immutable backing under its interval records.
            assert_eq!(records(doc, &ids[..2]), [0, 0]);
            same(seen(doc, unresolved), kept);
            same(seen(doc, unseen), (At::Fallback(f.pdf), line_bounds(120.)));
            assert_eq!(backings(doc, unresolved), 1);
            assert_eq!(backings(doc, unseen), 1);
        }
        assert_eq!([epoch(&a, f.bystander), epoch(&b, f.bystander)], epochs);
        assert_eq!(a.replay_canvas_history(false), HistoryResult::Applied);
        sync(&mut a, &mut b);
        for doc in [&a, &b, &load(&a)] {
            for (&id, &resolved) in ids.iter().zip(&resolved) {
                same(seen(doc, id), resolved);
            }
            assert_eq!(records(doc, &ids), [1, 1, 1, 0]);
            same(seen(doc, unresolved), kept);
            same(seen(doc, unseen), attached_unseen);
        }
    }
}

fn line_bounds(y: f32) -> [f32; 4] {
    [18., y - 2., 204., 4.]
}

#[test]
fn repeated_conversion_and_resize_keep_position_and_radius() {
    for birth in [Born::Free, Born::Page] {
        let mut f = fix();
        let id = born(&mut f, birth, 40.3);
        let authored = seen(&f.doc, id).1;
        let mut doc = load(&f.doc);
        let text = f.text[1];
        let mut drift = 0f32;
        for cycle in 0..64 {
            place(&f, &mut doc, id, Place::Pdf(f.pages[cycle % 2]));
            let placed = seen(&doc, id).1;
            // Resizing scales the whole footprint, radius included, then restores it.
            let block = ElementHandle::Block(f.pdf);
            let rect = doc.bounds(&block).unwrap();
            doc.set_rect(&block, [rect[0], rect[1], rect[2] * 3., rect[3] * 3.])
                .unwrap();
            let grown = seen(&doc, id).1;
            near(
                [0., 0., grown[2] / 3., grown[3] / 3.],
                [0., 0., placed[2], placed[3]],
                0.01,
            );
            doc.set_rect(&block, rect).unwrap();
            near(seen(&doc, id).1, placed, 0.01);
            let free = handle(&doc, seen(&doc, id).0, id);
            doc.unanchor(&free).unwrap();
            place(&f, &mut doc, id, Place::Text(text));
            let now = seen(&doc, id).1;
            drift = now
                .iter()
                .zip(authored)
                .fold(drift, |m, (a, b)| m.max((a - b).abs()));
        }
        println!("{birth:?}: max bounds drift after 64 cycles = {drift}");
        assert!(drift < 0.01, "{birth:?}: {drift}");
        assert_eq!(backings(&doc, id), 1);
        near(seen(&load(&doc), id).1, authored, 0.01);
    }
}

#[derive(Clone, Copy, Debug)]
enum Shown {
    Routed,
    CutTail,
    Alias,
    Pdf,
    PdfCutTail,
    Text,
}

#[derive(Clone, Copy, Debug)]
enum Edit {
    Recolor,
    Delete,
    Cut,
}

#[test]
fn peer_lock_on_the_display_layer_or_element_blocks_history_until_released() {
    for shown in [
        Shown::Routed,
        Shown::CutTail,
        Shown::Alias,
        Shown::Pdf,
        Shown::PdfCutTail,
        Shown::Text,
    ] {
        for edit in [Edit::Recolor, Edit::Delete, Edit::Cut] {
            let case = format!("{shown:?} {edit:?}");
            let mut f = fix();
            let mut id = born(&mut f, Born::Free, 40.);
            match shown {
                Shown::CutTail | Shown::PdfCutTail => {
                    f.doc.cut_strokes(f.owner, &[([60., 40.], 3.)]);
                    id = f.doc.stroke_id(f.owner, 1).unwrap();
                }
                Shown::Alias => {
                    let mut other = load(&f.doc);
                    f.doc.cut_strokes(f.owner, &[([60., 40.], 3.)]);
                    other.cut_strokes(f.owner, &[([64., 40.], 3.)]);
                    sync(&mut f.doc, &mut other);
                    id = f.doc.stroke_id(f.owner, 1).unwrap();
                }
                _ => {}
            }
            // Not reloaded: see reloaded_history_checks_nested_paths.
            let mut doc = std::mem::replace(&mut f.doc, Document::new());
            let (display, to) = match shown {
                Shown::Routed | Shown::CutTail | Shown::Alias => (f.side, Place::Route(f.side)),
                Shown::Pdf | Shown::PdfCutTail => (f.frames, Place::Pdf(f.pages[0])),
                Shown::Text => (f.frames, Place::Text(f.text[1])),
            };
            place(&f, &mut doc, id, to);
            let mut peer = load(&doc);
            let before = seen(&doc, id);
            doc.enable_canvas_history();
            // Fixture text edits already started history.
            doc.canvas_undo_boundary();
            let at = before.0;
            let circle = [([170., before.1[1] + before.1[3] / 2.], 4.)];
            match (edit, handle(&doc, at, id)) {
                (Edit::Recolor, ElementHandle::Stroke { layer, index }) => {
                    assert_eq!(doc.recolor_strokes(layer, &[index], 9), 1, "{case}");
                }
                (Edit::Recolor, ElementHandle::Ink { page, id }) => {
                    doc.recolor_ink(page, id, 9)
                }
                (Edit::Delete, ink) => doc.remove(&ink),
                (Edit::Cut, ElementHandle::Stroke { layer, .. }) => {
                    doc.cut_strokes(layer, &circle)
                }
                (Edit::Cut, ElementHandle::Ink { page, id }) => {
                    doc.cut_registered_ink(page, id, &circle);
                }
                _ => unreachable!(),
            }
            let after = visible_ids(&doc, f.bystander);
            match edit {
                Edit::Delete => assert!(!after.contains(&id), "{case}"),
                Edit::Cut => assert!(
                    after.len() > visible_ids(&peer, f.bystander).len(),
                    "{case}"
                ),
                Edit::Recolor => {}
            }
            sync(&mut doc, &mut peer);

            for redo in [false, true] {
                // The peer can only lock an element it still sees.
                let element = places(&peer, id).first().map(|&at| handle(&peer, at, id));
                let locks = std::iter::once(None).chain(element.as_ref().map(Some));
                for element in locks {
                    let lock = |peer: &mut Document, on| match element {
                        Some(element) => assert!(peer.set_locked(element, on), "{case}"),
                        None => assert!(peer.set_layer_locked(display, on)),
                    };
                    lock(&mut peer, true);
                    sync(&mut doc, &mut peer);
                    let state = doc.encode();
                    let result = doc.replay_canvas_history(redo);
                    assert!(
                        matches!(result, HistoryResult::Locked(_)),
                        "{case} redo={redo} element={}: {result:?}",
                        element.is_some()
                    );
                    assert_eq!(doc.encode(), state, "{case}");
                    lock(&mut peer, false);
                    sync(&mut doc, &mut peer);
                }
                // Whether an owner lock also blocks restoring deleted ink is undecided.
                let owner_locked = !matches!(edit, Edit::Delete);
                assert!(peer.set_layer_locked(f.owner, owner_locked));
                sync(&mut doc, &mut peer);
                assert_eq!(
                    doc.replay_canvas_history(redo),
                    HistoryResult::Applied,
                    "{case} redo={redo}"
                );
                assert!(peer.set_layer_locked(f.owner, false));
                sync(&mut doc, &mut peer);
                agree(&f, [&doc, &peer]);
                if !redo {
                    same(seen(&doc, id), before);
                } else {
                    assert_eq!(visible_ids(&doc, f.bystander), after, "{case}");
                }
            }
        }
    }
}

#[test]
fn reloaded_history_still_respects_the_display_layer_lock() {
    let mut f = fix();
    let id = born(&mut f, Born::Free, 40.);
    let mut doc = load(&f.doc);
    place(&f, &mut doc, id, Place::Route(f.side));
    let mut peer = load(&doc);
    doc.enable_canvas_history();
    let ElementHandle::Stroke { layer, index } = handle(&doc, seen(&doc, id).0, id) else {
        panic!("expected a free stroke");
    };
    assert_eq!(doc.recolor_strokes(layer, &[index], 9), 1);
    assert!(peer.set_layer_locked(f.side, true));
    sync(&mut doc, &mut peer);
    assert!(matches!(
        doc.replay_canvas_history(false),
        HistoryResult::Locked(_)
    ));
}

#[test]
fn a_layer_deleted_and_restored_elsewhere_keeps_its_attached_ink() {
    let Fix {
        mut doc,
        frames,
        text,
        ..
    } = fix();
    doc.add_stroke(frames, &line(20.));
    let ink = doc
        .anchor(
            &ElementHandle::Stroke {
                layer: frames,
                index: 0,
            },
            text[0],
            0,
            [0., 0.],
            false,
        )
        .unwrap();
    let mut peer = Document::load(&doc.encode()).unwrap();
    peer.enable_canvas_history();
    peer.remove_layer(frames);
    assert_eq!(peer.bounds(&ink), None);
    peer.canvas_undo(false);
    assert!(peer.bounds(&ink).is_some());
    // In one update, so the layer's stroke list is freed and replaced in a single step.
    doc.apply_remote(&peer.update_since(&doc.state_vector()))
        .unwrap();
    assert_eq!(doc.bounds(&ink), peer.bounds(&ink));
}
