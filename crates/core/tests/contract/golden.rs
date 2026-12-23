//! Golden files of docs/canvas-schema.md in `tests/fixtures/canvas-v1`: `.myelin` documents,
//! `.delta` updates and the `.txt` reading of each, which a person checked.
//! `GOLDEN=write` rewrites the hand-authored ones and all readings, and has core make its
//! documents (19 onward) where they are missing.
#[path = "describe.rs"]
mod describe;

use super::raw::{self, id_text};
use describe::describe;
use myelin_core::doc::Document;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fs, path::PathBuf};
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Assoc, Doc, IndexedSequence, Map, MapPrelim, MapRef,
    Out, ReadTxn, Text, TextPrelim, TextRef, Transact, TransactionMut, Update,
    branch::{Branch, BranchID},
    types::Attrs,
    updates::{decoder::Decode, encoder::Encode},
};

/// Every golden file and its SHA-256: core's own documents cannot be generated again.
#[rustfmt::skip]
const FILES: [(&str, &str); 68] = [
    ("01-empty.myelin", "688e92e0a6ce91690c3b032ea76e5139a77c73bba00ceb19ed71ee9daf9d651a"),
    ("01-empty.txt", "6e462dadac83656c10f689f8d1f5a4b7a069a727f88a38255305dfe82a0860ab"),
    ("02-layers.myelin", "c71223f288356a7e92fc9882d77973066901893cde46dda0e8d453e4ad3e6408"),
    ("02-layers.txt", "e634e5b1d3e4f118dee24173f364f45c51aeb0225bac0a6972b9a5c30616ef64"),
    ("03-bare-ink.myelin", "d4bd7a2cc65039f32e43b32d609bb6b6d8246713a6f7379fbcc48188f5df41a8"),
    ("03-bare-ink.txt", "6d6a027e6c960526722454978cb8a24d456b34868604e13951375cca05f9ecaa"),
    ("04-pen-ink.myelin", "b7556ce90a1a366d5078d25e5f20599074a320af797575cbdecf7968a6729ddc"),
    ("04-pen-ink.txt", "7e65e57252b5a7cc45a2d49073e066be3260337190684e93ab5924d9f2df0618"),
    ("05-properties.myelin", "4361b3d89b77047d08605a0b111e49ddf461a80e90193806658a34e276cc5ea1"),
    ("05-properties.txt", "4df9f901fe332ba37cc8a22069c4e53c033cd012303c2b9537abdff4098d57c9"),
    ("06-cuts.myelin", "a6f06bbf54933f2dc44c574a4dea0c1dd6e88c4508f2007254795a8ab500d5d0"),
    ("06-cuts.txt", "7dd4121684a99fc2baa43d54d8e4ff6adabba4ce99aef6e1fe59bff2033b03cf"),
    ("07-routes.myelin", "ed4064973a0daf5dd55b84199358973dbe4cabdb044424724e94f3581a22dfdb"),
    ("07-routes.txt", "76279e53f19a38f1bc5ddbda201f4cca578900a72d2c836836fb74b207e81842"),
    ("08-text-ink.myelin", "ba6bc61f48f2587d41f8c372b9340d86f670b45818452cdbe9601ee2248355e1"),
    ("08-text-ink.txt", "fa851bb582539d2cdad47d2fc0ef20ebcaa8f54f285ab67402a75e04b80f61c7"),
    ("09-pdf-ink.myelin", "cb066de1ae4403b256f3de664245a02c32832f431601c3b88908cabfa3c464c7"),
    ("09-pdf-ink.txt", "bf9f6b248e316b357cabaf638bbb0f3130d562aa93bc7d1d1f79369cca19259f"),
    ("10-page-nodes.myelin", "fa0d765583123fbb32c72fe4b00cdca8ad37e4c88d3e6c1bbebb5138efd2b576"),
    ("10-page-nodes.txt", "621ff619fa640a386b7865812bbc2b70a688c8e44abfcc761a36cecc21631180"),
    ("11-tables.myelin", "0f5a3f938a84f0dab3340dae62f831db5f560e2d5e2c9fc5c65d5c6e4268454e"),
    ("11-tables.txt", "dc6b17301021d845f63da027c271390ee132960451e02c6c3f4b0eaf604c76b8"),
    ("12-simple-blocks.myelin", "ec6dced249ece52579e2dfbbdf41f27fd6d9661b0e011e129f9303d6bf501162"),
    ("12-simple-blocks.txt", "a92b15747160463abc3042e19c31b3711014eb96398c258679b323ede09c88ed"),
    ("13-pdf.myelin", "7e30e23e01d5465d58f85f910f1d32e37f7994e95678e76e0f4efb5856c3bd7f"),
    ("13-pdf.txt", "b48eaad0724ac49dbb064852ee3502e1b37c1e0d9e629c73ad88d58c5c4f7248"),
    ("14-audio.myelin", "bb06b64fe3dbe38b22e3c7dd022c9e9d0bce6506b4a3ceb4582256dfeb6d5f4c"),
    ("14-audio.txt", "276cf2151aaee37bcd3526eb56251f002ba624fea311e4c2181a3b5bc9f527b0"),
    ("15-code-output.myelin", "12a0d09cbb8efc167bd7ed99de8052f2319d4103d8ac74c674ded0bba76b36d6"),
    ("15-code-output.txt", "18487a303ed5b92caf15ce4d82ffbd12610dceca9fa0e8e53f1c153b5081a0d3"),
    ("16-anchored.myelin", "6e30940b196a33de5a171c96a2c461895d056d1bda7526b8511c6da12aaf1ddf"),
    ("16-anchored.txt", "632a18599ab0f64e90b4ad5af7d0e141ea351a35fa0118b97c2797cc8b3cf3aa"),
    ("17-metadata.myelin", "57fc4a07223510cd92f8e966a71a3409c77eee6d34b89f91dec73813eda0da28"),
    ("17-metadata.txt", "fb2a2ff19d19a14ed4d1aaa9322801bc19ae4ed1e9286097d2d933f061976c2e"),
    ("18-03-append.1.delta", "0bc813453b36f0a959636acc445b8737169f84f385bfe882c45b196bf3dbb74e"),
    ("18-03-append.txt", "b33b2b1aebe34b6850ba74119f820a6efd053b79add2b351dc6bb3ecbcffda0d"),
    ("18-03-late.1.delta", "1c199fb4e38682684fad9db97e7107219b637f272e1ea6d12490ff866870869c"),
    ("18-03-late.2.delta", "0bc813453b36f0a959636acc445b8737169f84f385bfe882c45b196bf3dbb74e"),
    ("18-03-late.txt", "dd454c8c12a2aa5a98e40814aa9853952dbfaa06088c5bdf0fb78e471e3e8472"),
    ("18-03-properties.1.delta", "adfa17d59ea9b54b03de0cc2c99de82e27592fa5008f47066213a48630b6e5c1"),
    ("18-03-properties.txt", "7ee2e818d8c927ddff073cf535ef61753be27e88e73483bdc26f6101a3de76c3"),
    ("18-06-cut.1.delta", "b9f68ca2a08bf5a7b63b0f40c4ca8c19b7f5fc9571a8085254f36133fbf787fc"),
    ("18-06-cut.txt", "b9c7da449ee10980afc7f4d484c5687082a9d09641b4169b6aaf19ce26d49220"),
    ("18-08-attach.1.delta", "f195527160ae8595645dcef57b9879121fa0aecf2ebc477c75dd3a339a916e7e"),
    ("18-08-attach.txt", "de5fa95e965b5aa3ac932d1821f1a08a9722f6caf41a3952aa0b10b9184778af"),
    ("18-08-delete.1.delta", "53550fa5bbaf3bc417ac31fe4bf3d6bbbde16bdc74d3d4d3b6af103134e07625"),
    ("18-08-delete.txt", "807b7207da2b7937e90dcc2349f5962116eb6b88cf138f98ac016c5c2aed5d24"),
    ("18-11-typing.1.delta", "35d5bcbf1494b7206ecb17efc17ff91fcbb30509fdf0aede164446cebb787744"),
    ("18-11-typing.txt", "41f3e521626c4220a0b556a460a46c910c04389ca9f4325481b20a80beda7e80"),
    ("18-22-widget.1.delta", "16bda516327d4aa2faaa5cd202b2cfc2873350a0e97e019281de4bc44b1230a3"),
    ("18-22-widget.2.delta", "d5d6ecbd2af218186f1f9bc206f1e2f97f0895be1c97ef0a709a503387c59a8c"),
    ("18-22-widget.txt", "341e08bad7a2732d7029338536c8aecf1925c6d235f12fad2603e1698847c381"),
    ("18-23-stretch.1.delta", "a19473f137c2b8439d30a72ddb7d98c6dc6aace82a39d62e52a04b7ff26fb8b7"),
    ("18-23-stretch.txt", "e3ef1cf2714b09e6530358b40a0232e06ea979e0039a335fb5b16ef82faaeb47"),
    ("18-24-typing.1.delta", "509a38550dc05b1e5c5ee280dae97e6d5cfe1831bb80ff1bea8437f9d2f3b06b"),
    ("18-24-typing.txt", "296341b29d472cdab881ec6b648c00a500fad7ee672369afafb57e8e4174ec79"),
    ("19-core-ink.myelin", "096c0d01842a26ba6d6eb341035cae07c74b5524ad3a8cf5067f19e1386a1f03"),
    ("19-core-ink.txt", "09a9a3f80abe8285996b978f4ad89094263fda60eb619a39846c2ae133300563"),
    ("20-core-blocks.myelin", "18dcd71563fbc4724529a29e3079a11c30e9b104439f9dbe023dff16d6cf7659"),
    ("20-core-blocks.txt", "1cbc1c232aa3f866a2f1218319bb5ad0e9c52eca9470cbef87e0ee48e3c5cc80"),
    ("21-core-attached.myelin", "a9ed3a1f20dc7b12462e82fe027192194d388483061678a4723b9f01bc5428f7"),
    ("21-core-attached.txt", "5648fb5993364e5001feb6d30daf1d5c47f8d39baaf1cb4575e909b0afa72306"),
    ("22-widgets.myelin", "ca5082c19466843175a856f4b0ef70c0d22985fa81c5efd0677d4c94c9d8ce4b"),
    ("22-widgets.txt", "81d7db07b6026527b6437722ef96c8a3208d270b122b83aaf6b97a4b2800dcc0"),
    ("23-pdf-scales.myelin", "10115a14b58d402dfab0c22260aea41cdea2aac5f85807a3254d95495577ad2a"),
    ("23-pdf-scales.txt", "bdb5ee0da20da69e9997bae22b9049bf134e71a49cadc24743648ef8d8871dca"),
    ("24-text-spots.myelin", "bbca1674fb6cc27ac94e80ef7c99baee4a7cb7f90760e2ae4e6a4819ee173a2d"),
    ("24-text-spots.txt", "eada361e6a7b599c86c4e8b9c77c479f1d041b614e53bc2cf1936a4a2fccb1f8"),
];

