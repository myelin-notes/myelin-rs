//! Findings of the contract review. Two tests hold today and guard the rule beside a failing one.

#[allow(dead_code)]
#[path = "contract_reader.rs"]
mod raw;

use myelin_core::{
    block::*,
    doc::{Document, ElementHandle, PaintRun},
    node::Kind,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use yrs::{Any, ArrayPrelim, In, Map, MapPrelim, ReadTxn, StateVector, TextPrelim, Transact};

const LAYER: u128 = 0xa000;
const UPPER: u128 = 0xb000;

fn b(v: impl AsRef<[u8]>) -> In {
    Any::Buffer(v.as_ref().into()).into()
}
fn t(v: &str) -> In {
    Any::from(v).into()
}
fn n(v: f64) -> In {
    Any::from(v).into()
}
fn m<const N: usize>(v: [(&str, In); N]) -> In {
    MapPrelim::from_iter(v).into()
}
fn list(v: impl IntoIterator<Item = In>) -> In {
    ArrayPrelim::from_iter(v).into()
}
fn keyed(v: impl IntoIterator<Item = (u128, In)>) -> In {
    MapPrelim::from_iter(v.into_iter().map(|(k, v)| (raw::id_text(k), v))).into()
}
fn ids(v: &[u128]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_be_bytes()).collect()
}
fn longs(v: &[u64]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn floats(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn mark(id: u128) -> In {
    b([&[1][..], &ids(&[id, id + 1])].concat())
}
fn token(id: u128) -> In {
    b(ids(&[id + 1]))
}
fn u(id: Id) -> u128 {
    u128::from_be_bytes(*id.as_bytes())
}
fn id(v: u128) -> Id {
    raw::id_text(v).parse().unwrap()
}

/// A line of 100 units at `y`: 51 samples.
fn line(y: f32, colour: u32) -> Vec<u8> {
    let word = |v: f32| (v * 16.) as i32 as u32 & 0x3f_ffff;
    let at = |x: f32, on: u32| [word(x) | 32 << 22, word(y) | colour << 22 | on << 30];
    let words = [at(0., 0), at(100., 1)];
    words
        .iter()
        .flatten()
        .flat_map(|w| w.to_le_bytes())
        .collect()
}
fn stored(id: u128, body: &[u8]) -> In {
    b([&ids(&[id]), body].concat())
}
fn cut(source: u128, body: &[u8], gap: [u64; 2], piece: u128, more: &[(&str, f64)]) -> In {
    let digest: String = Sha256::digest(body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut fields = HashMap::from([
        (
            "source".to_owned(),
            Any::from(format!("{}/{digest}", raw::id_text(source))),
        ),
        ("gaps".to_owned(), Any::Buffer(longs(&gap).into())),
        (
            "starts".to_owned(),
            Any::Buffer([longs(&gap[1..]), ids(&[piece])].concat().into()),
        ),
    ]);
    fields.extend(more.iter().map(|(k, v)| (k.to_string(), Any::from(*v))));
    In::Any(Any::from(fields))
}
fn block(kind: &str, fields: Vec<(&str, In)>) -> In {
    let mut f: BTreeMap<String, In> =
        ["x", "y", "w", "h"].map(|k| (k.to_owned(), n(100.))).into();
    f.insert("kind".into(), t(kind));
    f.extend(fields.into_iter().map(|(k, v)| (k.to_owned(), v)));
    MapPrelim::from_iter(f).into()
}
fn flag(label: &str) -> In {
    block("flag", vec![("flagTypeId", t("todo")), ("label", t(label))])
}
fn page(nodes: Vec<(u128, In)>) -> In {
    let order = list(nodes.iter().map(|n| mark(n.0)));
    let fields = vec![
        ("page_h", n(400.)),
        ("nodes", keyed(nodes)),
        ("nodeOrder", order),
    ];
    block("page", fields)
}

type Bucket<'a> = (Vec<In>, Vec<(u128, In)>, Vec<(&'a str, In)>);

/// Two layers and their buckets, with `colors` as the custom palette.
fn write(lower: Bucket, upper: Bucket, colors: Vec<(&str, In)>) -> Vec<u8> {
    let doc = yrs::Doc::new();
    let [layers, buckets, _] =
        ["layers", "buckets", "destinations"].map(|r| doc.get_or_insert_map(r));
    let order = doc.get_or_insert_array("layerOrder");
    let mut txn = doc.transact_mut();
    for (id, (strokes, blocks, extra)) in [(LAYER, lower), (UPPER, upper)] {
        layers.insert(&mut txn, raw::id_text(id), m([("placement", token(id))]));
        yrs::Array::push_back(&order, &mut txn, mark(id));
        let maps = [
            "placements",
            "strokeOffsets",
            "strokeColors",
            "strokeGeometry",
            "strokeWidths",
            "strokeCuts",
            "inkPlacement",
        ];
        let mut f: BTreeMap<String, In> = maps.map(|k| (k.to_owned(), m([]))).into();
        f.insert("strokes".into(), list(strokes));
        f.insert("blocks".into(), keyed(blocks));
        f.extend(extra.into_iter().map(|(k, v)| (k.to_owned(), v)));
        buckets.insert(&mut txn, raw::id_text(id), MapPrelim::from_iter(f));
    }
    let colors: In = MapPrelim::from_iter(colors).into();
    layers.insert(
        &mut txn,
        "_metadata",
        m([("style", m([])), ("colors", colors)]),
    );
    let update = txn.encode_state_as_update_v1(&StateVector::default());
    [&b"MYELIN\x01\x01"[..], &update].concat()
}

/// What one snapshot shows over many loads; one entry when loading is deterministic.
fn readings<T: Ord>(bytes: &[u8], read: impl Fn(&Document) -> T) -> BTreeSet<T> {
    (0..40)
        .map(|_| read(&Document::load(bytes).unwrap()))
        .collect()
}

/// Every element by layer in paint order, a stroke or attached ink with its first point and colour.
fn shown(d: &Document) -> Vec<(u128, String)> {
    let mut out = Vec::new();
    for l in d.layers() {
        for run in l.paint_order() {
            match run {
                PaintRun::Strokes(r) => out.extend(r.map(|i| {
                    let s = d.display_stroke(l.id, i).unwrap().samples().next().unwrap();
                    let id = d.stroke_id(l.id, i).map_or(0, u);
                    (u(l.id), format!("{id:x} {:?} {}", s.point, s.color))
                })),
                PaintRun::Block(id) => {
                    let label = match &d.find_block(id).unwrap().1.kind {
                        BlockKind::Flag { label, .. } => label.clone(),
                        _ => String::new(),
                    };
                    out.push((u(l.id), format!("{:x} {label}", u(id))));
                }
                PaintRun::Ink(page, ids) => out.extend(ids.iter().map(|&id| {
                    let points = d.ink(page, id).map(|i| i.points.clone());
                    (u(l.id), format!("{:x} in {:x} {points:?}", u(id), u(page)))
                })),
            }
        }
    }
    out
}

#[test]
fn a_string_in_place_of_a_figures_media_is_no_reference() {
    let digest = "07".repeat(32);
    let src = format!("blob:{digest}");
    let figure = m([
        ("kind", t("figure")),
        ("placement", token(1)),
        ("src", t(&src)),
    ]);
    let bytes = write(
        (vec![], vec![(0x20, page(vec![(1, figure)]))], vec![]),
        Default::default(),
        vec![],
    );
    let d = Document::load(&bytes).unwrap();
    let Kind::Figure { src: read, .. } = &d.nodes(id(0x20))[0].kind else {
        unreachable!()
    };
    assert_ne!(
        read, &src,
        "shown as the stored picture, which cleanup may delete"
    );
}

#[test]
fn only_a_canonical_decimal_key_names_a_custom_colour() {
    let bytes = write(
        Default::default(),
        Default::default(),
        vec![
            ("9", b([1; 4])),
            ("+9", b([2; 4])),
            ("009", b([3; 4])),
            ("010", b([4; 4])),
        ],
    );
    let read = readings(&bytes, Document::colors);
    assert_eq!(read, [vec![(9, [1; 4])]].into());
}

#[test]
fn two_cuts_that_name_one_piece_give_it_the_same_look_on_every_load() {
    let body = line(0., 1);
    let cuts = keyed([
        (90, cut(1, &body, [10, 20], 5, &[("color", 6.)])),
        (91, cut(1, &body, [10, 20], 5, &[("color", 7.)])),
    ]);
    // Written apart, so both records survive with the same boundary.
    let bytes = write(
        (vec![stored(1, &body)], vec![], vec![("strokeCuts", cuts)]),
        Default::default(),
        vec![],
    );
    let read = readings(&bytes, shown);
    assert_eq!(read.len(), 1, "{read:#?}");
}

#[test]
fn a_uuid_in_two_buckets_reads_the_same_on_every_load() {
    let same = |y, label: &str, extra| {
        let blocks = vec![(0x20, flag(label)), (0x30, flag(label))];
        (
            vec![stored(1, &line(y, 1)), stored(2, &line(y, 2))],
            blocks,
            extra,
        )
    };
    let route = |owner| b(ids(&[owner, owner, LAYER]));
    let bytes = write(
        same(0., "lower", vec![]),
        same(
            50.,
            "upper",
            vec![("inkPlacement", keyed([(1, route(UPPER))]))],
        ),
        vec![],
    );
    let read = readings(&bytes, shown);
    assert_eq!(read.len(), 1, "{read:#?}");
}

#[test]
fn attached_ink_with_one_uuid_in_two_buckets_reads_the_same_on_every_load() {
    let place = |owner| {
        let head = [
            &[2, 1, 0, 0][..],
            &ids(&[0x20, owner]),
            &floats(&[5., 6., 7., 8., 0.]),
        ];
        let tail = [&[0; 4][..], &ids(&[7]), &[0, 0]];
        keyed([(1, b([head.concat(), tail.concat()].concat()))])
    };
    let node = m([
        ("kind", t("p")),
        ("placement", token(7)),
        ("text", TextPrelim::new("x").into()),
    ]);
    let bytes = write(
        (
            vec![stored(1, &line(0., 1))],
            vec![(0x20, page(vec![(7, node)]))],
            vec![("inkPlacement", place(LAYER))],
        ),
        (
            vec![stored(1, &line(50., 2))],
            vec![],
            vec![("inkPlacement", place(UPPER))],
        ),
        vec![],
    );
    let read = readings(&bytes, shown);
    assert_eq!(read.len(), 1, "{read:#?}");
}

#[test]
fn a_piece_uuid_that_exists_elsewhere_voids_the_cut_also_on_a_pdf() {
    let body = line(0., 1);
    let media = Any::Buffer([&b"MYELIN-MEDIA\x01"[..], &[7; 32]].concat().into());
    let sheet = Any::Buffer([ids(&[0x51]), floats(&[100., 100.])].concat().into());
    let source = Any::from(vec![media, sheet]);
    let pdf = || {
        (
            0x30,
            block("pdf", vec![("pdfSource", In::Any(source.clone()))]),
        )
    };
    let strokes = || vec![stored(1, &body), stored(5, &line(50., 2))];
    let cuts = || keyed([(90, cut(1, &body, [10, 20], 5, &[]))]);
    let on_pdf = [
        &[3, 1, 0, 0][..],
        &ids(&[0x30, 0x51, LAYER]),
        &floats(&[0., 0., 1., 0., 0., 1.]),
    ]
    .concat();
    let first = |extra: Vec<(&'static str, In)>| {
        let bytes = write((strokes(), vec![pdf()], extra), Default::default(), vec![]);
        let d = Document::load(&bytes).unwrap();
        let l = &d.layers()[0];
        let free = l
            .stroke_index(id(1))
            .map(|i| d.display_stroke(l.id, i).unwrap());
        let free = free.map(|g| g.samples().last().unwrap().point[0]);
        let hung = d.pdf_ink().into_iter().find(|i| u(i.id) == 1);
        free.or_else(|| {
            let last = *hung?.points.last()?;
            Some(myelin_core::stroke::unpack(last).0[0])
        })
    };
    assert_eq!(first(vec![("strokeCuts", cuts())]), Some(100.));
    let register = keyed([(1, b(&on_pdf)), (5, b(&on_pdf))]);
    // The page starts at the block, 100 units in.
    let whole = first(vec![("strokeCuts", cuts()), ("inkPlacement", register)]);
    assert_eq!(whole, Some(200.));
}

#[test]
fn a_cut_under_a_key_that_is_no_uuid_is_ignored() {
    let body = line(0., 1);
    let count = |key: String| {
        let entry = cut(1, &body, [10, 20], 5, &[]);
        let cuts = MapPrelim::from_iter([(key, entry)]).into();
        let lower = (vec![stored(1, &body)], vec![], vec![("strokeCuts", cuts)]);
        let bytes = write(lower, Default::default(), vec![]);
        let read = raw::read(&bytes).unwrap().layers[0].items.len();
        assert_eq!(read, shown(&Document::load(&bytes).unwrap()).len());
        read
    };
    assert_eq!(count(raw::id_text(90)), 2);
    for key in [
        "later".to_owned(),
        raw::id_text(90).to_uppercase(),
        raw::id_text(0),
    ] {
        assert_eq!(count(key), 1);
    }
}

/// A stroke on a PDF page, cut in two, with `value` in the register of the second piece.
fn halved_on_pdf(value: Option<In>) -> Vec<(u128, String)> {
    let body = line(0., 1);
    let media = Any::Buffer([&b"MYELIN-MEDIA\x01"[..], &[7; 32]].concat().into());
    let sheet = Any::Buffer([ids(&[0x51]), floats(&[100., 100.])].concat().into());
    let source = Any::from(vec![media, sheet]);
    let on_pdf = [
        &[3, 1, 0, 0][..],
        &ids(&[0x30, 0x51, LAYER]),
        &floats(&[0., 0., 1., 0., 0., 1.]),
    ]
    .concat();
    let register = [(1, b(&on_pdf))].into_iter().chain(value.map(|v| (5, v)));
    let extra = vec![
        ("strokeCuts", keyed([(90, cut(1, &body, [10, 20], 5, &[]))])),
        ("inkPlacement", keyed(register)),
    ];
    let pdf = (0x30, block("pdf", vec![("pdfSource", In::Any(source))]));
    let bytes = write(
        (vec![stored(1, &body)], vec![pdf], extra),
        Default::default(),
        vec![],
    );
    shown(&Document::load(&bytes).unwrap())
}

#[test]
fn a_malformed_placement_of_a_piece_reads_as_absent() {
    let whole = halved_on_pdf(None);
    assert_eq!(whole.iter().filter(|s| s.1.contains(" in 30")).count(), 2);
    for value in [b([7; 21]), n(1.), b([&[9, 9, 9][..], &[0; 80]].concat())] {
        assert_eq!(halved_on_pdf(Some(value)), whole);
    }
}

#[test]
fn a_route_that_names_another_owner_reads_as_absent() {
    let foreign = b(ids(&[UPPER, UPPER, UPPER]));
    assert_eq!(halved_on_pdf(Some(foreign)), halved_on_pdf(None));
}

#[test]
fn a_piece_with_a_malformed_route_follows_its_parent_to_another_layer() {
    let body = line(0., 1);
    let show = |value: Option<In>| {
        let route = b(ids(&[LAYER, LAYER, UPPER]));
        let register = [(1, route)].into_iter().chain(value.map(|v| (5, v)));
        let extra = vec![
            ("strokeCuts", keyed([(90, cut(1, &body, [10, 20], 5, &[]))])),
            ("inkPlacement", keyed(register)),
        ];
        let bytes = write(
            (vec![stored(1, &body)], vec![], extra),
            Default::default(),
            vec![],
        );
        shown(&Document::load(&bytes).unwrap())
    };
    let whole = show(None);
    assert!(whole.len() == 2 && whole.iter().all(|s| s.0 == UPPER));
    assert_eq!(show(Some(b([7; 21]))), whole);
    assert_eq!(show(Some(b(ids(&[UPPER, UPPER, LAYER])))), whole);
}

#[test]
fn a_block_colour_past_every_number_is_invalid() {
    let blocks = vec![(
        0x20,
        block("latex", vec![("src", t("x")), ("color", n(1e300))]),
    )];
    let bytes = write((vec![], blocks, vec![]), Default::default(), vec![]);
    let d = Document::load(&bytes).unwrap();
    let BlockKind::Latex { color, .. } = d.find_block(id(0x20)).unwrap().1.kind else {
        unreachable!()
    };
    assert_eq!(color, 0);
}

/// `raw` changes the document behind its back; what a peer then sees at once and after reopening.
fn at_once_and_reopened(
    bytes: &[u8],
    raw: impl FnOnce(&mut yrs::TransactionMut, &yrs::MapRef),
) -> [Vec<(u128, String)>; 2] {
    let mut d = Document::load(bytes).unwrap();
    let peer = raw::open(bytes).unwrap();
    let before = peer.transact().state_vector();
    {
        let mut txn = peer.transact_mut();
        let buckets = txn.get_map("buckets").unwrap();
        let Some(yrs::Out::YMap(bucket)) = buckets.get(&txn, &raw::id_text(LAYER)) else {
            unreachable!()
        };
        raw(&mut txn, &bucket);
    }
    let update = peer.transact().encode_state_as_update_v1(&before);
    d.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    let reopened = Document::load(&d.encode()).unwrap();
    [&d, &reopened].map(shown)
}

#[test]
fn ink_leaves_its_frame_at_once_when_the_placement_map_goes() {
    let media = Any::Buffer([&b"MYELIN-MEDIA\x01"[..], &[7; 32]].concat().into());
    let sheet = Any::Buffer([ids(&[0x51]), floats(&[100., 100.])].concat().into());
    let pdf = block(
        "pdf",
        vec![("pdfSource", In::Any(Any::from(vec![media, sheet])))],
    );
    let on_pdf = [
        &[3, 1, 0, 0][..],
        &ids(&[0x30, 0x51, LAYER]),
        &floats(&[0., 0., 1., 0., 0., 1.]),
    ]
    .concat();
    let extra = vec![("inkPlacement", keyed([(1, b(&on_pdf))]))];
    let bytes = write(
        (vec![stored(1, &line(0., 1))], vec![(0x30, pdf)], extra),
        Default::default(),
        vec![],
    );
    let [live, reopened] = at_once_and_reopened(&bytes, |txn, bucket| {
        bucket.remove(txn, "inkPlacement");
    });
    assert_eq!(live, reopened);
}

#[test]
fn a_piece_follows_its_parent_at_once_when_its_route_turns_unreadable() {
    let media = Any::Buffer([&b"MYELIN-MEDIA\x01"[..], &[7; 32]].concat().into());
    let sheet = Any::Buffer([ids(&[0x51]), floats(&[100., 100.])].concat().into());
    let source = Any::from(vec![media, sheet]);
    let pdf = block("pdf", vec![("pdfSource", In::Any(source))]);
    let on_pdf = [
        &[3, 1, 0, 0][..],
        &ids(&[0x30, 0x51, LAYER]),
        &floats(&[0., 0., 1., 0., 0., 1.]),
    ]
    .concat();
    let body = line(0., 1);
    let route = b(ids(&[LAYER, LAYER, LAYER]));
    let extra = vec![
        ("strokeCuts", keyed([(90, cut(1, &body, [10, 20], 5, &[]))])),
        ("inkPlacement", keyed([(1, b(&on_pdf)), (5, route)])),
    ];
    let bytes = write(
        (vec![stored(1, &body)], vec![(0x30, pdf)], extra),
        Default::default(),
        vec![],
    );
    let [live, reopened] = at_once_and_reopened(&bytes, |txn, bucket| {
        let Some(yrs::Out::YMap(register)) = bucket.get(txn, "inkPlacement") else {
            unreachable!()
        };
        register.insert(txn, raw::id_text(5), b([7; 21]));
    });
    assert_eq!(live, reopened);
    assert_eq!(live.iter().filter(|s| s.1.contains(" in 30")).count(), 2);
}

#[test]
fn a_position_with_an_impossible_client_id_does_not_stop_the_reader() {
    // A yrs client id has 53 bits; this varint holds 54.
    let position = [&[0][..], &[0xff; 7], &[0x1f], &[0, 0]].concat();
    let place = [
        &[2, 1, 0, 0][..],
        &ids(&[0x20, LAYER]),
        &floats(&[5., 6., 7., 8., 0.]),
        &[0; 4],
        &ids(&[7]),
        &(position.len() as u16).to_le_bytes(),
        &position,
    ]
    .concat();
    let extra = vec![("inkPlacement", keyed([(1, b(&place))]))];
    let strokes = vec![stored(1, &line(0., 1))];
    let bytes = write(
        (strokes, vec![(0x20, page(vec![]))], extra),
        Default::default(),
        vec![],
    );
    assert_eq!(shown(&Document::load(&bytes).unwrap()).len(), 2);
}

#[test]
fn a_block_on_a_pdf_that_hangs_in_a_page_moves_with_the_page() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let page = d
        .add_block(layer, [0., 0., 600., 800.], BlockKind::Page(Page::custom()))
        .unwrap();
    let blob = d.blobs.insert(b"pdf".as_slice().into());
    let kind = BlockKind::Pdf {
        blob,
        pages: vec![[100., 100.]],
    };
    let pdf = d.add_block(layer, [50., 50., 100., 100.], kind).unwrap();
    let kind = BlockKind::Flag {
        type_id: "todo".into(),
        label: "x".into(),
    };
    let note = d.add_block(layer, [60., 60., 10., 10.], kind).unwrap();
    let sheet = d.pdf_pages(pdf).unwrap()[0].id;
    d.anchor(&ElementHandle::Block(pdf), page, 0, [0.; 2], false)
        .unwrap();
    assert!(d.anchor_block_to_pdf(note, pdf, sheet));
    d.set_rect(&ElementHandle::Block(page), [1000., 0., 600., 800.])
        .unwrap();
    let at = |d: &Document, id| d.bounds(&ElementHandle::Block(id)).unwrap()[..2].to_vec();
    let reopened = Document::load(&d.encode()).unwrap();
    let shown = [&d, &reopened].map(|d| [at(d, pdf), at(d, note)]);
    assert_eq!(
        shown,
        [[[1050., 50.], [1060., 60.]]; 2],
        "at once, then reopened"
    );
}

