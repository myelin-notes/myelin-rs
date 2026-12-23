mod common;

use common::sync;
use myelin_core::{
    block::{BlockId, BlockKind, MAX_WIDGET_HTML, MAX_WIDGET_STATE, OutputEdit, Sizing},
    doc::{Document, ElementHandle, HistoryResult, LayerId},
};
use std::{collections::HashMap, sync::Arc};
use yrs::{
    Any, Doc, Map, MapRef, Out, ReadTxn, StateVector, Transact, Update,
    updates::decoder::Decode,
};

const HTML: &str = "<!doctype html>\r\n<title>Zähler 数 🧮</title>\n\t<script>myelin.setState({n: 1})</script>\u{0}\u{1} ";
const RECT: [f32; 4] = [10., 20., 640., 416.];

fn widget(html: &str, state: Option<&str>) -> BlockKind {
    BlockKind::Widget {
        html: html.into(),
        state: state.map(Into::into),
        sizing: Sizing::Automatic,
    }
}

fn with_widget(state: Option<&str>) -> (Document, LayerId, BlockId) {
    let mut d = Document::new();
    let layer = d.add_layer();
    let id = d.add_block(layer, RECT, widget(HTML, state)).unwrap();
    (d, layer, id)
}

fn read(d: &Document, id: BlockId) -> (Arc<str>, Option<Arc<str>>, Sizing) {
    let BlockKind::Widget {
        html,
        state,
        sizing,
    } = &d.find_block(id).unwrap().1.kind
    else {
        panic!("not a widget")
    };
    (html.clone(), state.clone(), *sizing)
}

fn state(d: &Document, id: BlockId) -> Option<Arc<str>> {
    read(d, id).1
}

fn set_html(d: &mut Document, id: BlockId, html: &str) {
    let (_, state, sizing) = read(d, id);
    let html = html.into();
    d.set_kind(
        id,
        BlockKind::Widget {
            html,
            state,
            sizing,
        },
    );
}

fn vector(d: &mut Document) -> StateVector {
    d.session(Document::FORMAT).unwrap().state_vector()
}

/// Another program's replica of `d`, and a block's stored record in it.
fn raw(d: &Document, layer: LayerId, id: BlockId) -> (Doc, MapRef) {
    let peer = Doc::new();
    peer.transact_mut()
        .apply_update(Update::decode_v1(&d.encode()[8..]).unwrap())
        .unwrap();
    let buckets = peer.get_or_insert_map("buckets");
    let txn = peer.transact();
    let child = |map: &MapRef, key: &str| match map.get(&txn, key) {
        Some(Out::YMap(map)) => map,
        _ => panic!("no {key}"),
    };
    let bucket = child(&buckets, &layer.to_string());
    let record = child(&child(&bucket, "blocks"), &id.to_string());
    drop(txn);
    (peer, record)
}

fn framed(peer: &Doc) -> Vec<u8> {
    let update = peer
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    [Document::FORMAT.as_slice(), &update].concat()
}

