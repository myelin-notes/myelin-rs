mod common;

use common::{new_page, page};
use myelin_core::{block::Id, doc::Document};

const KEY: &str = "00112233-4455-4677-8899-aabbccddeeff";

#[test]
fn uuid_keys_use_one_spelling_and_network_byte_order() {
    let id = Id::from_u128(0x00112233_4455_4677_8899_aabbccddeeff);
    assert_eq!(
        id.as_bytes(),
        &[
            0, 17, 34, 51, 68, 85, 70, 119, 136, 153, 170, 187, 204, 221, 238, 255
        ]
    );
    assert_eq!(KEY.parse(), Ok(id));
    assert_eq!(id.to_string(), KEY);
    for invalid in [
        "abc-7",
        "00000000-0000-0000-0000-000000000000",
        "00112233-4455-4677-8899-AABBCCDDEEFF",
        "00112233445546778899aabbccddeeff",
        "{00112233-4455-4677-8899-aabbccddeeff}",
        "00112233-4455-4677-8899-aabbccddeef",
        "00112233-4455-4677-8899-aabbccddeefg",
        "00112233-4455-4677-8899-aabbccddeeff ",
    ] {
        assert!(invalid.parse::<Id>().is_err(), "{invalid}");
    }
}

#[test]
fn page_and_node_ids_survive_reload_and_concurrent_edits() {
    let (mut a, frame) = new_page(&["hello", "hello"]);
    let layer = a.layers()[0].id;
    let ids = |doc: &Document| {
        page(doc, frame)
            .nodes
            .into_iter()
            .map(|n| n.id)
            .collect::<Vec<_>>()
    };
    let original = ids(&a);
    assert_ne!(original[0], original[1]);
    let mut b = Document::load(&a.encode()).unwrap();
    a.set_visible(layer, false);
    let other = b.add_layer();
    assert_ne!(other, layer);
    common::sync(&mut a, &mut b);
    for doc in [a, b] {
        let reopened = Document::load(&doc.encode()).unwrap();
        assert!(
            reopened
                .layers()
                .iter()
                .any(|l| l.id == layer && !l.visible)
        );
        assert!(reopened.layers().iter().any(|l| l.id == other));
        assert_eq!(ids(&reopened), original);
    }
}

#[test]
fn concurrent_insertions_keep_local_order_and_converge_on_ties() {
    use myelin_core::block::BlockKind;
    let mut a = Document::new();
    let layer = a.add_layer();
    let add = |d: &mut Document| {
        d.add_block(
            layer,
            [0.0; 4],
            BlockKind::Latex {
                src: "x".into(),
                color: 1,
            },
        )
        .unwrap()
    };
    let mut expected: Vec<_> = (0..16).map(|_| add(&mut a)).collect();
    let mut b = Document::load(&a.encode()).unwrap();
    let mut concurrent = [add(&mut a), add(&mut b)];
    concurrent.sort();
    expected.extend(concurrent);
    common::sync(&mut a, &mut b);
    for d in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        assert_eq!(
            d.blocks(layer).iter().map(|b| b.id).collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn generated_stroke_ids_are_binary_v4_and_follow_index_shifts() {
    use myelin_core::stroke;
    let mut a = Document::new();
    let layer = a.add_layer();
    let samples = stroke::pack_stroke(&[[1., 1., 1.], [2., 2., 1.]], 2);
    let mut ids = std::collections::HashSet::new();
    for i in 0..1024 {
        a.add_stroke(layer, &samples);
        let id = a.stroke_id(layer, i).unwrap();
        assert_eq!(id.as_bytes()[6] >> 4, 4);
        assert_eq!(id.as_bytes()[8] >> 6, 2);
        assert!(ids.insert(id));
    }
    let last = a.stroke_id(layer, 1023).unwrap();
    let mut other = Document::load(&a.encode()).unwrap();
    a.remove_stroke(layer, 0);
    other.apply_snapshot(&a.encode()).unwrap();
    assert_eq!(other.stroke_id(layer, 1022), Some(last));
    assert!(other.stroke_id(layer, 1023).is_none());
    assert!(
        other
            .encode()
            .windows(16)
            .any(|bytes| bytes == last.as_bytes())
    );
}

#[test]
fn mixed_remote_batch_matches_a_fresh_projection() {
    use myelin_core::block::BlockKind;
    let mut a = Document::new();
    let layer = a.add_layer();
    let formula = |i: usize| BlockKind::Latex {
        src: i.to_string(),
        color: 0,
    };
    let ids: Vec<_> = (0..256)
        .map(|i| a.add_block(layer, [0.; 4], formula(i)).unwrap())
        .collect();
    let mut b = Document::load(&a.encode()).unwrap();
    let base = b.session(Document::FORMAT).unwrap().state_vector();
    for (i, id) in ids.into_iter().enumerate() {
        match i % 3 {
            0 => a.remove_block(id),
            1 => a.set_kind(id, formula(i + 256)),
            _ => {
                a.add_block(layer, [0.; 4], formula(i + 512)).unwrap();
            }
        }
    }
    let delta = a.session(Document::FORMAT).unwrap().update_since(&base);
    b.session(Document::FORMAT)
        .unwrap()
        .apply_update(&delta)
        .unwrap();
    assert_eq!(b.blocks(layer), a.blocks(layer));
    assert_eq!(
        b.blocks(layer),
        Document::load(&b.encode()).unwrap().blocks(layer)
    );
}