/// Applies what a peer does to one bucket, then checks `d` against its own reopening.
fn peer(
    d: &mut Document,
    layer: u128,
    raw: impl FnOnce(&mut yrs::TransactionMut, &yrs::MapRef),
) {
    let other = raw::open(&d.encode()).unwrap();
    let before = other.transact().state_vector();
    {
        let mut txn = other.transact_mut();
        let buckets = txn.get_map("buckets").unwrap();
        let Some(yrs::Out::YMap(bucket)) = buckets.get(&txn, &raw::id_text(layer)) else {
            unreachable!()
        };
        raw(&mut txn, &bucket);
    }
    let update = other.transact().encode_state_as_update_v1(&before);
    d.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
}

fn settled(d: &Document) -> Vec<(u128, String)> {
    let live = shown(d);
    assert_eq!(live, shown(&Document::load(&d.encode()).unwrap()), "reload");
    live
}

fn array(txn: &yrs::TransactionMut, bucket: &yrs::MapRef) -> yrs::ArrayRef {
    let Some(yrs::Out::YArray(a)) = bucket.get(txn, "strokes") else {
        unreachable!()
    };
    a
}

fn blocks(txn: &yrs::TransactionMut, bucket: &yrs::MapRef) -> yrs::MapRef {
    let Some(yrs::Out::YMap(m)) = bucket.get(txn, "blocks") else {
        unreachable!()
    };
    m
}

