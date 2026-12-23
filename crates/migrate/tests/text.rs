mod common;

use common::*;
use migrate::{Report, What};
use myelin_core::{block::BlockKind, doc::Document};
use yrs::Any;

fn map<const N: usize>(entries: [(&str, Any); N]) -> Any {
    let map: std::collections::HashMap<String, Any> =
        entries.map(|(k, v)| (k.to_string(), v)).into();
    Any::Map(map.into())
}

fn list<const N: usize>(items: [Any; N]) -> Any {
    Any::Array(items.into())
}

fn text_box(fields: Vec<(&str, Any)>) -> (Document, Report) {
    convert(vec![element(1, 1, fields)])
}

fn text(doc: &Document) -> &str {
    match &block(doc, 1).kind {
        BlockKind::Text { text, .. } => text,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_scaled_box_wraps_wider_and_is_not_mirrored() {
    let (doc, _) = text_box(vec![
        ("offsetX", Any::from(10.)),
        ("offsetY", Any::from(20.)),
        ("scaleX", Any::from(-2.)),
        ("scaleY", Any::from(0.)),
        ("boxWidth", Any::from(100.)),
        ("boxHeight", Any::from(30.)),
        ("rotation", Any::from(1.)),
    ]);
    let block = block(&doc, 1);
    assert_eq!(block.rect, [10., 20., 200., 30.]);
    assert_eq!(block.transform.scale(), [1., 1.]);
    assert_eq!(block.transform.radians(), 1.);
}

#[test]
fn rich_text_wins_over_text_and_unreadable_rich_text_does_not() {
    let style = map([
        ("type", Any::from("textStyle")),
        (
            "attrs",
            map([("bold", Any::from(false)), ("fontSize", Any::from(12.5))]),
        ),
    ]);
    let run = map([
        ("type", Any::from("text")),
        ("text", Any::from("中😀")),
        ("marks", list([style])),
    ]);
    let rich = map([
        ("type", Any::from("doc")),
        (
            "content",
            list([run, map([("type", Any::from("hardBreak"))])]),
        ),
    ]);
    let (doc, report) = text_box(vec![("text", Any::from("stale")), ("richText", rich)]);
    assert_eq!(text(&doc), "中😀\n");
    assert!(report.notes.iter().any(|n| n.what == What::FontSize));

    let broken = map([
        ("type", Any::from("doc")),
        ("content", list([map([("type", Any::from("image"))])])),
    ]);
    let (doc, report) = text_box(vec![("text", Any::from("plain")), ("richText", broken)]);
    assert_eq!(text(&doc), "plain");
    assert!((report.notes.iter()).any(|n| n.what == What::Repaired("richText")));
}

#[test]
fn a_box_stored_without_a_height_fits_its_lines() {
    let (doc, report) = text_box(vec![
        ("text", Any::from("one\ntwo")),
        ("fontSize", Any::from(20.)),
        ("boxHeight", Any::from(0.)),
    ]);
    assert_eq!(block(&doc, 1).rect[3], 52.);
    assert_eq!(report.notes, []);
}

#[test]
fn the_later_of_two_elements_with_one_id_is_kept() {
    let with = |text: &str| element(1, 1, [("text", Any::from(text))]);
    let unknown = element(99, 1, []);
    let (doc, report) = common::convert(vec![with("earlier"), with("later"), unknown]);
    assert_eq!(text(&doc), "later");
    assert_eq!(report.notes.len(), 2);
}
