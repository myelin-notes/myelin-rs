use myelin_core::{
    block::{BlockId, BlockKind, Layout, Page, Preset},
    doc::Document,
};
use yrs::{Any, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact};

fn page(d: &Document, id: BlockId) -> Page {
    match &d.find_block(id).unwrap().1.kind {
        BlockKind::Page(p) => p.clone(),
        k => panic!("{k:?}"),
    }
}

fn with_text(text: &str) -> Page {
    Page { text: text.into(), ..Page::preset(Preset::A4) }
}

fn pair() -> (Document, Document, BlockId) {
    let mut a = Document::new();
    let l = a.add_layer();
    let id = a.add_block(l, [0.0, 0.0, 794.0, 1123.0], BlockKind::Page(with_text("hello world"))).unwrap();
    let mut b = Document::new();
    b.apply_update(&a.encode()).unwrap();
    (a, b, id)
}

#[test]
fn local_edits_round_trip_through_encode() {
    let mut d = Document::new();
    let l = d.add_layer();
    let p = Page { layout: Layout::Continuous, page_numbers: true, name: "Notes".into(), ..with_text("héllo wörld") };
    let id = d.add_block(l, [1.0, 2.0, 794.0, 500.0], BlockKind::Page(p.clone())).unwrap();
    d.edit_page_text(id, 0..1, "J");
    d.edit_page_text(id, 3..4, "");
    d.edit_page_text(id, 10..10, "!");
    let want = page(&d, id);
    assert_eq!(want.text, "Jélo wör!ld");
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(page(&loaded, id), want);
    assert_eq!(Page { text: p.text.clone(), ..want }, p);
}

#[test]
fn edits_inside_a_char_or_out_of_range_are_ignored() {
    let mut d = Document::new();
    let l = d.add_layer();
    let id = d.add_block(l, [0.0; 4], BlockKind::Page(with_text("aé"))).unwrap();
    let rev = d.blocks_rev();
    d.edit_page_text(id, 2..3, "x");
    d.edit_page_text(id, 0..9, "x");
    assert_eq!((page(&d, id).text, d.blocks_rev()), ("aé".to_string(), rev));
}

#[test]
fn remote_text_edit_updates_cached_markdown() {
    let (mut a, mut b, id) = pair();
    let rev = b.blocks_rev();
    a.edit_page_text(id, 5..5, ",");
    b.apply_update(&a.encode()).unwrap();
    assert_eq!(page(&b, id).text, "hello, world");
    assert!(b.blocks_rev() > rev);
}

#[test]
fn concurrent_edits_converge() {
    let (mut a, mut b, id) = pair();
    a.edit_page_text(id, 0..5, "HELLO");
    b.edit_page_text(id, 11..11, "!!");
    b.edit_page_text(id, 0..0, "# ");
    let (ua, ub) = (a.encode(), b.encode());
    a.apply_update(&ub).unwrap();
    b.apply_update(&ua).unwrap();
    assert_eq!(page(&a, id).text, page(&b, id).text);
    assert_eq!(page(&a, id).text, "# HELLO world!!");
}

#[test]
fn set_kind_keeps_the_markdown() {
    let (mut a, _, id) = pair();
    a.set_kind(id, BlockKind::Page(Page { margin: 10.0, ..with_text("ignored") }));
    let p = page(&a, id);
    assert_eq!((p.margin, p.text.as_str()), (10.0, "hello world"));
    assert_eq!(page(&Document::load(&a.encode()).unwrap(), id), p);
}

#[test]
fn page_without_a_text_type_is_skipped() {
    let yd = Doc::new();
    let root = yd.get_or_insert_map("layers");
    {
        let mut txn = yd.transact_mut();
        let any = |a: Any| In::from(a);
        let layer = root.insert(&mut txn, "a-1", MapPrelim::default());
        let blocks = layer.insert(&mut txn, "blocks", MapPrelim::default());
        let fields = [("kind", "page".into()), ("x", 0.0.into()), ("y", 0.0.into()), ("w", 5.0.into()), ("h", 5.0.into()), ("page_h", 880.0.into()), ("text", "plain".into())];
        blocks.insert(&mut txn, "a-0", MapPrelim::from_iter(fields.map(|(k, v): (&str, Any)| (k.to_string(), any(v)))));
    }
    let d = Document::load(&yd.transact().encode_state_as_update_v1(&StateVector::default())).unwrap();
    assert!(d.blocks("a-1".parse().unwrap()).is_empty());
}

