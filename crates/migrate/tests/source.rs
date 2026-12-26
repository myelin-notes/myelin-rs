mod common;

use migrate::{Legacy, Refused, Revision};
use myelin_core::doc::Document;
use yrs::{
    Array, Doc, Map, ReadTxn, StateVector, Transact, WriteTxn, XmlFragment, XmlTextPrelim,
};

const NONE: &[&[u8]] = &[];

fn refused(base: &[u8]) -> Option<Refused> {
    Legacy::open(Some(base), NONE).err()
}

fn root(name: &str) -> Vec<u8> {
    let doc = Doc::new();
    let map = doc.get_or_insert_map(name);
    let mut txn = doc.transact_mut();
    map.insert(&mut txn, "key", 1.0);
    txn.encode_state_as_update_v1(&StateVector::default())
}

/// A base and a later edit that needs it.
fn edits() -> (Vec<u8>, Vec<u8>) {
    let doc = Doc::new();
    let map = doc.get_or_insert_map("canvasStyle");
    map.insert(&mut doc.transact_mut(), "pattern", "grid");
    let base = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    let seen = doc.transact().state_vector();
    map.insert(&mut doc.transact_mut(), "pattern", "dots");
    let delta = doc.transact().encode_state_as_update_v1(&seen);
    (base, delta)
}

#[test]
fn only_a_complete_legacy_document_opens() {
    let whole = common::legacy(vec![common::element(0, 1, [])], |_, _| {});
    assert_eq!(refused(&whole), None);
    // What Tauri writes for a new file, and an empty Yjs document.
    assert_eq!(refused(b""), None);
    assert_eq!(refused(&[0, 0]), None);
    assert_eq!(
        Legacy::open(None, NONE).err(),
        Some(Refused::Missing),
        "a missing file is not an empty one"
    );
    for end in 1..whole.len() {
        assert_eq!(refused(&whole[..end]), Some(Refused::Damaged), "{end}");
    }
    assert_eq!(refused(&[0; 16]), Some(Refused::Damaged));
    assert_eq!(
        refused(&[&whole[..], b"x"].concat()),
        Some(Refused::Damaged)
    );
    assert_eq!(refused(&root("layers")), Some(Refused::Unmarked));
    assert_eq!(refused(&root("other")), Some(Refused::UnknownContent));
}

#[test]
fn edits_apply_in_any_order_and_a_gap_refuses() {
    let (base, delta) = edits();
    let empty = Vec::new();
    let merged = Legacy::open(Some(&base), &[&delta, &empty]).unwrap();
    let reordered = Legacy::open(Some(b""), &[&delta, &base]).unwrap();
    assert_eq!(merged.revision(), reordered.revision());
    assert_eq!(
        Legacy::open(Some(b""), &[&delta]).err(),
        Some(Refused::Incomplete)
    );
}

#[test]
fn version_one_files_are_recognised() {
    let done = Document::new().encode();
    assert_eq!(refused(&done), Some(Refused::AlreadyMigrated));
    assert_eq!(
        Legacy::open(Some(&done), &[edits().1]).err(),
        Some(Refused::Mixed),
        "legacy edits beside a converted file would be dropped"
    );
    assert_eq!(refused(&done[..8]), Some(Refused::Damaged));
    assert_eq!(
        refused(b"MYELIN\x02\x01"),
        Some(Refused::UnsupportedVersion)
    );
}

#[test]
fn a_stored_revision_tells_the_same_history_from_another() {
    let (base, delta) = edits();
    let old = Legacy::open(Some(&base), NONE).unwrap();
    let new = Legacy::open(Some(&base), &[delta]).unwrap();
    let stored = Revision::decode(&old.revision().encode()).unwrap();
    let again = Legacy::open(Some(&old.encode()), NONE).unwrap();
    assert_eq!(stored, again.revision());
    assert_ne!(stored, new.revision());
}

#[test]
fn a_gap_that_nothing_waits_for_refuses_too() {
    let doc = Doc::new();
    let elements = doc.get_or_insert_array("elements");
    let mut steps = Vec::new();
    for (at, n) in [(0, 1), (0, 2), (2, 3)] {
        let seen = doc.transact().state_vector();
        elements.insert(&mut doc.transact_mut(), at, common::element(0, n, []));
        steps.push(doc.transact().encode_state_as_update_v1(&seen));
    }
    // The third edit does not depend on the lost second one, so it applies without it.
    assert_eq!(
        Legacy::open(Some(&steps[0]), &[&steps[2]]).err(),
        Some(Refused::Incomplete)
    );
    assert!(Legacy::open(Some(&steps[0]), &[&steps[2], &steps[1]]).is_ok());
}

#[test]
fn content_that_no_reader_would_see_is_not_an_empty_document() {
    assert_eq!(refused(&root("elements")), Some(Refused::UnknownContent));
    let doc = Doc::new();
    doc.get_or_insert_array("canvasStyle")
        .push_back(&mut doc.transact_mut(), 1.0);
    let listed = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    assert_eq!(refused(&listed), Some(Refused::UnknownContent));

    let orphan = common::legacy(vec![], |_, txn| {
        let name = format!("pf-{}", common::uuid(1));
        let text = txn.get_or_insert_xml_fragment(name);
        text.push_back(txn, XmlTextPrelim::new("left behind"));
    });
    let (_, report) = common::convert_with(&orphan, &common::Files::default());
    assert_eq!(report.notes.len(), 1);
}

#[test]
fn values_nested_too_deeply_are_damage_not_a_crash() {
    let nested = |depth: usize| {
        // One map entry whose value is `depth` arrays, each holding the next.
        let mut bytes = vec![1, 1, 1, 0, 0x28, 1, 11];
        bytes.extend(b"canvasStyle\x01k\x01");
        bytes.extend([117, 1].repeat(depth));
        bytes.extend([126, 0]);
        bytes
    };
    assert_eq!(refused(&nested(50)), None);
    assert_eq!(refused(&nested(200_000)), Some(Refused::Damaged));
}
