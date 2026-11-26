use myelin_core::{
    canvas::{Canvas, Phase, Selection, Tool},
    doc::Document,
    element::{ElementId, ElementKind},
};
use yrs::{Any, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact};

fn text(s: &str) -> ElementKind {
    ElementKind::Text { text: s.into(), size: 24.0, color: 2 }
}

fn latex() -> ElementKind {
    ElementKind::Latex { src: "x^2".into(), color: 0 }
}

#[test]
fn round_trip_all_kinds() {
    let mut d = Document::new();
    let l = d.add_layer();
    let pdf = ElementKind::Pdf { blob: "b-1".into(), pages: vec![[612.0, 792.0], [595.0, 842.0]] };
    let ids = [
        d.add_element(&l, [1.0, 2.0, 30.0, 4.0], text("hi")).unwrap(),
        d.add_element(&l, [5.0, 6.0, 70.0, 8.0], latex()).unwrap(),
        d.add_element(&l, [9.0, 10.0, 110.0, 12.0], pdf.clone()).unwrap(),
    ];
    d.set_kind(ids[0], text("edited"));
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(loaded.elements(&l), d.elements(&l));
    assert_eq!(loaded.elements(&l).iter().map(|e| e.id).collect::<Vec<_>>(), ids);
    assert_eq!(loaded.elements(&l)[0].kind, text("edited"));
    assert_eq!(loaded.elements(&l)[2].kind, pdf);
}

#[test]
fn loaded_doc_adds_above_existing_elements() {
    let mut d = Document::new();
    let l = d.add_layer();
    d.add_element(&l, [0.0; 4], text("a"));
    let mut loaded = Document::load(&d.encode()).unwrap();
    let b = loaded.add_element(&l, [0.0; 4], text("b")).unwrap();
    assert_eq!(loaded.elements(&l).last().unwrap().id, b);
    let again = Document::load(&loaded.encode()).unwrap();
    assert_eq!(again.elements(&l).last().unwrap().id, b);
}

#[test]
fn removing_layer_drops_elements() {
    let mut d = Document::new();
    let (a, b) = (d.add_layer(), d.add_layer());
    let ea = d.add_element(&a, [0.0; 4], text("a")).unwrap();
    d.add_element(&b, [0.0; 4], text("b"));
    d.remove_layer(&a);
    assert!(d.find_element(ea).is_none());
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(loaded.layers().iter().map(|l| loaded.elements(&l.id).len()).sum::<usize>(), 1);
}

#[test]
fn malformed_elements_are_skipped() {
    let yd = Doc::new();
    let root = yd.get_or_insert_map("layers");
    {
        let mut txn = yd.transact_mut();
        let any = |a: Any| In::from(a);
        let el = |fields: &[(&str, Any)]| MapPrelim::from_iter(fields.iter().map(|(k, v)| (k.to_string(), any(v.clone()))));
        let good = [("kind", "latex".into()), ("x", 1.0.into()), ("y", 1.0.into()), ("w", 5.0.into()), ("h", 5.0.into()), ("src", "a".into())];
        let layer = root.insert(&mut txn, "L", MapPrelim::default());
        let elements = layer.insert(&mut txn, "elements", MapPrelim::default());
        elements.insert(&mut txn, "a-0", el(&good));
        elements.insert(&mut txn, "unknown-kind", el(&[("kind", "video".into()), ("x", 0.0.into())]));
        elements.insert(&mut txn, "nan", el(&[("kind", "latex".into()), ("x", f64::NAN.into()), ("y", 0.0.into()), ("w", 1.0.into()), ("h", 1.0.into()), ("src", "".into())]));
        elements.insert(&mut txn, "neg", el(&[("kind", "latex".into()), ("x", 0.0.into()), ("y", 0.0.into()), ("w", (-1.0).into()), ("h", 1.0.into()), ("src", "".into())]));
        elements.insert(&mut txn, "bad-pdf", el(&[("kind", "pdf".into()), ("x", 0.0.into()), ("y", 0.0.into()), ("w", 1.0.into()), ("h", 1.0.into()), ("blob", "b".into()), ("pages", Any::Buffer(vec![0u8; 5].into()))]));
        elements.insert(&mut txn, "not-a-map", In::from(Any::from(3.0)));
    }
    let bytes = yd.transact().encode_state_as_update_v1(&StateVector::default());
    let d = Document::load(&bytes).unwrap();
    let ids: Vec<_> = d.elements("L").iter().map(|e| e.id.to_string()).collect();
    assert_eq!(ids, ["a-0"]);
}

fn drag(c: &mut Canvas, from: [f32; 2], to: [f32; 2]) {
    c.pointer(1, Phase::Started, from, 0.5, false);
    c.pointer(1, Phase::Moved, to, 0.5, false);
}

