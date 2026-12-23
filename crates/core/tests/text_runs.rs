use std::collections::HashMap;
use yrs::{Any, Doc, ReadTxn, StateVector, Text, TextRef, Transact, types::Attrs};

fn start() -> (Doc, TextRef) {
    let doc = Doc::with_client_id(1);
    let text = doc.get_or_insert_text("text");
    let mut txn = doc.transact_mut();
    text.insert(&mut txn, 0, "plain bold plain");
    text.format(&mut txn, 6, 4, Attrs::from([("b".into(), true.into())]));
    drop(txn);
    (doc, text)
}

fn state(doc: &Doc) -> Vec<u8> {
    doc.transact()
        .encode_state_as_update_v1(&StateVector::default())
}

#[test]
fn runs_store_exactly_what_indexed_inserts_store() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut random = |below: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % below
    };
    for round in 0..500 {
        let runs: Vec<(Any, Attrs)> = (0..1 + random(12))
            .map(|_| {
                // A single key, because changes to several are stored in hash order.
                let attrs = match random(3) {
                    0 => Attrs::new(),
                    n => Attrs::from([("b".into(), Any::from(n == 1))]),
                };
                let value = match random(4) {
                    0 => Any::from(HashMap::from([("x".to_string(), Any::from(1))])),
                    n => Any::from("añ😀".repeat(n as usize - 1)),
                };
                (value, attrs)
            })
            .collect();
        let mut index = random(17) as u32;
        let ((one, a), (two, b)) = (start(), start());
        b.insert_runs(&mut two.transact_mut(), index, runs.clone());
        let mut txn = one.transact_mut();
        for (value, attrs) in runs {
            match value {
                Any::String(s) => {
                    a.insert_with_attributes(&mut txn, index, &s, attrs);
                    index += s.len() as u32;
                }
                embed => {
                    a.insert_embed_with_attributes(&mut txn, index, embed, attrs);
                    index += 1;
                }
            }
        }
        drop(txn);
        assert_eq!(state(&one), state(&two), "round {round}");
    }
}