#[test]
fn source_and_state_are_kept_to_the_byte_and_null_empty_and_missing_state_stay_apart() {
    // A saved JSON null is a string, unlike never having saved.
    for stored in [
        None,
        Some("null"),
        Some("{}"),
        Some(r#"{"é":"🧮\ud800","n":1e400}"#),
    ] {
        let (d, _, id) = with_widget(stored);
        let loaded = Document::load(&d.encode()).unwrap();
        assert_eq!(&*read(&loaded, id).0, HTML);
        assert_eq!(state(&loaded, id).as_deref(), stored);
    }
}

#[test]
fn unreadable_fields_leave_a_usable_widget_and_survive_edits_to_others() {
    let (mut d, layer, id) = with_widget(None);
    let (peer, record) = raw(&d, layer, id);
    let mut txn = peer.transact_mut();
    record.insert(&mut txn, "state", "{ not JSON");
    record.insert(&mut txn, "runtime", "a later version's field");
    record.insert(&mut txn, "auto_size", "yes");
    drop(txn);
    d.apply_snapshot(&framed(&peer)).unwrap();

    // Anything stored as text is handed over as it is, and may stay while other fields change.
    assert_eq!(state(&d, id).as_deref(), Some("{ not JSON"));
    assert_eq!(read(&d, id).2, Sizing::Automatic);
    set_html(&mut d, id, "<p>fixed</p>");
    d.set_rect(&ElementHandle::Block(id), [0., 0., 300., 200.])
        .unwrap();
    let mut d = Document::load(&d.encode()).unwrap();
    assert_eq!(&*read(&d, id).0, "<p>fixed</p>");
    assert_eq!(state(&d, id).as_deref(), Some("{ not JSON"));

    let (peer, record) = raw(&d, layer, id);
    assert!(matches!(
        record.get(&peer.transact(), "runtime"),
        Some(Out::Any(Any::String(s))) if &*s == "a later version's field"
    ));
    let mut txn = peer.transact_mut();
    record.insert(&mut txn, "state", 5);
    record.remove(&mut txn, "html");
    drop(txn);
    d.apply_snapshot(&framed(&peer)).unwrap();
    assert_eq!(&*read(&d, id).0, "");
    assert_eq!(state(&d, id), None);
    assert!(d.set_widget_state(id, Some("[1]")));
    assert_eq!(state(&d, id).as_deref(), Some("[1]"));
}

#[test]
fn writers_stop_at_the_limits_and_at_text_that_is_not_json() {
    let (mut d, layer, id) = with_widget(Some("1"));
    let fill = |n| "é".repeat(n / 2);
    let full_state = format!("\"{}\"", fill(MAX_WIDGET_STATE - 2));
    set_html(&mut d, id, &fill(MAX_WIDGET_HTML));
    assert!(d.set_widget_state(id, Some(&full_state)));
    let nested = "[".repeat(5_000) + &"]".repeat(5_000);
    assert!(d.set_widget_state(id, Some(&nested)));
    assert!(d.set_widget_state(id, Some(&full_state)));

    let before = d.encode();
    set_html(&mut d, id, &fill(MAX_WIDGET_HTML + 2));
    for refused in ["", "{", "undefined", "1 2", &format!(" {full_state}")] {
        assert!(!d.set_widget_state(id, Some(refused)), "{refused:.9}");
        assert!(
            d.add_block(layer, RECT, widget("", Some(refused)))
                .is_none()
        );
    }
    let too_long = widget(&fill(MAX_WIDGET_HTML + 2), None);
    assert!(d.add_block(layer, RECT, too_long).is_none());
    assert_eq!(d.encode(), before);
    let loaded = Document::load(&before).unwrap();
    assert_eq!(read(&loaded, id).0.len(), MAX_WIDGET_HTML);
    assert_eq!(state(&loaded, id).as_deref(), Some(&*full_state));

    // A peer may hold more than a writer would store: it reads, copies and edits all the same.
    let (peer, record) = raw(&d, layer, id);
    let huge = fill(MAX_WIDGET_HTML * 2);
    record.insert(&mut peer.transact_mut(), "html", huge.as_str());
    d.apply_snapshot(&framed(&peer)).unwrap();
    let clip = d.copy_elements(&[ElementHandle::Block(id)], &HashMap::new());
    let [ElementHandle::Block(copy)] = d.paste_elements(&clip, layer, [5., 5.])[..] else {
        panic!()
    };
    assert_eq!(&*read(&d, copy).0, huge);
    let kind = BlockKind::Widget {
        html: huge.as_str().into(),
        state: Some("2".into()),
        sizing: Sizing::Automatic,
    };
    d.set_kind(id, kind);
    assert_eq!(state(&d, id).as_deref(), Some("2"));
}

#[test]
fn a_state_update_sends_the_state_alone_and_the_same_state_sends_nothing() {
    let (mut d, _, id) = with_widget(None);
    set_html(&mut d, id, &"x".repeat(100_000));
    let mut peer = Document::load(&d.encode()).unwrap();
    let seen = vector(&mut d);
    assert!(d.set_widget_state(id, Some(r#"{"value":59}"#)));
    let update = d.session(Document::FORMAT).unwrap().update_since(&seen);
    assert!(update.len() < 100, "{} bytes", update.len());
    peer.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    assert_eq!(state(&peer, id).as_deref(), Some(r#"{"value":59}"#));

    let seen = vector(&mut d);
    assert!(d.set_widget_state(id, Some(r#"{"value":59}"#)));
    assert_eq!(vector(&mut d), seen);
}

#[test]
fn concurrent_html_state_size_and_move_all_survive_and_one_state_wins() {
    let (mut a, _, id) = with_widget(Some("0"));
    let mut b = Document::load(&a.encode()).unwrap();
    set_html(&mut a, id, "<p>new</p>");
    assert!(a.set_widget_state(id, Some("1")));
    assert!(b.set_widget_state(id, Some("2")));
    b.set_output_rect(id, [5., 6., 700., 500.], OutputEdit::Resize);
    assert!(b.edit_block_transform(id, Some([1., 2.]), Some([2., 0.5]), Some(0.25)));
    sync(&mut a, &mut b);
    let won = state(&a, id);
    assert!(matches!(won.as_deref(), Some("1" | "2")));
    for d in [&a, &b, &Document::load(&b.encode()).unwrap()] {
        assert_eq!(
            read(d, id),
            ("<p>new</p>".into(), won.clone(), Sizing::Manual)
        );
        let block = d.find_block(id).unwrap().1;
        assert_eq!(block.rect, [5., 6., 700., 500.]);
        assert_eq!(block.transform.scale(), [2., 0.5]);
    }
}

#[test]
fn undo_covers_edits_and_never_takes_back_what_the_widget_saved() {
    let (mut d, _, id) = with_widget(Some("1"));
    d.enable_canvas_history();
    set_html(&mut d, id, "<p>two</p>");
    d.canvas_undo_boundary();
    assert!(d.set_widget_state(id, Some("2")));
    assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(
        (&*read(&d, id).0, state(&d, id).as_deref()),
        (HTML, Some("2"))
    );
    assert_eq!(d.replay_canvas_history(true), HistoryResult::Applied);
    assert_eq!(&*read(&d, id).0, "<p>two</p>");
    d.canvas_undo_boundary();

    d.remove_block(id);
    assert!(!d.set_widget_state(id, Some("3")));
    assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(state(&d, id).as_deref(), Some("2"));
    d.canvas_undo_boundary();

    // An editing command that replaces the state is an ordinary edit.
    d.set_kind(id, widget("<p>two</p>", None));
    assert_eq!(state(&d, id), None);
    assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(state(&d, id).as_deref(), Some("2"));
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(read(&loaded, id), read(&d, id));
}

#[test]
fn a_locked_widget_still_saves_its_state_but_cannot_be_edited() {
    let (mut d, layer, id) = with_widget(None);
    let lock = ElementHandle::Block(id);
    assert!(d.set_locked(&lock, true));
    set_html(&mut d, id, "");
    d.set_output_rect(id, [0.; 4], OutputEdit::Resize);
    d.remove_block(id);
    assert!(d.set_widget_state(id, Some("7")));
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(
        read(&loaded, id),
        (HTML.into(), Some("7".into()), Sizing::Automatic)
    );
    assert_eq!(loaded.find_block(id).unwrap().1.rect, RECT);
    assert!(loaded.is_locked(&lock));
    assert_eq!(loaded.find_block(id).unwrap().0, layer);
}

#[test]
fn a_copy_takes_the_state_with_it_and_then_lives_alone() {
    let (mut d, layer, id) = with_widget(Some("1"));
    d.set_output_rect(id, RECT, OutputEdit::Resize);
    let clip = d.copy_elements(&[ElementHandle::Block(id)], &HashMap::new());
    let [ElementHandle::Block(copy)] = d.paste_elements(&clip, layer, [5., 5.])[..] else {
        panic!()
    };
    assert_ne!(copy, id);
    assert_eq!(read(&d, copy), read(&d, id));
    assert!(d.set_widget_state(copy, Some("2")));
    let d = Document::load(&d.encode()).unwrap();
    assert_eq!(state(&d, id).as_deref(), Some("1"));
    assert_eq!(state(&d, copy).as_deref(), Some("2"));
}

#[test]
fn moving_between_layers_and_reordering_keep_the_widget_whole() {
    let (mut d, from, id) = with_widget(Some("1"));
    let to = d.add_layer();
    let above = d.add_block(to, RECT, widget("", None)).unwrap();
    let e = ElementHandle::Block(id);
    let whole = read(&d, id);
    assert!(d.move_to_layer(&e, to));
    let order = |d: &Document| {
        let shown = d.layers().iter().find(|l| l.id == to).unwrap();
        let runs = shown.paint_order().into_iter();
        runs.filter_map(|r| match r {
            myelin_core::doc::PaintRun::Block(id) => Some(id),
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    assert_eq!(order(&d), [above, id]);
    d.reorder(to, &[e], false);
    // The state is still saved into the record, which stayed in the first layer's bucket.
    d.remove_layer(from);
    assert!(d.set_widget_state(id, Some("2")));
    let d = Document::load(&d.encode()).unwrap();
    assert_eq!(order(&d), [id, above]);
    assert_eq!(read(&d, id), (whole.0, Some("2".into()), whole.2));
}
