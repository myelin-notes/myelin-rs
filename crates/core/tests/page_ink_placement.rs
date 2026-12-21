use myelin_core::anchor::{PageInkPlacement, PreviousInkLocation};

// Text-relative yrs position: relative scope, client 42, clock 3, assoc After.
const RECORD: [u8; 66] = [
    2, 1, 3, 0, 0, 0, 0, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0x40,
    0, 0x80, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0x80, 0x3f, 0, 0, 0, 0xc0, // displacement (1, -2)
    0, 0, 0xc0, 0x40, 0, 0, 0, 0x41, // fallback (6, 8)
    0, 0, 0x80, 0x40, // reserved gap of 4
    83, 0, 0, 0, 4, 0, 0, 42, 3, 0,
];

#[test]
fn independent_page_ink_payload_preserves_authored_fields() {
    let placement = PageInkPlacement::decode(&RECORD).unwrap();
    assert_eq!(
        placement.page.to_string(),
        "00000000-0000-4000-8000-000000000001"
    );
    let PreviousInkLocation::Page(previous) = placement.previous else {
        panic!()
    };
    assert_eq!(previous.to_string(), "00000000-0000-4000-8000-000000000002");
    assert_eq!(placement.displacement, [1., -2.]);
    assert_eq!(placement.fallback, [6., 8.]);
    assert_eq!(placement.placement.space_before, 4.);
    assert!(placement.placement.makes_space);
    assert_eq!(placement.order, 83);
    assert_eq!(placement.encode().unwrap(), RECORD);
}

#[test]
fn rejects_unsupported_flags_nonfinite_positions_and_noncanonical_sticky_index() {
    for (at, invalid) in [(0, 3), (1, 2), (2, 4), (3, 1), (60, 3), (65, 1)] {
        let mut bytes = RECORD;
        bytes[at] = invalid;
        assert!(PageInkPlacement::decode(&bytes).is_none());
    }
    let mut bytes = RECORD;
    bytes[36..40].copy_from_slice(&f32::INFINITY.to_le_bytes());
    assert!(PageInkPlacement::decode(&bytes).is_none());
    let mut bytes = RECORD;
    bytes[4..20].fill(0);
    assert!(PageInkPlacement::decode(&bytes).is_none());
    assert!(PageInkPlacement::decode(&RECORD[..65]).is_none());
    let mut bytes = RECORD.to_vec();
    bytes[60] = 5;
    bytes.push(0);
    assert!(PageInkPlacement::decode(&bytes).is_none());
}
