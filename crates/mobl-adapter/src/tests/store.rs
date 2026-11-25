use super::*;

#[test]
fn parses_native_payloads() {
    let active: Entitlement =
        serde_json::from_str(r#"{"active":true,"transactionId":"42"}"#).unwrap();
    assert_eq!(active.transaction_id.as_deref(), Some("42"));
    let inactive: Entitlement = serde_json::from_str(r#"{"active":false}"#).unwrap();
    assert_eq!(
        inactive,
        Entitlement {
            active: false,
            transaction_id: None
        }
    );
}