#[test]
fn a_repeated_uuid_passes_to_the_next_bucket_as_records_come_and_go() {
    let upper = (
        vec![stored(1, &line(50., 2))],
        vec![(0x20, flag("upper"))],
        vec![],
    );
    let lower = (vec![stored(9, &line(9., 1))], vec![], vec![]);
    let bytes = write(lower, upper, vec![]);
    let mut d = Document::load(&bytes).unwrap();
    let count = |d: &Document| {
        let all = settled(d);
        let of = |layer| {
            all.iter()
                .filter(|s| s.0 == layer)
                .map(|s| s.1.clone())
                .collect::<Vec<_>>()
        };
        (of(LAYER), of(UPPER))
    };
    let before = count(&d);
    assert_eq!(before.1.len(), 2);

    // The holder arrives later.
    peer(&mut d, LAYER, |txn, bucket| {
        yrs::Array::push_back(&array(txn, bucket), txn, stored(1, &line(0., 1)));
        blocks(txn, bucket).insert(txn, raw::id_text(0x20), flag("lower"));
    });
    let both = count(&d);
    assert!(both.1.is_empty(), "{both:?}");
    assert_eq!(both.0.len(), 3);

    // A local deletion of the holder shows the next one.
    let lower = d.layers()[0].id;
    let index = d.layers()[0].stroke_index(id(1)).unwrap();
    d.remove_stroke(lower, index);
    assert_eq!(count(&d).1.len(), 1);
    d.remove_block(id(0x20));
    assert_eq!(count(&d).1, before.1);
    assert_eq!(count(&d).0, before.0);

    // And so does a peer's.
    peer(&mut d, LAYER, |txn, bucket| {
        yrs::Array::push_back(&array(txn, bucket), txn, stored(1, &line(0., 1)));
    });
    assert_eq!(count(&d).1.len(), 1);
    peer(&mut d, LAYER, |txn, bucket| {
        let a = array(txn, bucket);
        let last = yrs::Array::len(&a, txn) - 1;
        yrs::Array::remove(&a, txn, last);
    });
    assert_eq!(count(&d).1, before.1);
}