#[test]
fn undo_reverts_only_local_steps_and_never_remote_edits() {
    let (mut a, mut b, id) = pair();
    a.edit_page_text(id, 11..11, "!");
    a.page_undo_boundary(id);
    a.edit_page_text(id, 0..0, "# ");
    b.apply_update(&a.encode()).unwrap();
    b.edit_page_text(id, 2..7, "HELLO");
    a.apply_update(&b.encode()).unwrap();
    assert_eq!(page(&a, id).text, "# HELLO world!");
    assert!(a.page_undo(id, false));
    assert_eq!(page(&a, id).text, "HELLO world!");
    assert!(a.page_undo(id, false));
    assert_eq!(page(&a, id).text, "HELLO world");
    assert!(!a.page_undo(id, false));
    assert!(a.page_undo(id, true) && a.page_undo(id, true));
    assert_eq!(page(&a, id).text, "# HELLO world!");
    b.apply_update(&a.encode()).unwrap();
    assert_eq!(page(&b, id).text, "# HELLO world!");
}

#[test]
fn batched_edits_use_original_offsets_and_undo_as_one_step() {
    let (mut a, _, id) = pair();
    a.edit_page_texts(id, &[(0..0, "**"), (5..5, "**")]);
    assert_eq!(page(&a, id).text, "**hello** world");
    a.edit_page_texts(id, &[(0..4, "a"), (2..3, "b")]);
    assert_eq!(page(&a, id).text, "**hello** world", "overlapping batches are ignored");
    a.page_undo_boundary(id);
    a.edit_page_texts(id, &[(0..2, ""), (7..9, "")]);
    assert_eq!(page(&a, id).text, "hello world");
    a.page_undo(id, false);
    assert_eq!(page(&a, id).text, "**hello** world");
}

#[test]
fn anchors_follow_concurrent_edits() {
    let (mut a, mut b, id) = pair();
    let caret = a.page_anchor(id, 6, true).unwrap();
    let end = a.page_anchor(id, 11, false).unwrap();
    b.apply_update(&a.encode()).unwrap();
    b.edit_page_text(id, 0..0, ">>> ");
    b.edit_page_text(id, 9..9, "é");
    a.apply_update(&b.encode()).unwrap();
    assert_eq!(page(&a, id).text, ">>> helloé world");
    assert_eq!(a.page_resolve(id, &caret), Some(12));
    assert_eq!(a.page_resolve(id, &end), Some(17));
}

#[test]
fn setup_applies_paper_and_validates_margin() {
    let custom = Page { margin: 30.0, page_h: 500.0, ..Page::custom() };
    let (p, w) = custom.setup(Some(Preset::A4), 0.5, true).unwrap();
    assert_eq!((p.preset, p.page_h, p.margin, p.page_numbers, w), (Some(Preset::A4), 1123.0, 48.0, true, Some(794.0)));
    let (kept, w) = p.setup(None, 2.0, false).unwrap();
    assert_eq!((kept.preset, kept.page_h, kept.margin, w), (None, 1123.0, 192.0, None));
    for bad in [-0.1, 2.01, f32::NAN, f32::INFINITY] {
        assert!(custom.setup(None, bad, false).is_none(), "{bad}");
    }
    assert_eq!(custom.margin_for(Some(Preset::Letter)), 96.0);
    assert_eq!(p.margin_for(Some(Preset::Letter)), 48.0);
    assert_eq!(Page::clean_name("  \t "), "Page Frame");
    assert_eq!(Page::clean_name(" Notes "), "Notes");
}
