#![allow(dead_code)]

use migrate::{Legacy, Media, Report};
use myelin_core::{
    block::{Block, Id},
    doc::Document,
};
use std::{collections::HashMap, io};
use yrs::{
    Any, Array, Doc, MapPrelim, OffsetKind, Options, ReadTxn, StateVector, Transact,
    TransactionMut,
};

#[derive(Default)]
pub struct Files(pub HashMap<String, Vec<u8>>);

impl Media for Files {
    fn read(&self, digest: &str) -> io::Result<Option<Vec<u8>>> {
        Ok(self.0.get(digest).cloned())
    }
}

pub fn uuid(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

pub fn id(n: u32) -> Id {
    uuid(n).parse().unwrap()
}

/// An element with the keys every Tauri element has, then `fields`.
pub fn element<'a>(
    kind: u8,
    n: u32,
    fields: impl IntoIterator<Item = (&'a str, Any)>,
) -> MapPrelim {
    let own = [
        ("type", Any::from(f64::from(kind))),
        ("uuid", Any::from(uuid(n))),
    ];
    MapPrelim::from_iter(own.into_iter().chain(fields))
}

/// A Tauri document with these elements, after `more` has edited it.
pub fn legacy(
    elements: Vec<MapPrelim>,
    more: impl FnOnce(&Doc, &mut TransactionMut),
) -> Vec<u8> {
    let doc = Doc::with_options(Options {
        offset_kind: OffsetKind::Utf16,
        ..Options::default()
    });
    let array = doc.get_or_insert_array("elements");
    let mut txn = doc.transact_mut();
    for element in elements {
        array.push_back(&mut txn, element);
    }
    more(&doc, &mut txn);
    txn.encode_state_as_update_v1(&StateVector::default())
}

pub fn convert_with(bytes: &[u8], files: &Files) -> (Document, Report) {
    let legacy = Legacy::open(Some(bytes), &[] as &[&[u8]]).unwrap();
    let done = migrate::convert(&legacy, files).unwrap();
    (Document::load(&done.bytes).unwrap(), done.report)
}

pub fn convert(elements: Vec<MapPrelim>) -> (Document, Report) {
    convert_with(&legacy(elements, |_, _| {}), &Files::default())
}

#[track_caller]
pub fn block(doc: &Document, n: u32) -> &Block {
    doc.find_block(id(n)).expect("converted").1
}

/// Converts and requires the validator to find nothing it cannot explain.
#[track_caller]
pub fn verified(elements: Vec<MapPrelim>, files: &Files) -> (Document, Report) {
    let legacy = Legacy::open(Some(&legacy(elements, |_, _| {})), &[] as &[&[u8]]).unwrap();
    let done = migrate::convert(&legacy, files).unwrap();
    let verdict = migrate::verify(&legacy, &done, files);
    assert!(verdict.passed(), "{verdict:?}");
    (Document::load(&done.bytes).unwrap(), done.report)
}