#[test]
fn attached_ink_passes_to_the_next_bucket_when_the_holder_goes() {
    let media = Any::Buffer([&b"MYELIN-MEDIA\x01"[..], &[7; 32]].concat().into());
    let sheet = Any::Buffer([ids(&[0x51]), floats(&[100., 100.])].concat().into());
    let source = Any::from(vec![media, sheet]);
    let on_pdf = |owner| {
        let bytes = [
            &[3, 1, 0, 0][..],
            &ids(&[0x30, 0x51, owner]),
            &floats(&[0., 0., 1., 0., 0., 1.]),
        ]
        .concat();
        vec![("inkPlacement", keyed([(1, b(bytes))]))]
    };
    let pdf = (0x30, block("pdf", vec![("pdfSource", In::Any(source))]));
    let bytes = write(
        (vec![stored(1, &line(0., 1))], vec![pdf], on_pdf(LAYER)),
        (vec![stored(1, &line(50., 2))], vec![], on_pdf(UPPER)),
        vec![],
    );
    let mut d = Document::load(&bytes).unwrap();
    let hung = |d: &Document| {
        settled(d);
        d.pdf_ink().iter().map(|i| i.points[0]).collect::<Vec<_>>()
    };
    let lower = hung(&d);
    assert_eq!(lower.len(), 1);
    peer(&mut d, LAYER, |txn, bucket| {
        let a = array(txn, bucket);
        yrs::Array::remove(&a, txn, 0);
    });
    let upper = hung(&d);
    assert_eq!(upper.len(), 1);
    assert_ne!(upper, lower);
}