/// A value to write, in an order that fixes the bytes.
enum V {
    Any(Any),
    Text(Vec<(Any, Vec<(String, Any)>)>),
    Map(Vec<(String, V)>),
    List(Vec<V>),
}
use V::{List, Map as Tree};

fn v(n: u32) -> u128 {
    0x4000_8000_0000_0000_0000 | u128::from(n)
}
fn name(n: u32) -> String {
    id_text(v(n))
}
fn token_of(n: u32) -> u128 {
    v(n) | 1 << 124
}
fn ids(v: &[u128]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_be_bytes()).collect()
}
fn floats(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn longs(v: &[u64]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn buf(v: impl AsRef<[u8]>) -> Any {
    Any::Buffer(v.as_ref().into())
}
fn b(v: impl AsRef<[u8]>) -> V {
    V::Any(buf(v))
}
fn a(v: impl Into<Any>) -> V {
    V::Any(v.into())
}
fn plain(s: &str) -> V {
    V::Text(vec![(s.into(), vec![])])
}
fn tree(v: Vec<(&str, V)>) -> V {
    Tree(v.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}
fn keyed(v: Vec<(u32, V)>) -> V {
    Tree(v.into_iter().map(|(k, v)| (name(k), v)).collect())
}
fn token(n: u32) -> V {
    b(ids(&[token_of(n)]))
}
fn mark(n: u32) -> V {
    b([&[1][..], &ids(&[v(n), token_of(n)])].concat())
}
/// yrs writes an atomic map in hash order, so this draws maps until one has the order given.
fn object(v: &[(&str, Any)]) -> Any {
    loop {
        let map: HashMap<String, Any> =
            v.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        if map.keys().eq(v.iter().map(|(k, _)| k)) {
            return Any::Map(map.into());
        }
    }
}
fn media(n: u8) -> Any {
    buf([&b"MYELIN-MEDIA\x01"[..], &[n; 32]].concat())
}

fn put(txn: &mut TransactionMut, map: &MapRef, entries: Vec<(String, V)>) {
    for (k, v) in entries {
        match v {
            V::Any(v) => _ = map.insert(txn, k, v),
            V::Text(v) => {
                let text = map.insert(txn, k, TextPrelim::new(""));
                put_text(txn, &text, v);
            }
            Tree(v) => {
                let map = map.insert(txn, k, MapPrelim::default());
                put(txn, &map, v);
            }
            List(v) => {
                let list = map.insert(txn, k, ArrayPrelim::default());
                push(txn, &list, v);
            }
        }
    }
}
fn push(txn: &mut TransactionMut, list: &ArrayRef, values: Vec<V>) {
    for v in values {
        let V::Any(v) = v else { unreachable!() };
        list.push_back(txn, v);
    }
}
fn put_text(txn: &mut TransactionMut, text: &TextRef, pieces: Vec<(Any, Vec<(String, Any)>)>) {
    let mut spans = Vec::new();
    for (what, marks) in pieces {
        let at = text.len(txn);
        match what {
            Any::String(s) => text.insert(txn, at, &s),
            embed => _ = text.insert_embed(txn, at, embed),
        }
        spans.push((at, text.len(txn) - at, marks));
    }
    // Last, as text put after a mark takes it on, and one at a time, as their order is a hash order.
    for (at, len, marks) in spans {
        for (k, v) in marks {
            text.format(txn, at, len, Attrs::from([(k.into(), v)]));
        }
    }
}

/// Strokes, blocks and other entries of a bucket.
type Bucket = (Vec<V>, Vec<(u32, V)>, Vec<(&'static str, V)>);

fn bucket((strokes, blocks, mut extra): Bucket) -> V {
    let mut out = vec![("strokes", List(strokes))];
    let maps = [
        "placements",
        "strokeOffsets",
        "strokeColors",
        "strokeGeometry",
        "strokeWidths",
        "strokeCuts",
        "inkPlacement",
    ];
    for k in maps {
        let given = extra.iter().position(|e| e.0 == k);
        out.push(given.map_or_else(|| (k, Tree(vec![])), |i| extra.remove(i)));
    }
    out.push(("blocks", keyed(blocks)));
    out.extend(extra);
    tree(out)
}

const LOWER: u32 = 0xa;
const UPPER: u32 = 0xb;

/// The fixed update of client 0, byte for byte as the contract describes it.
const SEED: &[u8] = b"\x01\x03\x00\x00\x27\x01\x06layers\x09_metadata\x01\
    \x27\x00\x00\x00\x05style\x01\x27\x00\x00\x00\x06colors\x01\x00";

fn empty() -> Doc {
    let doc = Doc::with_client_id(7);
    for root in ["layers", "buckets", "destinations"] {
        doc.get_or_insert_map(root);
    }
    doc.get_or_insert_array("layerOrder");
    doc
}
fn root(txn: &TransactionMut, name: &str) -> MapRef {
    txn.get_map(name).unwrap()
}
fn inner(txn: &TransactionMut, map: &MapRef, key: &str) -> MapRef {
    match map.get(txn, key) {
        Some(Out::YMap(m)) => m,
        v => panic!("{key} {v:?}"),
    }
}
fn canvas(lower: Bucket, upper: Bucket) -> Doc {
    let doc = empty();
    let mut txn = doc.transact_mut();
    let order = txn.get_array("layerOrder").unwrap();
    for (n, content) in [(LOWER, lower), (UPPER, upper)] {
        let [layers, buckets] = ["layers", "buckets"].map(|r| root(&txn, r));
        put(
            &mut txn,
            &layers,
            vec![(name(n), tree(vec![("placement", token(n))]))],
        );
        push(&mut txn, &order, vec![mark(n)]);
        put(&mut txn, &buckets, vec![(name(n), bucket(content))]);
    }
    drop(txn);
    doc
}
fn snapshot(doc: &Doc) -> Vec<u8> {
    let update = doc
        .transact()
        .encode_state_as_update_v1(&Default::default());
    [&b"MYELIN\x01\x01"[..], &update].concat()
}

/// Two packed words of a point in sixteenths.
fn word(x: i32, y: i32, radius: u32, colour: u32, connected: bool) -> Vec<u8> {
    let low = |v: i32| v as u32 & 0x3f_ffff;
    let words = [
        low(x) | radius << 22,
        low(y) | colour << 22 | u32::from(connected) << 30,
    ];
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}
/// 100 units to the right from (0, y), radius 2: 51 samples.
fn line(y: i32, colour: u32) -> Vec<u8> {
    [
        word(0, y * 16, 32, colour, false),
        word(1600, y * 16, 32, colour, true),
    ]
    .concat()
}
fn wide(points: &[[f32; 3]], colour: u32) -> Vec<u8> {
    let mut out = b"IKW\x01".to_vec();
    for (i, p) in points.iter().enumerate() {
        out.extend(floats(p));
        out.extend((colour | u32::from(i > 0) << 8).to_le_bytes());
    }
    out
}
/// A pen record: codec, pipeline and flags; then scale or map; then what follows the centreline.
fn pen(head: [u8; 3], transform: &[f32], centreline: &[u8], samples: &[u8]) -> Vec<u8> {
    let [codec, pipeline, flags] = head;
    let head = [b"IKS".as_slice(), &[codec, pipeline, flags, 0, 0x80]].concat();
    let fields = [
        floats(&[5., 4., 1.5]),
        floats(transform),
        vec![centreline.len() as u8],
    ];
    [head, fields.concat(), centreline.to_vec(), samples.to_vec()].concat()
}
/// (0, y) at half pressure, then (100, y) at full.
fn samples(y: i32) -> Vec<u8> {
    let varint = |mut v: u32| {
        let mut out = Vec::new();
        while v > 127 {
            out.push(v as u8 | 128);
            v >>= 7;
        }
        out.push(v as u8);
        out
    };
    let y = varint((y * 128) as u32);
    [
        vec![2, 0],
        y,
        varint(1024),
        varint(12_800),
        vec![0],
        varint(1022),
    ]
    .concat()
}
fn stored(n: u32, body: impl AsRef<[u8]>) -> V {
    b([&ids(&[v(n)]), body.as_ref()].concat())
}
fn revision(n: u32, body: &[u8]) -> String {
    let digest = Sha256::digest(body);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}/{hex}", name(n))
}
fn cut(source: &str, gaps: &[u64], starts: &[(u64, u32)], more: &[(&str, Any)]) -> V {
    let starts = starts
        .iter()
        .flat_map(|(at, n)| [longs(&[*at]), ids(&[v(*n)])].concat());
    let mut out = vec![
        ("source", source.into()),
        ("gaps", buf(longs(gaps))),
        ("starts", buf(starts.collect::<Vec<_>>())),
    ];
    out.extend(more.iter().cloned());
    a(object(&out))
}
fn route(owner: u32, previous: u32, destination: u32) -> Vec<u8> {
    ids(&[v(owner), v(previous), v(destination)])
}
fn free(at: [f32; 2], scale: Option<f32>, route: Vec<u8>) -> V {
    let head = vec![3, 1, if scale.is_some() { 2 } else { 0 }, 0];
    let scale: Vec<_> = scale.into_iter().collect();
    b([head, route, floats(&at), floats(&scale)].concat())
}

fn block(kind: &str, rect: [f32; 4], fields: Vec<(&str, V)>) -> V {
    let mut out = vec![("kind", a(kind))];
    out.extend(
        ["x", "y", "w", "h"]
            .into_iter()
            .zip(rect.map(|r| a(f64::from(r)))),
    );
    out.extend(fields);
    tree(out)
}
fn flag(rect: [f32; 4], label: &str, fields: Vec<(&str, V)>) -> V {
    let mut all = vec![("flagTypeId", a("todo")), ("label", a(label))];
    all.extend(fields);
    block("flag", rect, all)
}
fn node(n: u32, kind: &str, fields: Vec<(&str, V)>) -> (u32, V) {
    let mut out = vec![("placement", token(n)), ("kind", a(kind))];
    out.extend(fields);
    (n, tree(out))
}
fn para(n: u32, s: &str) -> (u32, V) {
    node(n, "p", vec![("text", plain(s))])
}
fn page(rect: [f32; 4], nodes: Vec<(u32, V)>, order: Vec<V>, fields: Vec<(&str, V)>) -> V {
    let mut out = vec![
        ("page_h", a(400.)),
        ("nodes", keyed(nodes)),
        ("nodeOrder", List(order)),
    ];
    out.extend(fields);
    block("page", rect, out)
}
/// Pages of 100 by 100 points in a block 100 wide, so one point is one unit.
fn pdf(at: [f32; 2], pages: &[u32], fields: Vec<(&str, V)>) -> V {
    let record = |n: &u32| buf([ids(&[v(*n)]), floats(&[100., 100.])].concat());
    let records: Vec<Any> = pages.iter().map(record).collect();
    let bytes: Vec<u8> = records
        .iter()
        .flat_map(|r| {
            if let Any::Buffer(b) = r {
                b.to_vec()
            } else {
                vec![]
            }
        })
        .collect();
    let mut out = vec![("pdfSource", a(Any::from(vec![media(7), buf(bytes)])))];
    out.extend(fields);
    let height = pages.len() as f32 * 140. - 40.;
    block("pdf", [at[0], at[1], 100., height], out)
}

const PAGE: u32 = 0x20;
const PDF: u32 = 0x30;

/// Ink in the text of `PAGE` at displacement (5, 6), fallback (105, 106).
fn in_text(flags: u8, node: u32, position: &[u8], tail: &[u8]) -> Vec<u8> {
    let previous = if flags & 2 == 0 { LOWER } else { PAGE };
    [
        vec![2, 1, flags, 0],
        ids(&[v(PAGE), v(previous)]),
        floats(&[5., 6., 105., 106., if flags & 1 == 0 { 0. } else { 4. }]),
        vec![0; 4],
        ids(&[if node == 0 { 0 } else { v(node) }]),
        (position.len() as u16).to_le_bytes().to_vec(),
        position.to_vec(),
        tail.to_vec(),
    ]
    .concat()
}
fn on_pdf(sheet: u32, flags: u8, reference: f32) -> Vec<u8> {
    let previous = if flags == 0 { LOWER } else { PAGE };
    let place = ids(&[v(PDF), v(sheet), v(previous)]);
    let numbers = floats(&[5., 6., reference, 105., 106., 1.]);
    [vec![3, 1, flags, 0], place, numbers].concat()
}
fn text_target(flags: u8, frame: u32, node: u32, tail: &[u8]) -> V {
    let gap = if flags & 1 == 0 { 0. } else { 4. };
    b([
        vec![1, 1, flags],
        ids(&[v(frame)]),
        floats(&[5., 6., 105., 106., gap]),
        ids(&[v(node)]),
        vec![0, 0],
        tail.to_vec(),
    ]
    .concat())
}
fn pdf_target(frame: u32, sheet: u32) -> V {
    let numbers = floats(&[5., 6., 1., 105., 106., 20., 20.]);
    b([vec![2, 1], ids(&[v(frame), v(sheet)]), numbers].concat())
}

fn layers() -> Doc {
    let moved = [
        (0x41, "stays"),
        (0x42, "moved up"),
        (0x43, "back to its owner"),
    ];
    let blocks = moved
        .map(|(n, l)| (n, flag([0., 0., 20., 20.], l, vec![])))
        .into();
    let doc = canvas(
        // Stroke 0x11 is drawn first and raised above 0x12 by its second marker.
        (
            vec![
                stored(0x11, line(0, 1)),
                b([&[1][..], &ids(&[v(0x11), v(0x99)])].concat()),
                stored(0x12, line(10, 2)),
                mark(0x11),
                mark(0x11),
            ],
            blocks,
            vec![("placements", keyed(vec![(0x11, token(0x11))]))],
        ),
        (
            vec![mark(0x42), stored(0x13, line(20, 3))],
            vec![],
            vec![("placements", keyed(vec![(0x42, token(0x42))]))],
        ),
    );
    let mut txn = doc.transact_mut();
    let [layers, buckets, routes] =
        ["layers", "buckets", "destinations"].map(|r| root(&txn, r));
    let order = txn.get_array("layerOrder").unwrap();
    // Without a marker, and one whose token has lost.
    for (n, more) in [(0xd, ("locked", a(true))), (0xc, ("visible", a(false)))] {
        put(
            &mut txn,
            &layers,
            vec![(name(n), tree(vec![("placement", token(n)), more]))],
        );
        put(
            &mut txn,
            &buckets,
            vec![(name(n), bucket(Default::default()))],
        );
    }
    let stale = b([&[1][..], &ids(&[v(0xc), v(0x99)])].concat());
    push(&mut txn, &order, vec![stale, mark(LOWER), mark(0x99)]);
    // No bucket, so not a layer.
    put(
        &mut txn,
        &layers,
        vec![(name(0xe), tree(vec![("placement", token(0xe))]))],
    );
    let to = |last| b(route(LOWER, LOWER, last));
    put(
        &mut txn,
        &routes,
        vec![(name(0x42), to(UPPER)), (name(0x43), to(0xe))],
    );
    drop(txn);
    doc
}

fn bare_ink() -> Doc {
    let points = [[1e6, 5., 2.], [1_000_100., 5., 2.]];
    // x 95412.5625 and radius 0.3125 pack to the four bytes that open wide ink.
    let trap = [&b"IKW\x01"[..], &word(0, 16, 0, 1, false)[4..], b"YKW\x01"].concat();
    let trap = [trap, word(0, 16, 0, 1, true)[4..].to_vec()].concat();
    let strokes = vec![
        stored(0x11, line(0, 1)),
        stored(0x12, &line(10, 1)[..12]),
        stored(0x13, trap),
        a(4.),
        stored(0x14, wide(&points, 3)),
        stored(0x15, line(-20, 128 | 5)),
        stored(0x11, line(30, 6)),
        stored(
            0x16,
            [
                word(0, 0, 32, 2, false),
                word(160, 0, 32, 2, true),
                word(320, 0, 32, 2, false),
                word(480, 0, 32, 2, true),
            ]
            .concat(),
        ),
    ];
    canvas((strokes, vec![], vec![]), Default::default())
}

fn pen_ink() -> Doc {
    let (none, good) = (vec![0], samples);
    let record = |n: u32, head, transform: &[f32], tail: &[u8]| {
        let at = n as i32 % 16 * 10;
        stored(n, pen(head, transform, &line(at, 1), tail))
    };
    let mirror = [-1., 0., 0., 2.];
    let strokes = vec![
        record(0x11, [1, 1, 0], &[], &none),
        record(0x12, [1, 1, 1], &[], &good(20)),
        record(0x13, [1, 1, 2], &[], &none),
        record(0x14, [1, 1, 4], &[2.], &none),
        record(0x15, [1, 1, 8], &mirror, &none),
        record(0x16, [1, 1, 9], &mirror, &good(60)),
        record(0x17, [1, 1, 1], &[], &good(70)[..5]),
        record(0x18, [2, 1, 0], &[], &none),
        record(0x19, [1, 9, 0], &[], &none),
        record(0x1a, [1, 1, 16], &[], &none),
        record(0x1b, [1, 1, 0], &[], &[]),
    ];
    canvas((strokes, vec![], vec![]), Default::default())
}

fn properties() -> Doc {
    let strokes = (0x11..=0x14).map(|n| {
        let line = line((n as i32 - 0x11) * 10, 1);
        stored(n, pen([1, 1, 0], &[], &line, &[0]))
    });
    let extra = vec![
        (
            "strokeOffsets",
            keyed(vec![
                (0x11, b(floats(&[4., -2.]))),
                (0x13, b([0; 7])),
                // Its stroke never arrived.
                (0x99, b(floats(&[1., 1.]))),
            ]),
        ),
        ("strokeColors", keyed(vec![(0x11, a(6.)), (0x13, a(128.))])),
        (
            "strokeGeometry",
            keyed(vec![
                (0x12, b(pen([1, 1, 4], &[2.], &line(300, 2), &[0]))),
                (0x13, b([1; 9])),
            ]),
        ),
        (
            "strokeWidths",
            keyed(vec![(0x11, a(20.)), (0x13, a(0.)), (0x14, a(10.))]),
        ),
        ("locked:00000000-0000-4000-8000-000000000011", a(true)),
        ("locked:00000000-0000-4000-8000-000000000012", a(1.)),
    ];
    canvas((strokes.collect(), vec![], extra), Default::default())
}

fn cuts() -> Doc {
    let long = wide(&[[0., 200., 100.], [1000., 200., 100.]], 4);
    let source = |n: u32, body: &[u8]| (stored(n, body), revision(n, body));
    let (one, one_key) = source(0x11, &line(0, 1));
    let (two, two_key) = source(0x12, &line(10, 1));
    let (three, three_key) = source(0x13, &long);
    let (four, _) = source(0x14, &line(20, 1));
    let (five, five_key) = source(0x15, &line(30, 1));
    let odd = [
        word(0, 50 * 16, 32, 1, false),
        word(693, 50 * 16, 32, 1, true),
    ]
    .concat();
    let (seven, seven_key) = source(0x17, &odd);
    let look = [
        ("offset", buf(floats(&[4., -2.]))),
        ("color", 6.0.into()),
        ("width", 12.0.into()),
    ];
    let piece = format!("{}/{two_key}", name(0x22));
    let again = line(80, 3);
    let nested = revision(0x22, &again);
    let entries = vec![
        // Overlapping, so 0x21 becomes another name of 0x31.
        (0x91, cut(&one_key, &[10, 20], &[(20, 0x21)], &[])),
        (0x92, cut(&one_key, &[15, 30], &[(30, 0x31)], &look)),
        // The second piece got new geometry, which was then cut.
        (0x93, cut(&two_key, &[10, 20], &[(20, 0x22)], &look[..1])),
        (
            0x94,
            cut(
                &nested,
                &[25, 30],
                &[(30, 0x32)],
                &[("parent", buf(ids(&[v(0x22)])))],
            ),
        ),
        (0x95, cut(&three_key, &[100, 200], &[(200, 0x23)], &[])),
        // Made on other geometry of 0x14.
        (0x96, cut(&revision(0x14, &line(21, 1)), &[0, 51], &[], &[])),
        // Two entries name 0x25; the smallest gives its look.
        (
            0x98,
            cut(
                &five_key,
                &[10, 20],
                &[(20, 0x25)],
                &[("color", 2.0.into())],
            ),
        ),
        (
            0x97,
            cut(
                &five_key,
                &[10, 20],
                &[(20, 0x25)],
                &[("color", 5.0.into())],
            ),
        ),
        // Voids the cut: 0x11 is a stroke.
        (
            0x99,
            cut(&revision(0x16, &line(40, 1)), &[10, 20], &[(20, 0x11)], &[]),
        ),
        // Both new ends round differently in f32 and in f64.
        (0x9a, cut(&seven_key, &[14, 15], &[(15, 0x27)], &[])),
    ];
    let strokes = vec![
        one,
        two,
        three,
        four,
        five,
        stored(0x16, line(40, 1)),
        seven,
    ];
    let extra = vec![
        ("strokeColors", keyed(vec![(0x21, a(7.))])),
        ("strokeGeometry", Tree(vec![(piece, b(&again))])),
        ("strokeCuts", keyed(entries)),
    ];
    canvas((strokes, vec![], extra), Default::default())
}

fn routes() -> Doc {
    let body = line(50, 1);
    let strokes = (0x11..=0x17).map(|n| stored(n, line((n as i32 - 0x11) * 10, 1)));
    let strokes = strokes.chain([stored(0x18, &body)]).collect();
    let gone = 0x99;
    let mut future = [vec![3, 2, 0, 0], route(LOWER, LOWER, UPPER)].concat();
    future.extend([0; 40]);
    let register = keyed(vec![
        (0x11, b(route(LOWER, LOWER, UPPER))),
        (0x12, free([7., 8.], None, route(LOWER, LOWER, UPPER))),
        (0x13, free([7., 8.], Some(3.), route(LOWER, LOWER, UPPER))),
        (0x14, b(route(LOWER, UPPER, gone))),
        (0x15, b(route(LOWER, gone, gone))),
        (0x16, b(route(UPPER, UPPER, UPPER))),
        (0x17, free([7., 8.], Some(1.), route(LOWER, LOWER, UPPER))),
        (0x18, b(route(LOWER, LOWER, UPPER))),
        // Unreadable, so the piece follows 0x18.
        (0x28, b(future)),
    ]);
    let halved = cut(&revision(0x18, &body), &[10, 20], &[(20, 0x28)], &[]);
    let extra = vec![
        ("strokeOffsets", keyed(vec![(0x13, b(floats(&[100., 0.])))])),
        ("strokeCuts", keyed(vec![(0x91, halved)])),
        ("inkPlacement", register),
    ];
    // The same UUID in a larger bucket is not shown.
    let upper = (vec![stored(0x11, line(300, 7))], vec![], vec![]);
    canvas((strokes, vec![], extra), upper)
}

fn text_ink() -> Doc {
    let numbers: Vec<u32> = (0x11..=0x1c).collect();
    let strokes = numbers
        .iter()
        .map(|n| stored(*n, line(0, n % 16)))
        .collect();
    let nodes = vec![
        para(1, "one"),
        para(2, "two"),
        node(3, "of a later version", vec![]),
    ];
    let order = vec![mark(1), mark(9), mark(2), mark(3)];
    let rect = [100., 100., 600., 400.];
    let halved = cut(&revision(0x11, &line(0, 1)), &[10, 20], &[(20, 0x21)], &[]);
    let doc = canvas(
        (
            strokes,
            vec![(PAGE, page(rect, nodes, order, vec![]))],
            vec![("strokeCuts", keyed(vec![(0x91, halved)]))],
        ),
        Default::default(),
    );
    let mut txn = doc.transact_mut();
    let buckets = root(&txn, "buckets");
    let lower = inner(&txn, &buckets, &name(LOWER));
    let blocks = inner(&txn, &lower, "blocks");
    let frame = inner(&txn, &blocks, &name(PAGE));
    let Some(Out::YArray(order)) = frame.get(&txn, "nodeOrder") else {
        unreachable!()
    };
    // Only the clock comes from yrs; the encoding is written here.
    let mut at = |index, assoc| {
        let found = order.sticky_index(&mut txn, index, assoc).unwrap();
        let clock = found.id().unwrap().clock;
        assert!(clock < 128);
        let side = if assoc == Assoc::After { 0 } else { 0x41 };
        let bytes = vec![0, 7, clock as u8, side];
        assert_eq!(bytes, found.encode_v1());
        bytes
    };
    let (before_two, after_one) = (at(2, Assoc::After), at(1, Assoc::Before));
    let gap = [ids(&[v(0x51)]), floats(&[40.])].concat();
    let scale = floats(&[2.]);
    let never = [0, 0xac, 2, 5, 0];
    let register = [
        in_text(0, 2, &[], &[]),
        in_text(1, 2, &[], &[]),
        in_text(2, 0, &[], &[]),
        in_text(4, 2, &[], &scale),
        in_text(8, 1, &[], &[]),
        in_text(1 | 16, 2, &[], &gap),
        in_text(
            1 | 2 | 4 | 8 | 16,
            2,
            &[],
            &[scale.clone(), gap.clone()].concat(),
        ),
        // Node 9 was deleted. Its position decides.
        in_text(0, 9, &before_two, &[]),
        in_text(8, 9, &after_one, &[]),
        // Never arrived: shown at the fallback.
        in_text(0, 9, &never, &[]),
        // Stored but hidden.
        in_text(0, 3, &[], &[]),
        // The wrong side makes it unreadable.
        in_text(8, 9, &before_two, &[]),
    ];
    let entries = numbers
        .iter()
        .zip(register)
        .map(|(n, r)| (name(*n), b(r)))
        .collect();
    let map = inner(&txn, &lower, "inkPlacement");
    put(&mut txn, &map, entries);
    drop(txn);
    doc
}

fn pdf_ink() -> Doc {
    let numbers: Vec<u32> = (0x11..=0x15).collect();
    let strokes = numbers
        .iter()
        .map(|n| stored(*n, line(0, n % 16)))
        .collect();
    let halved = cut(&revision(0x11, &line(0, 1)), &[10, 20], &[(20, 0x21)], &[]);
    let register = [
        on_pdf(0x31, 0, 1.),
        on_pdf(0x32, 1, 0.5),
        on_pdf(0x99, 0, 1.),
        // An unknown flag.
        on_pdf(0x31, 2, 1.),
        on_pdf(0x32, 0, 1.),
    ];
    let mut register: Vec<_> = numbers.into_iter().zip(register.map(b)).collect();
    // Unreadable, so the piece stays with 0x11.
    register.push((0x21, b([9; 80])));
    let extra = vec![
        ("placements", keyed(vec![(0x15, token(0x15))])),
        ("strokeCuts", keyed(vec![(0x91, halved)])),
        ("inkPlacement", keyed(register)),
    ];
    let blocks = vec![(PDF, pdf([100., 100.], &[0x31, 0x32], vec![]))];
    let mut strokes: Vec<V> = strokes;
    strokes.insert(0, mark(0x15));
    canvas((strokes, blocks, extra), Default::default())
}

fn page_nodes() -> Doc {
    let marked = |s: &str, marks: Vec<(&str, Any)>| {
        (
            Any::from(s),
            marks.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
        )
    };
    let embed = |fields: &[(&str, Any)]| (object(fields), vec![]);
    let link = object(&[("href", "https://a.b".into()), ("title", "A".into())]);
    let rich = V::Text(vec![
        marked("bold", vec![("bold", true.into())]),
        marked(
            "italic",
            vec![("italic", true.into()), ("underline", true.into())],
        ),
        marked("strike", vec![("strike", true.into())]),
        marked("code", vec![("code", true.into()), ("bold", true.into())]),
        marked("link", vec![("link", "https://c.d".into())]),
        marked("titled", vec![("link", link)]),
        marked(
            "styled",
            vec![
                ("color", 9.0.into()),
                ("fontSize", 18.0.into()),
                ("fontFamily", "Lora".into()),
            ],
        ),
        marked(
            "wrong",
            vec![("bold", "yes".into()), ("color", 256.0.into())],
        ),
        embed(&[("latex", "x^2".into())]),
        embed(&[("type", "hardBreak".into())]),
        embed(&[
            ("type", "mention".into()),
            ("id", "peer".into()),
            ("label", "M\u{e9}l".into()),
        ]),
        embed(&[
            ("type", "noteLink".into()),
            ("title", "Note".into()),
            ("noteId", Any::Null),
            ("pageFrameId", "frame".into()),
        ]),
        embed(&[("later", 1.0.into())]),
    ]);
    let text = |s| ("text", plain(s));
    let nodes = vec![
        node(
            1,
            "p",
            vec![("text", rich), ("style.lineSpacing", a("double"))],
        ),
        node(2, "h", vec![text("nine"), ("level", a(9.))]),
        node(3, "quote", vec![text("note"), ("callout", a("note"))]),
        node(4, "bullet", vec![text("dot"), ("level", a(1.))]),
        node(5, "ordered", vec![text("four"), ("start", a(4.))]),
        node(6, "ordered", vec![text("five"), ("start", a(9.))]),
        node(
            7,
            "task",
            vec![text("done"), ("level", a(2.)), ("checked", a(true))],
        ),
        node(8, "code", vec![text("a\nb"), ("lang", a("rust"))]),
        node(9, "math", vec![text("x")]),
        node(10, "mermaid", vec![text("graph")]),
        node(
            11,
            "figure",
            vec![
                ("src", a(media(7))),
                ("alt", a("A plot")),
                ("width", a(0.5)),
                ("aspect", a(1.25)),
                ("caption", plain("caption")),
            ],
        ),
        node(
            12,
            "figure",
            vec![("src", a("https://a.b/c.png")), ("width", a(2.))],
        ),
        node(13, "rule", vec![text("kept but hidden")]),
        node(14, "break", vec![]),
        node(15, "of a later version", vec![text("hidden")]),
        node(16, "p", vec![]),
        (
            17,
            tree(vec![
                ("placement", a(1.)),
                ("kind", a("p")),
                text("without a marker"),
            ]),
        ),
    ];
    let order = (2..=7).chain([1]).chain(8..=16).chain([2, 0x99]);
    let fields = vec![
        ("name", a("Fixture")),
        ("preset", a("a4")),
        ("margin", a(20.)),
        ("layout", a("continuous")),
        ("page_numbers", a(true)),
        ("lineSpacing", a("relaxed")),
        ("future", a("kept")),
    ];
    let frame = page(
        [0., 0., 600., 400.],
        nodes,
        order.map(mark).collect(),
        fields,
    );
    let bad = page(
        [0., 500., 600., 400.],
        vec![],
        vec![],
        vec![
            ("margin", a(500.)),
            ("name", a(" ")),
            ("layout", a("later")),
        ],
    );
    canvas(
        (vec![], vec![(PAGE, frame), (0x21, bad)], vec![]),
        Default::default(),
    )
}

fn tables() -> Doc {
    let [c1, c2, c3] = [0xc1, 0xc2, 0xc3].map(name);
    let key = |c: &str, field: &str| format!("{c}:{field}");
    let uuids = |v: &[u32]| {
        a(Any::from(
            v.iter().map(|n| name(*n).into()).collect::<Vec<Any>>(),
        ))
    };
    let code = |id: u32| {
        object(&[
            ("kind", "code".into()),
            ("lang", "rust".into()),
            ("id", name(id).into()),
        ])
    };
    let start = |kind: Any, n: f64| object(&[("block", kind), ("n", n.into())]);
    let task = object(&[
        ("kind", "task".into()),
        ("level", 1.0.into()),
        ("checked", true.into()),
    ]);
    let heading = object(&[("kind", "h".into()), ("level", 2.0.into())]);
    let blocks = V::Text(vec![
        ("one".into(), vec![]),
        (start(task, 7.), vec![]),
        ("two".into(), vec![("bold".into(), true.into())]),
        // Its kind was changed later; the attribute for 5 belongs to nothing.
        (
            start(object(&[("kind", "p".into())]), 8.),
            vec![
                ("block:8".into(), code(0xe1)),
                ("block:5".into(), object(&[("kind", "math".into())])),
            ],
        ),
        ("x\ny".into(), vec![]),
    ]);
    let row = |n: u32, fields: Vec<(String, V)>| {
        let mut out = vec![("placement".to_owned(), token(n))];
        out.extend(fields);
        (n, Tree(out))
    };
    let rows = vec![
        row(
            0xd1,
            vec![
                (":head".into(), a(true)),
                (c1.clone(), plain("Head")),
                (key(&c1, "k"), a(heading)),
                (key(&c1, "w"), a(120.)),
                (key(&c2, "h"), a(false)),
                (key(&c3, "w"), a(0.)),
            ],
        ),
        row(
            0xd2,
            vec![
                (c1.clone(), plain("merged")),
                (key(&c1, "cols"), uuids(&[0xc2, 0x99])),
                (key(&c1, "rows"), uuids(&[0xd3])),
                (c3.clone(), blocks),
                (key(&c3, "ls"), a("double")),
            ],
        ),
        row(0xd3, vec![(c3.clone(), plain("z"))]),
        row(
            0xd4,
            vec![(c1.clone(), plain("gone")), (":gone".into(), a(true))],
        ),
    ];
    let full = vec![
        ("placement".to_owned(), token(1)),
        ("kind".into(), a("table")),
        (
            "columns".into(),
            List([&c1, &c2, &c1, &c3].map(|c| a(c.as_str())).into()),
        ),
        (
            "rowOrder".into(),
            List([0xd1, 0xd3, 0xd2, 0xd4].map(mark).into()),
        ),
        ("rowRecords".into(), keyed(rows)),
        (format!("align.{c2}"), a("right")),
        (format!("col.{c1}.shade"), a(0.5)),
    ];
    let shares = object(&[(&*c1, 1.0.into()), (&*c2, 3.0.into())]);
    let even = node(
        2,
        "table",
        vec![
            ("columns", List(vec![a(c1.as_str()), a(c2.as_str())])),
            ("rowOrder", List(vec![mark(0xd5)])),
            ("rowRecords", keyed(vec![row(0xd5, vec![])])),
            ("colRatios", a(shares)),
        ],
    );
    let nodes = vec![(1, Tree(full)), even, node(3, "table", vec![])];
    let frame = page(
        [0., 0., 600., 400.],
        nodes,
        [1, 2, 3].map(mark).into(),
        vec![],
    );
    canvas((vec![], vec![(PAGE, frame)], vec![]), Default::default())
}

fn simple_blocks() -> Doc {
    let rect = [10., 20., 100., 50.];
    let shape = |kind: &str, points: &[f32], more: Vec<(&str, V)>| {
        let mut out = vec![("shape", a(kind)), ("size", a(3.)), ("color", a(4.9))];
        if !points.is_empty() {
            out.push(("pts", b(floats(points))));
        }
        out.extend(more);
        block("shape", rect, out)
    };
    let image = |fields: Vec<(&str, V)>| {
        let mut out = vec![
            ("blob", a(media(7))),
            ("sourceWidth", a(640.)),
            ("sourceHeight", a(480.)),
        ];
        let crop = [4.5, 0., 100., 50.25].map(|v: f64| a(v));
        out.extend(["cropX", "cropY", "cropW", "cropH"].into_iter().zip(crop));
        out.extend(fields);
        block("image", rect, out)
    };
    let face = vec![("bold".to_owned(), false.into())];
    let blocks = vec![
        (
            0x41,
            block(
                "text",
                rect,
                vec![
                    (
                        "text",
                        V::Text(vec![("bold ".into(), vec![]), ("not".into(), face)]),
                    ),
                    ("size", a(24.)),
                    ("color", a(2.)),
                    ("fontFamily", a("serif")),
                    ("bold", a(true)),
                    ("locked", a(true)),
                ],
            ),
        ),
        (
            0x42,
            block(
                "latex",
                rect,
                vec![("src", a("\\frac12")), ("color", a(-1.))],
            ),
        ),
        (
            0x43,
            flag(
                rect,
                "turned flags only move",
                vec![
                    ("transformTranslation", b(floats(&[3., -2.]))),
                    ("order", a(5.)),
                ],
            ),
        ),
        (
            0x44,
            shape("line", &[0., 1., 1., 0.25], vec![("dashed", a(true))]),
        ),
        (0x45, shape("rect", &[], vec![("filled", a(true))])),
        (
            0x46,
            shape(
                "ellipse",
                &[],
                vec![
                    ("transformTranslation", b(floats(&[5., 6.]))),
                    ("transformScale", b(floats(&[-1., 2.]))),
                    ("transformRotation", a(0.5)),
                ],
            ),
        ),
        (
            0x47,
            shape(
                "triangle",
                &[0., 1., 1., 1., 0.5, 0.],
                vec![("transformScale", b([0; 7]))],
            ),
        ),
        (
            0x48,
            shape("quad", &[0., 0., 1., 0., 1., 1., 0., 0.9], vec![]),
        ),
        (0x49, image(vec![("sourceUrl", a("https://a.b/c.png"))])),
        (0x4a, image(vec![("sourceUrl", a(Any::Null))])),
        // Hidden: a string is no media, a line needs 16 bytes, and the kind is unknown.
        (0x4b, image(vec![("blob", a("07"))])),
        (0x4c, shape("line", &[0., 1.], vec![])),
        (0x4d, block("of a later version", rect, vec![])),
    ];
    let markers = vec![mark(0x48), mark(0x41)];
    let extra = vec![(
        "placements",
        keyed(vec![(0x41, token(0x41)), (0x48, token(0x48))]),
    )];
    canvas((markers, blocks, extra), Default::default())
}

fn pdfs() -> Doc {
    let home = |first, size: [f32; 2]| b([ids(&[v(first)]), floats(&size)].concat());
    let slot =
        |n: u32, before: u128| b([&[1][..], &ids(&[v(n), token_of(n), before])].concat());
    let yes = |n: &[u32]| keyed(n.iter().map(|n| (*n, a(true))).collect());
    let order = tree(vec![
        (
            "markers",
            List(vec![
                slot(0x3a, v(0x32)),
                slot(0x31, 0),
                slot(0x3b, v(0x99)),
            ]),
        ),
        (
            "active",
            keyed([0x3a, 0x31, 0x3b].map(|n| (n, token(n))).into()),
        ),
        ("removed", yes(&[0x33])),
        (
            "blanks",
            keyed(vec![
                (0x3a, home(0x31, [50., 60.])),
                // Of an earlier source.
                (0x3b, home(0x77, [50., 60.])),
            ]),
        ),
    ]);
    let bare = tree(vec![
        ("markers", List(vec![])),
        ("active", keyed(vec![])),
        ("removed", yes(&[0x35, 0x36])),
        ("blanks", keyed(vec![])),
    ]);
    let read = Tree(vec![(name(0x31), a("first page")), (name(0x32), a(""))]);
    let blocks = vec![
        (
            PDF,
            pdf(
                [0., 0.],
                &[0x31, 0x32, 0x33],
                vec![
                    ("pdfFileName", a("paper.pdf")),
                    ("pdfLayout", a("horizontal")),
                    ("pdfPageText", read),
                    ("pdfOrder", order),
                ],
            ),
        ),
        (
            0x34,
            pdf([200., 0.], &[0x35, 0x36], vec![("pdfOrder", bare)]),
        ),
        (
            0x37,
            pdf(
                [400., 0.],
                &[0x38, 0x39],
                vec![("pdfOrder", tree(vec![("removed", yes(&[0x38]))]))],
            ),
        ),
    ];
    canvas((vec![], blocks, vec![]), Default::default())
}

fn audio() -> Doc {
    let rect = [0., 0., 280., 64.];
    let source = |n| {
        let name = Any::from("a.mp3");
        a(Any::from(vec![
            media(n),
            "encoded".into(),
            "audio/mpeg".into(),
            name,
            3.75.into(),
        ]))
    };
    let key = |n: u8, id: u32| format!("{}/{}", format!("{n:02x}").repeat(32), name(id));
    let said = |start: f64, end: f64, s: &str| {
        tree(vec![
            ("start", a(start)),
            ("end", a(end)),
            ("text", plain(s)),
        ])
    };
    let captions = Tree(vec![
        (key(7, 2), said(1.5, 3., "world")),
        (key(7, 1), said(0., 1.5, "hello")),
        (key(8, 3), said(0., 1., "an earlier recording")),
        (key(7, 4), said(2., 1., "ends before it starts")),
    ]);
    let blocks = vec![
        (
            0x41,
            block(
                "audio",
                rect,
                vec![
                    ("audio_source", source(7)),
                    ("audioCaptions", captions),
                    ("creatorPeerId", a("laptop")),
                ],
            ),
        ),
        (
            0x42,
            block(
                "audio",
                rect,
                vec![
                    ("audio_source", source(9)),
                    ("audioCaptions", Tree(vec![])),
                    ("creatorPeerId", a("laptop")),
                    ("transcribingPeerId", a("phone")),
                ],
            ),
        ),
        (
            0x43,
            block(
                "audio",
                rect,
                vec![("audio_source", a(Any::from(vec![media(7)])))],
            ),
        ),
    ];
    canvas((vec![], blocks, vec![]), Default::default())
}

fn code_output() -> Doc {
    let rect = [700., 0., 360., 220.];
    let frame = page(
        [0., 0., 600., 400.],
        vec![node(
            1,
            "code",
            vec![("text", plain("1/0")), ("lang", a("python"))],
        )],
        vec![mark(1)],
        vec![],
    );
    let card = |fields| block("code_output", rect, fields);
    let link = || vec![("page", a(name(PAGE))), ("code", a(name(1)))];
    let saved = r#"{"language":"python","items":[{"kind":"line","stream":"stderr","text":"no"},{"kind":"display","data":{"text/plain":"1"},"metadata":{}}],"dropped":2,"result":{"exitCode":null,"durationMs":1234,"error":"failed","cancelled":true}}"#;
    let with = |mut fields: Vec<(&'static str, V)>, more| {
        fields.extend(more);
        card(fields)
    };
    let blocks = vec![
        (PAGE, frame),
        (0x41, card(link())),
        (
            0x42,
            with(link(), vec![("detached", a(true)), ("auto_size", a(false))]),
        ),
        (
            0x43,
            card(vec![
                ("saved", a(saved)),
                ("page", a("")),
                ("code", a("")),
                ("provenance", b(ids(&[v(PAGE), v(1)]))),
            ]),
        ),
        (0x44, card(vec![("saved", a(r#"{"later":1}"#))])),
        // Hidden: not JSON, and half a link.
        (0x45, card(vec![("saved", a("{"))])),
        (0x46, card(vec![("page", a(name(PAGE))), ("code", a(""))])),
    ];
    canvas((vec![], blocks, vec![]), Default::default())
}

fn anchored() -> Doc {
    let rect = [10., 10., 20., 20.];
    let hung = |label: &str, target| flag(rect, label, vec![("anchorTarget", target)]);
    let gap = [ids(&[v(0x51)]), floats(&[40.])].concat();
    let frame = page(
        [100., 100., 600., 400.],
        vec![para(1, "one"), para(2, "two")],
        vec![mark(1), mark(2)],
        vec![],
    );
    let blocks = vec![
        (PAGE, frame),
        (PDF, pdf([900., 100.], &[0x31], vec![])),
        (
            0x34,
            pdf(
                [0., 0.],
                &[0x35],
                vec![("anchorTarget", text_target(0, PAGE, 2, &[]))],
            ),
        ),
        (0x41, hung("in text", text_target(0, PAGE, 2, &[]))),
        (0x42, hung("with space", text_target(1, PAGE, 2, &[]))),
        (0x43, hung("behind", text_target(2, PAGE, 1, &[]))),
        (0x44, hung("shared gap", text_target(1 | 4, PAGE, 1, &gap))),
        (0x45, hung("on a PDF", pdf_target(PDF, 0x31))),
        (0x46, hung("on a PDF in the page", pdf_target(0x34, 0x35))),
        (0x47, hung("frame gone", text_target(0, 0x99, 1, &[]))),
        (0x48, hung("PDF page gone", pdf_target(PDF, 0x99))),
        (0x49, hung("unreadable", text_target(4, PAGE, 1, &gap))),
    ];
    canvas((vec![], blocks, vec![]), Default::default())
}

fn metadata() -> Doc {
    let doc = canvas(
        (vec![stored(0x11, line(0, 9))], vec![], vec![]),
        Default::default(),
    );
    let mut txn = doc.transact_mut();
    txn.apply_update(Update::decode_v1(SEED).unwrap()).unwrap();
    let layers = root(&txn, "layers");
    let meta = inner(&txn, &layers, "_metadata");
    let [style, colors] = ["style", "colors"].map(|k| inner(&txn, &meta, k));
    let own = |v: Vec<(&str, V)>| v.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    put(
        &mut txn,
        &style,
        own(vec![
            ("pattern", a("image")),
            ("backgroundMode", a("custom")),
            ("background", a("#102030")),
            ("patternMode", a("theme")),
            ("patternColor", a("#405060")),
            (
                "tile",
                a(Any::from(vec![media(7), 256.0.into(), 12.5.into()])),
            ),
        ]),
    );
    // The last three draw nothing: too short, and two keys that are not canonical.
    put(
        &mut txn,
        &colors,
        own(vec![
            ("9", b([1, 2, 3, 200])),
            ("127", b([4, 5, 6, 255])),
            ("10", b([1; 3])),
            ("+11", b([1; 4])),
            ("012", b([1; 4])),
        ]),
    );
    drop(txn);
    doc
}

fn widgets() -> Doc {
    let card = |fields| block("widget", [0., 0., 640., 416.], fields);
    let blocks = vec![
        (
            0x41,
            card(vec![
                (
                    "html",
                    a("<title>Zähler 数 🧮</title>\r\n<script>myelin.setState(1)</script>\n"),
                ),
                ("state", a(r#"{"pages":10,"é":[null]}"#)),
                ("auto_size", a(true)),
            ]),
        ),
        // Reads as an empty widget that never saved and follows its content.
        (0x42, card(vec![])),
        (
            0x43,
            card(vec![
                ("html", a("")),
                ("state", a(Any::Null)),
                ("auto_size", a(false)),
            ]),
        ),
        // Three strings a reader keeps apart from null: JSON null, no text at all, and not JSON.
        (0x44, card(vec![("html", a("null")), ("state", a("null"))])),
        (0x45, card(vec![("html", a("empty")), ("state", a(""))])),
        (0x46, card(vec![("html", a("broken")), ("state", a("{"))])),
        (
            0x47,
            card(vec![
                ("html", a(5.)),
                ("state", b([1, 2])),
                ("auto_size", a("no")),
                ("runtime", a("a later version's field")),
            ]),
        ),
        (
            0x48,
            card(vec![
                ("html", a("<p>stretched")),
                ("locked", a(true)),
                ("transformScale", b(floats(&[2., 0.5]))),
            ]),
        ),
    ];
    canvas((vec![], blocks, vec![]), Default::default())
}

fn pdf_scales() -> Doc {
    let target = |scales: &[f32]| {
        let numbers = floats(&[5., 6., scales[0], 105., 106., 20., 20.]);
        let more = floats(&scales[1..]);
        b([vec![2, 1], ids(&[v(PDF), v(0x31)]), numbers, more].concat())
    };
    let hung = |label: &str, target, fields: Vec<(&str, V)>| {
        let mut all = vec![("anchorTarget", target)];
        all.extend(fields);
        flag([10., 10., 20., 20.], label, all)
    };
    let stretched = vec![("transformScale", b(floats(&[2., 0.5])))];
    let own = vec![("transformScale", b(floats(&[-3., 1.])))];
    let blocks = vec![
        (PDF, pdf([0., 0.], &[0x31], stretched)),
        (0x41, hung("made on the plain PDF", target(&[1.]), vec![])),
        (0x42, hung("made on this one", target(&[2., 0.5]), vec![])),
        (0x43, hung("and mirrored itself", target(&[4., 0.25]), own)),
        (
            0x44,
            hung("equal, so not in this form", target(&[2., 2.]), vec![]),
        ),
        (0x45, hung("negative", target(&[2., -1.]), vec![])),
        (0x46, hung("too long", target(&[2., 0.5, 1.]), vec![])),
    ];
    canvas((vec![], blocks, vec![]), Default::default())
}

fn text_spots() -> Doc {
    let frame = page(
        [100., 100., 600., 400.],
        vec![para(1, "zwölf 数 words"), para(2, "")],
        vec![mark(1), mark(2)],
        vec![],
    );
    let doc = canvas((vec![], vec![(PAGE, frame)], vec![]), Default::default());
    let mut txn = doc.transact_mut();
    let blocks = lower(&txn, "blocks");
    let nodes = inner(&txn, &inner(&txn, &blocks, &name(PAGE)), "nodes");
    let position = |txn: &TransactionMut, node, at, assoc| {
        let Some(Out::YText(text)) = inner(txn, &nodes, &name(node)).get(txn, "text") else {
            unreachable!()
        };
        text.sticky_index(txn, at, assoc).unwrap().encode_v1()
    };
    // Before `w` of "words", the end of the same text, and the end of an empty one.
    let word = position(&txn, 1, 11, Assoc::After);
    let end = position(&txn, 1, 16, Assoc::After);
    let empty = position(&txn, 2, 0, Assoc::After);
    let before = position(&txn, 1, 11, Assoc::Before);
    let tail = |drop: f32, position: &[u8]| [floats(&[drop]), position.to_vec()].concat();
    let gap = [ids(&[v(0x51)]), floats(&[40.])].concat();
    let hung = [
        ("at a word", text_target(8, PAGE, 1, &tail(26., &word))),
        ("at the end", text_target(8, PAGE, 1, &tail(0., &end))),
        (
            "in an empty text",
            text_target(8, PAGE, 2, &tail(0., &empty)),
        ),
        (
            "with a shared gap",
            text_target(1 | 4 | 8, PAGE, 1, &[gap, tail(26., &word)].concat()),
        ),
        (
            "in another node's text",
            text_target(8, PAGE, 2, &tail(26., &word)),
        ),
        (
            "behind the node",
            text_target(2 | 8, PAGE, 1, &tail(26., &word)),
        ),
        ("unknown node", text_target(8, PAGE, 0, &tail(26., &word))),
        (
            "held from the left",
            text_target(8, PAGE, 1, &tail(26., &before)),
        ),
        (
            "not finite",
            text_target(8, PAGE, 1, &tail(f32::NAN, &word)),
        ),
        ("no position", text_target(8, PAGE, 1, &tail(26., &[]))),
        ("no flag", text_target(0, PAGE, 1, &tail(26., &word))),
    ];
    for (n, (label, target)) in (0x41..).zip(hung) {
        let block = flag([10., 10., 20., 20.], label, vec![("anchorTarget", target)]);
        put(&mut txn, &blocks, vec![(name(n), block)]);
    }
    let register = lower(&txn, "inkPlacement");
    let scaled = [floats(&[2.]), tail(26., &word)].concat();
    let ink = [
        in_text(32, 1, &[], &tail(26., &word)),
        in_text(4 | 32, 1, &[], &scaled),
        in_text(8 | 32, 1, &[], &tail(26., &word)),
        in_text(32, 0, &[], &tail(26., &word)),
    ];
    for (n, place) in (0x11..).zip(ink) {
        draw(&mut txn, stored(n, line(0, 1)));
        put(&mut txn, &register, vec![(name(n), b(place))]);
    }
    drop(txn);
    doc
}

/// What a peer changes in a document, as one update per step.
type Steps = Vec<Box<dyn Fn(&mut TransactionMut)>>;

fn lower(txn: &TransactionMut, map: &str) -> MapRef {
    inner(txn, &inner(txn, &root(txn, "buckets"), &name(LOWER)), map)
}
fn draw(txn: &mut TransactionMut, stroke: V) {
    let bucket = inner(txn, &root(txn, "buckets"), &name(LOWER));
    let Some(Out::YArray(strokes)) = bucket.get(txn, "strokes") else {
        unreachable!()
    };
    push(txn, &strokes, vec![stroke]);
}
/// A peer's first typing in the empty cell of table 2 of document 11: one text at clock 0 under a
/// client that every peer derives alike.
fn first_typing(txn: &mut TransactionMut) {
    let nodes = inner(
        txn,
        &inner(txn, &lower(txn, "blocks"), &name(PAGE)),
        "nodes",
    );
    let row = inner(
        txn,
        &inner(txn, &inner(txn, &nodes, &name(2)), "rowRecords"),
        &name(0xd5),
    );
    let BranchID::Nested(item) = AsRef::<Branch>::as_ref(&row).id() else {
        unreachable!()
    };
    let (parent, clock, column) = (item.client.get(), item.clock, name(0xc1));
    let hashed = [
        &b"myelin-cell"[..],
        &longs(&[parent]),
        &clock.to_le_bytes(),
        column.as_bytes(),
    ];
    let digest = Sha256::digest(hashed.concat());
    let mut client = u64::from_le_bytes(digest[..8].try_into().unwrap()) >> 11;
    let varint = |mut v: u64| {
        let mut out = Vec::new();
        while v > 127 {
            out.push(v as u8 | 128);
            v >>= 7;
        }
        out.push(v as u8);
        out
    };
    client = client.max(1);
    let update = [
        &[1, 1][..],
        &varint(client),
        &[0, 0x27, 0],
        &varint(parent),
        &varint(clock.into()),
        &[column.len() as u8],
        column.as_bytes(),
        &[2, 0],
    ];
    txn.apply_update(Update::decode_v1(&update.concat()).unwrap())
        .unwrap();
    let Some(Out::YText(text)) = row.get(txn, &column) else {
        unreachable!()
    };
    text.insert(txn, 0, "typed");
}

/// Name, the document it starts from, the steps, and the order in which they arrive.
fn deltas() -> Vec<(&'static str, fn() -> Doc, Steps, Vec<usize>)> {
    let append =
        |n: u32, y: i32| move |txn: &mut TransactionMut| draw(txn, stored(n, line(y, 4)));
    let edit = |txn: &mut TransactionMut| {
        let [offsets, colours] = ["strokeOffsets", "strokeColors"].map(|m| lower(txn, m));
        put(txn, &offsets, vec![(name(0x11), b(floats(&[4., -2.])))]);
        put(txn, &colours, vec![(name(0x11), a(6.))]);
    };
    let halve = |txn: &mut TransactionMut| {
        let entry = cut(&revision(0x14, &line(20, 1)), &[10, 20], &[(20, 0x24)], &[]);
        let cuts = lower(txn, "strokeCuts");
        put(txn, &cuts, vec![(name(0x9a), entry)]);
    };
    let attach = |txn: &mut TransactionMut| {
        draw(txn, stored(0x1f, line(0, 5)));
        let register = lower(txn, "inkPlacement");
        put(
            txn,
            &register,
            vec![(name(0x1f), b(in_text(0, 1, &[], &[])))],
        );
    };
    let delete = |txn: &mut TransactionMut| {
        let blocks = lower(txn, "blocks");
        blocks.remove(txn, &name(PAGE));
    };
    let widget = |key: &'static str, value: &'static str| {
        move |txn: &mut TransactionMut| {
            let blocks = lower(txn, "blocks");
            let card = inner(txn, &blocks, &name(0x41));
            put(txn, &card, vec![(key.to_owned(), a(value))]);
        }
    };
    let stretch = |txn: &mut TransactionMut| {
        let file = inner(txn, &lower(txn, "blocks"), &name(PDF));
        let scale = b(floats(&[0.5, 3.]));
        put(txn, &file, vec![("transformScale".to_owned(), scale)]);
    };
    let type_first = |txn: &mut TransactionMut| {
        let page = inner(txn, &lower(txn, "blocks"), &name(PAGE));
        let node = inner(txn, &inner(txn, &page, "nodes"), &name(1));
        let Some(Out::YText(text)) = node.get(txn, "text") else {
            unreachable!()
        };
        text.insert(txn, 0, "é ");
    };
    vec![
        (
            "03-append",
            bare_ink,
            vec![Box::new(append(0x31, 60)) as _],
            vec![0],
        ),
        ("03-properties", bare_ink, vec![Box::new(edit)], vec![0]),
        // The second needs the first.
        (
            "03-late",
            bare_ink,
            vec![Box::new(append(0x31, 60)), Box::new(append(0x32, 70))],
            vec![1, 0],
        ),
        ("06-cut", cuts, vec![Box::new(halve)], vec![0]),
        ("08-attach", text_ink, vec![Box::new(attach)], vec![0]),
        ("08-delete", text_ink, vec![Box::new(delete)], vec![0]),
        ("11-typing", tables, vec![Box::new(first_typing)], vec![0]),
        ("23-stretch", pdf_scales, vec![Box::new(stretch)], vec![0]),
        ("24-typing", text_spots, vec![Box::new(type_first)], vec![0]),
        (
            "22-widget",
            widgets,
            vec![
                Box::new(widget("state", "[1]")),
                Box::new(widget("html", "<p>rewritten</p>")),
            ],
            vec![1, 0],
        ),
    ]
}

/// The hand-authored files by name, each made from plain yrs calls and literal bytes.
fn authored() -> Vec<(String, Vec<u8>)> {
    let documents: [(&str, fn() -> Doc); 20] = [
        ("01-empty", empty),
        ("02-layers", layers),
        ("03-bare-ink", bare_ink),
        ("04-pen-ink", pen_ink),
        ("05-properties", properties),
        ("06-cuts", cuts),
        ("07-routes", routes),
        ("08-text-ink", text_ink),
        ("09-pdf-ink", pdf_ink),
        ("10-page-nodes", page_nodes),
        ("11-tables", tables),
        ("12-simple-blocks", simple_blocks),
        ("13-pdf", pdfs),
        ("14-audio", audio),
        ("15-code-output", code_output),
        ("16-anchored", anchored),
        ("17-metadata", metadata),
        ("22-widgets", widgets),
        ("23-pdf-scales", pdf_scales),
        ("24-text-spots", text_spots),
    ];
    let mut out: Vec<_> = documents
        .iter()
        .map(|(n, d)| (format!("{n}.myelin"), snapshot(&d())))
        .collect();
    for (name, base, steps, order) in deltas() {
        let base = snapshot(&base());
        let peer = Doc::with_client_id(300);
        let load = Update::decode_v1(&base[8..]).unwrap();
        peer.transact_mut().apply_update(load).unwrap();
        let updates: Vec<_> = steps
            .iter()
            .map(|step| {
                let before = peer.transact().state_vector();
                step(&mut peer.transact_mut());
                peer.transact().encode_state_as_update_v1(&before)
            })
            .collect();
        out.extend(
            order
                .iter()
                .enumerate()
                .map(|(i, at)| (format!("18-{name}.{}.delta", i + 1), updates[*at].clone())),
        );
    }
    out
}

/// Documents of the public editing API. Core draws random UUIDs, so they are made only once.
fn made_by_core() -> [(&'static str, Document); 3] {
    let mut seed = 7_u32;
    let mut pick = move |n: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as usize % n
    };
    let mut ink = Document::new();
    ink.add_layer();
    ink.add_layer();
    let (mut blocks, frames) = super::canvas_with_blocks();
    let (mut attached, targets) = super::canvas_with_blocks();
    for _ in 0..40 {
        super::edit_ink(&mut ink, &mut pick);
        super::edit_blocks(&mut blocks, frames, &mut pick);
        super::edit_attached(&mut attached, targets, &mut pick);
    }
    [
        ("19-core-ink", ink),
        ("20-core-blocks", blocks),
        ("21-core-attached", attached),
    ]
}

fn folder() -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "tests/fixtures/canvas-v1"]
        .iter()
        .collect()
}
fn writing() -> bool {
    std::env::var("GOLDEN").is_ok_and(|v| v == "write")
}
fn checked_in(end: &str) -> Vec<String> {
    let files = fs::read_dir(folder()).unwrap();
    let names = files.map(|f| f.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.filter(|n| n.ends_with(end)).collect();
    names.sort();
    names
}

fn reproduce() {
    let files = authored();
    for (once, again) in files.iter().zip(authored()) {
        assert!(*once == again, "{} differs on each run", again.0);
    }
    if writing() {
        fs::create_dir_all(folder()).unwrap();
        for (name, bytes) in &files {
            fs::write(folder().join(name), bytes).unwrap();
        }
        for (name, doc) in made_by_core() {
            let file = folder().join(format!("{name}.myelin"));
            if !file.exists() {
                fs::write(file, doc.encode()).unwrap();
            }
        }
    }
    for (name, bytes) in files {
        assert!(
            fs::read(folder().join(&name)).unwrap() == bytes,
            "{name} differs"
        );
    }
}

/// Checks one reading in both readers, live in core and after it saved the document again.
fn agrees(name: &str, bytes: &[u8], doc: &Document) -> Result<(), String> {
    let read = describe(&raw::read(bytes).unwrap());
    let file = folder().join(format!("{name}.txt"));
    if writing() {
        fs::write(&file, &read).unwrap();
    }
    let expected = fs::read_to_string(&file).map_err(|e| format!("{name}: {e}"))?;
    if read != expected {
        return Err(format!("{name}: the reader sees\n{read}"));
    }
    let reopened = Document::load(&doc.encode()).unwrap();
    for (which, d) in [("core", doc), ("core after saving", &reopened)] {
        let found = super::differences(d);
        if !found.is_empty() {
            return Err(format!("{name}, {which}: {}", found.join("\n")));
        }
        if describe(&raw::read(&d.encode()).unwrap()) != expected {
            return Err(format!("{name}, {which}: saved something else"));
        }
    }
    Ok(())
}

#[test]
fn golden_files_are_reproducible_and_read_as_reviewed_in_core_and_in_the_independent_reader() {
    reproduce();
    let found: Vec<_> = checked_in("")
        .into_iter()
        .map(|file| {
            let bytes = fs::read(folder().join(&file)).unwrap();
            let digest: String = Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            (file, digest)
        })
        .collect();
    let pinned = FILES.map(|(file, digest)| (file.to_owned(), digest.to_owned()));
    let changed = |a: &[(String, String)], b: &[(String, String)]| {
        let mut only = a.to_vec();
        only.retain(|file| !b.contains(file));
        only
    };
    assert!(
        found == pinned,
        "pinned but missing or different: {:?}\nfound instead: {:?}",
        changed(&pinned, &found),
        changed(&found, &pinned)
    );
    let mut wrong = Vec::new();
    for file in checked_in(".myelin") {
        let bytes = fs::read(folder().join(&file)).unwrap();
        let doc = Document::load(&bytes).unwrap();
        wrong.extend(agrees(file.strip_suffix(".myelin").unwrap(), &bytes, &doc).err());
    }
    for (name, base, _, order) in deltas() {
        let base = snapshot(&base());
        let mut doc = Document::load(&base).unwrap();
        let peer = raw::open(&base).unwrap();
        for i in 1..=order.len() {
            let update = fs::read(folder().join(format!("18-{name}.{i}.delta"))).unwrap();
            peer.transact_mut()
                .apply_update(Update::decode_v1(&update).unwrap())
                .unwrap();
            doc.session(Document::FORMAT)
                .unwrap()
                .apply_update(&update)
                .unwrap();
        }
        wrong.extend(agrees(&format!("18-{name}"), &snapshot(&peer), &doc).err());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}
