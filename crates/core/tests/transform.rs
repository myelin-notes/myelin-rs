use myelin_core::transform::Transform;
use std::f32::consts::FRAC_PI_2;

fn near<const N: usize>(actual: [f32; N], expected: [f32; N]) {
    for (a, b) in actual.into_iter().zip(expected) {
        assert!((a - b).abs() < 1e-4, "{actual:?} != {expected:?}");
    }
}

#[test]
fn signed_scale_rotation_and_translation_share_the_same_world_mapping() {
    let t = Transform::new([10., 20.], [-2., 3.], FRAC_PI_2).unwrap();
    near(t.to_world([2., 1.]).unwrap(), [7., 16.]);
    near(t.to_local([7., 16.]).unwrap(), [2., 1.]);
    near(
        t.world_bounds([0., 0., 2., 1.]).unwrap(),
        [7., 16., 10., 20.],
    );
}

#[test]
fn degenerate_transforms_keep_bounds_and_refuse_inverse_hits() {
    let t = Transform::new([10., 20.], [-0., 2.], 0.).unwrap();
    assert!(t.scale()[0].is_sign_negative());
    assert_eq!(t.to_local([10., 22.]), None);
    assert_eq!(t.world_bounds([0., 0., 2., 1.]), Some([10., 20., 10., 22.]));

    assert!(Transform::new([0., 0.], [1., 1.], f32::NAN).is_none());
    assert!(
        Transform::new([0., 0.], [f32::MAX, 1.], 0.)
            .unwrap()
            .world_bounds([0., 0., 2., 1.])
            .is_none()
    );
}

#[test]
fn block_transform_fields_merge_without_changing_layout_extents() {
    use myelin_core::{
        block::BlockKind,
        doc::{Document, ElementHandle},
    };

    let mut left = Document::new();
    let layer = left.add_layer();
    let rect = [20., 30., 40., 60.];
    let id = left
        .add_block(
            layer,
            rect,
            BlockKind::Text {
                text: "label".into(),
                size: 14.,
                color: 0,
            },
        )
        .unwrap();
    let mut right = Document::load(&left.encode()).unwrap();
    assert!(left.edit_block_transform(id, Some([12., -5.]), None, None));
    let radians = std::f32::consts::FRAC_PI_2;
    assert!(right.edit_block_transform(id, None, Some([-2., 3.]), Some(radians)));
    let original = left.encode();
    left.apply_snapshot(&right.encode()).unwrap();
    right.apply_snapshot(&original).unwrap();
    let reopened = Document::load(&left.encode()).unwrap();
    for doc in [&left, &right, &reopened] {
        let block = doc.find_block(id).unwrap().1;
        assert_eq!(block.rect, rect);
        assert_eq!(
            block.transform,
            Transform::new([12., -5.], [-2., 3.], radians).unwrap()
        );
        let [x, y, w, h] = block.visual_bounds().unwrap();
        assert!((x + 148.).abs() < 0.01 && (y + 55.).abs() < 0.01);
        assert!((w - 180.).abs() < 0.01 && (h - 80.).abs() < 0.01);
        let transform = block.world_transform().unwrap();
        let local = transform
            .to_local(transform.to_world([20., 35.]).unwrap())
            .unwrap();
        assert!((local[0] - 20.).abs() < 0.001 && (local[1] - 35.).abs() < 0.001);
    }
    assert!(left.set_locked(&ElementHandle::Block(id), true));
    assert!(!left.edit_block_transform(id, Some([0., 0.]), None, None));
}

#[test]
fn persisted_garbage_reads_as_untransformed_and_leaves_neighbours_alone() {
    use myelin_core::{
        block::BlockKind,
        doc::{Document, ElementHandle},
    };
    use yrs::{
        Any, Doc, Map, MapRef, Out, ReadTxn, StateVector, Transact, updates::decoder::Decode,
    };

    fn find(txn: &impl ReadTxn, map: &MapRef) -> Option<MapRef> {
        if map.contains_key(txn, "transformRotation") {
            return Some(map.clone());
        }
        map.iter(txn).find_map(|(_, v)| match v {
            Out::YMap(m) => find(txn, &m),
            _ => None,
        })
    }

    let mut doc = Document::new();
    let layer = doc.add_layer();
    let kind = BlockKind::Text {
        text: "a".into(),
        size: 14.,
        color: 0,
    };
    let bad = doc
        .add_block(layer, [0., 0., 40., 20.], kind.clone())
        .unwrap();
    let good = doc.add_block(layer, [100., 0., 40., 20.], kind).unwrap();
    doc.edit_block_transform(bad, None, None, Some(1.));

    let raw = Doc::new();
    let buckets = raw.get_or_insert_map("buckets");
    let state = doc
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&StateVector::default());
    raw.transact_mut()
        .apply_update(yrs::Update::decode_v1(&state).unwrap())
        .unwrap();
    for value in [
        Any::from(f64::NAN),
        Any::from(f64::MAX),
        Any::from("sideways"),
    ] {
        let before = raw.transact().state_vector();
        {
            let mut txn = raw.transact_mut();
            let record = find(&txn, &buckets).unwrap();
            record.insert(&mut txn, "transformRotation", value.clone());
            record.insert(&mut txn, "transformScale", value);
        }
        let update = raw.transact().encode_state_as_update_v1(&before);
        doc.session(Document::FORMAT)
            .unwrap()
            .apply_update(&update)
            .unwrap();
        let block = doc.find_block(bad).unwrap().1;
        assert_eq!(block.visual_bounds(), Some([0., 0., 40., 20.]));
        assert!(doc.find_block(good).unwrap().1.contains([110., 10.], 0.));
    }
    assert_eq!(
        doc.bounds(&ElementHandle::Block(good)),
        Some([100., 0., 40., 20.])
    );
}