#[test]
fn a_stroke_and_a_block_with_one_uuid_keep_their_own_locks_and_routes() {
    let lower = (
        vec![stored(1, &line(0., 1))],
        vec![(1, flag("block"))],
        vec![],
    );
    let bytes = write(lower, Default::default(), vec![]);
    let mut d = Document::load(&bytes).unwrap();
    let [low, up] = [0, 1].map(|i| d.layers()[i].id);
    let block = ElementHandle::Block(id(1));
    let stroke = |d: &Document, layer| ElementHandle::Stroke {
        layer,
        index: d
            .layers()
            .iter()
            .find(|l| l.id == layer)
            .unwrap()
            .stroke_index(id(1))
            .unwrap(),
    };
    let s = stroke(&d, low);
    d.set_locked(&s, true);
    assert!(d.is_locked(&s) && !d.is_locked(&block));
    d.set_locked(&s, false);
    d.set_locked(&block, true);
    assert!(!d.is_locked(&s) && d.is_locked(&block));
    d.set_locked(&block, false);

    assert!(d.move_to_layer(&block, up));
    let s = stroke(&d, low);
    assert!(d.move_to_layer(&s, up));
    assert_eq!(settled(&d).iter().filter(|s| s.0 == u(up)).count(), 2);
    let s = stroke(&d, up);
    assert!(d.move_to_layer(&s, low));
    assert_eq!(settled(&d).iter().filter(|s| s.0 == u(up)).count(), 1);
}

#[test]
fn a_marker_shared_by_a_stroke_and_a_block_places_the_block() {
    let strokes = vec![
        mark(0x20),
        stored(2, &line(0., 1)),
        stored(0x20, &line(9., 1)),
        stored(3, &line(0., 1)),
    ];
    let placed = vec![("placements", keyed([(0x20, token(0x20))]))];
    let lower = (strokes, vec![(0x20, flag("block"))], placed);
    let bytes = write(lower, Default::default(), vec![]);
    let core: Vec<_> = shown(&Document::load(&bytes).unwrap())
        .into_iter()
        .map(|(_, s)| s.split(' ').next().unwrap().to_owned())
        .collect();
    assert_eq!(core, ["20", "2", "20", "3"]);
    let read: Vec<_> = raw::read(&bytes).unwrap().layers[0]
        .items
        .iter()
        .map(|i| match i {
            raw::Item::Block(b) => format!("block {:x}", b.id),
            raw::Item::Stroke(s) => format!("{:x}", s.id),
            raw::Item::Attached(id) => format!("{id:x}"),
        })
        .collect();
    assert_eq!(read, ["block 20", "2", "20", "3"]);
}