#[test]
fn drag_is_transient_until_release() {
    let mut c = Canvas::new();
    let l = c.doc.add_layer();
    let id = c.doc.add_element(&l, [10.0, 10.0, 100.0, 50.0], text("a")).unwrap();
    c.set_tool(Tool::Select);
    let before = c.doc.encode();
    drag(&mut c, [20.0, 20.0], [70.0, 45.0]);
    let e = c.doc.find_element(id).unwrap().1.clone();
    assert_eq!(e.rect, [10.0, 10.0, 100.0, 50.0]);
    assert_eq!(c.element_rect(&e), [60.0, 35.0, 100.0, 50.0]);
    assert_eq!(c.doc.encode(), before);
    c.pointer(1, Phase::Ended, [70.0, 45.0], 0.5, false);
    assert_eq!(c.doc.find_element(id).unwrap().1.rect, [60.0, 35.0, 100.0, 50.0]);

    drag(&mut c, [70.0, 45.0], [500.0, 500.0]);
    c.pointer(1, Phase::Cancelled, [500.0, 500.0], 0.5, false);
    assert_eq!(c.doc.find_element(id).unwrap().1.rect, [60.0, 35.0, 100.0, 50.0]);
}

#[test]
fn resize_handle_scales_by_kind() {
    let mut c = Canvas::new();
    let l = c.doc.add_layer();
    let t = c.doc.add_element(&l, [0.0, 0.0, 100.0, 40.0], text("a")).unwrap();
    let x = c.doc.add_element(&l, [500.0, 0.0, 100.0, 40.0], latex()).unwrap();
    c.set_tool(Tool::Select);
    for (id, corner, to) in [(&t, [100.0, 40.0], [150.0, 90.0]), (&x, [600.0, 40.0], [700.0, 50.0])] {
        c.pointer(1, Phase::Started, [corner[0] - 20.0, corner[1] - 10.0], 0.5, false);
        c.pointer(1, Phase::Ended, [corner[0] - 20.0, corner[1] - 10.0], 0.5, false);
        assert_eq!(c.selected, Some(Selection::Element(*id)));
        drag(&mut c, corner, to);
        c.pointer(1, Phase::Ended, to, 0.5, false);
    }
    assert_eq!(c.doc.find_element(t).unwrap().1.rect, [0.0, 0.0, 150.0, 40.0]);
    let r = c.doc.find_element(x).unwrap().1.rect;
    assert_eq!(r[2] / r[3], 100.0 / 40.0);
    assert_eq!(r[2], 200.0);
}

#[test]
fn hit_test_picks_topmost_visible() {
    let mut c = Canvas::new();
    let (lo, hi) = (c.doc.add_layer(), c.doc.add_layer());
    let a = c.doc.add_element(&lo, [0.0, 0.0, 50.0, 50.0], text("a")).unwrap();
    let b = c.doc.add_element(&lo, [0.0, 0.0, 50.0, 50.0], text("b")).unwrap();
    let top = c.doc.add_element(&hi, [0.0, 0.0, 20.0, 20.0], latex()).unwrap();
    let p = [10.0, 10.0];
    assert_eq!(c.hit_test(p, |_| true), Some(top));
    assert_eq!(c.hit_test([30.0, 30.0], |_| true), Some(b));
    assert_eq!(c.hit_test(p, |k| matches!(k, ElementKind::Text { .. })), Some(b));
    c.doc.set_visible(&hi, false);
    assert_eq!(c.hit_test(p, |_| true), Some(b));
    c.doc.remove_element(b);
    assert_eq!(c.hit_test(p, |_| true), Some(a));
}

#[test]
fn text_tool_taps_create_and_reuse_but_drags_do_not() {
    let mut c = Canvas::new();
    c.set_tool(Tool::Text);
    c.pointer(1, Phase::Started, [100.0, 100.0], 0.5, false);
    c.pointer(1, Phase::Moved, [200.0, 100.0], 0.5, false);
    c.pointer(1, Phase::Ended, [200.0, 100.0], 0.5, false);
    assert!(c.doc.layers().iter().all(|l| c.doc.elements(&l.id).is_empty()));
    for _ in 0..2 {
        c.pointer(1, Phase::Started, [100.0, 100.0], 0.5, false);
        c.pointer(1, Phase::Ended, [100.0, 100.0], 0.5, false);
    }
    let l = c.doc.layers()[0].id.clone();
    assert_eq!(c.doc.elements(&l).len(), 1);
    assert_eq!(c.editing.map(Selection::Element), c.selected);
    assert!(c.editing.is_some());
}

#[test]
fn element_key_round_trips_and_rejects_malformed() {
    let id = ElementId { counter: 7, client: 0xabc };
    assert_eq!(id.to_string(), "abc-7");
    assert_eq!("abc-7".parse(), Ok(id));
    for bad in ["zz-1", "abc", "1-x", "01-5", "1-", "-1"] {
        assert!(bad.parse::<ElementId>().is_err(), "{bad}");
    }
}
