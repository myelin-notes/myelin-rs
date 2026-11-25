use super::*;

#[test]
fn parses_swift_payload() {
    let gesture: PencilGesture = serde_json::from_str(
        r#"{"kind":"squeeze","action":"showContextualPalette","x":10.5,"y":null}"#,
    )
    .unwrap();
    assert_eq!(gesture.kind, PencilGestureKind::Squeeze);
    assert_eq!(gesture.action, PencilAction::ShowContextualPalette);
    assert_eq!((gesture.x, gesture.y), (Some(10.5), None));
}
