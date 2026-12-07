use myelin_core::{
    block::BlockKind,
    doc::{Document, ElementHandle},
    shape::Shape,
};
use yrs::{Any, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact};

fn shape(shape: Shape, filled: bool) -> BlockKind {
    BlockKind::Shape { shape, color: 3, size: 4.0, dashed: true, filled }
}

#[test]
fn round_trip_every_shape() {
    let mut d = Document::new();
    let l = d.add_layer();
    let shapes = [Shape::Line([[0.0, 1.0], [1.0, 0.25]]), Shape::Rect, Shape::Ellipse, Shape::Triangle([[0.5, 0.0], [1.0, 1.0], [0.0, 1.0]])];
    for s in shapes {
        d.add_block(l, [1.0, 2.0, 30.0, 40.0], shape(s, true)).unwrap();
    }
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(loaded.blocks(l), d.blocks(l));
    assert_eq!(loaded.blocks(l).len(), 4);
}

#[test]
fn malformed_shapes_are_skipped() {
    let yd = Doc::new();
    let root = yd.get_or_insert_map("layers");
    {
        let mut txn = yd.transact_mut();
        let layer = root.insert(&mut txn, "a-1", MapPrelim::default());
        let blocks = layer.insert(&mut txn, "blocks", MapPrelim::default());
        let buf = |n: usize, v: f32| Any::Buffer(std::iter::repeat_n(v, n).flat_map(f32::to_le_bytes).collect::<Vec<_>>().into());
        let mut add = |key: &str, name: &str, pts: Option<Any>, size: f64| {
            let mut f: Vec<(&str, Any)> = vec![("kind", "shape".into()), ("x", 0.0.into()), ("y", 0.0.into()), ("w", 9.0.into()), ("h", 9.0.into()), ("shape", name.into()), ("size", size.into())];
            f.extend(pts.map(|p| ("pts", p)));
            blocks.insert(&mut txn, key, MapPrelim::from_iter(f.into_iter().map(|(k, v)| (k.to_string(), In::from(v)))));
        };
        add("a-0", "line", Some(buf(4, 0.5)), 2.0);
        add("unknown", "star", None, 2.0);
        add("short-line", "line", Some(buf(2, 0.5)), 2.0);
        add("nan-line", "line", Some(buf(4, f32::NAN)), 2.0);
        add("rect-with-pts", "rect", Some(buf(4, 0.5)), 2.0);
        add("zero-size", "rect", None, 0.0);
    }
    let d = Document::load(&yd.transact().encode_state_as_update_v1(&StateVector::default())).unwrap();
    let ids: Vec<_> = d.blocks("a-1".parse().unwrap()).iter().map(|e| e.id.to_string()).collect();
    assert_eq!(ids, ["a-0"]);
}

#[test]
fn outline_shapes_hit_only_their_stroke() {
    let mut d = Document::new();
    let l = d.add_layer();
    let tri = Shape::Triangle([[0.5, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    let rects = [(Shape::Rect, [50.0, 50.0], [50.0, 0.0]), (Shape::Ellipse, [50.0, 50.0], [100.0, 50.0]), (tri, [50.0, 50.0], [50.0, 100.0])];
    for (s, centre, edge) in rects {
        let id = d.add_block(l, [0.0, 0.0, 100.0, 100.0], shape(s, false)).unwrap();
        let hit = |p| d.hit(p, 0.0, false, |_| true);
        assert_eq!(hit(edge), Some(ElementHandle::Block(id)), "{s:?} edge");
        assert_eq!(hit(centre), None, "{s:?} hollow centre");
        d.remove(&ElementHandle::Block(id));
    }
}

#[test]
fn filled_shape_hits_interior_but_not_line_or_outside() {
    let mut d = Document::new();
    let l = d.add_layer();
    let tri = d.add_block(l, [0.0, 0.0, 100.0, 100.0], shape(Shape::Triangle([[0.5, 0.0], [1.0, 1.0], [0.0, 1.0]]), true)).unwrap();
    let hit = |d: &Document, p| d.hit(p, 0.0, false, |_| true);
    assert_eq!(hit(&d, [50.0, 60.0]), Some(ElementHandle::Block(tri)));
    assert_eq!(hit(&d, [5.0, 10.0]), None, "bbox corner outside the triangle");
    d.remove(&ElementHandle::Block(tri));
    let line = d.add_block(l, [0.0, 0.0, 100.0, 100.0], shape(Shape::Line([[0.0, 0.0], [1.0, 1.0]]), true)).unwrap();
    assert_eq!(hit(&d, [50.0, 50.0]), Some(ElementHandle::Block(line)));
    assert_eq!(hit(&d, [90.0, 10.0]), None, "a line has no interior");
}

#[test]
fn horizontal_line_is_hittable_despite_zero_height() {
    let mut d = Document::new();
    let l = d.add_layer();
    let id = d.add_block(l, [0.0, 10.0, 100.0, 0.0], shape(Shape::Line([[0.0, 0.0], [1.0, 0.0]]), false)).unwrap();
    assert_eq!(d.hit([50.0, 11.0], 0.0, false, |_| true), Some(ElementHandle::Block(id)));
    assert_eq!(d.hit([50.0, 20.0], 0.0, false, |_| true), None);
}

#[test]
fn resizing_the_rect_rescales_geometry() {
    let s = Shape::Triangle([[0.5, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    assert_eq!(s.path([10.0, 20.0, 100.0, 50.0]), [[60.0, 20.0], [110.0, 70.0], [10.0, 70.0]]);
}
