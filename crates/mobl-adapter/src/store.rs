//! Pro purchase: StoreKit 2 on iOS, Play Billing on Android. Port of myelin's
//! `tauri-plugin-apple-compliance` (store half) and `tauri-plugin-play-billing`.

use anyhow::Result;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entitlement {
    pub active: bool,
    /// iOS: the transaction's `originalID`. Android: the purchase token. `None` when inactive.
    #[serde(default)]
    pub transaction_id: Option<String>,
}

/// Cancelled and pending (Ask to Buy) purchases resolve inactive rather than failing.
pub async fn purchase_pro(product_id: &str) -> Result<Entitlement> {
    crate::bridge::call("store.purchasePro", json!({ "productId": product_id })).await
}

/// `sync` asks the App Store for this Apple ID's purchases first, which may show a sign-in
/// sheet. Ignored on Android.
pub async fn pro_entitlement(product_id: &str, sync: bool) -> Result<Entitlement> {
    crate::bridge::call(
        "store.proEntitlement",
        json!({ "productId": product_id, "sync": sync }),
    )
    .await
}

/// App Store storefront as ISO 3166-1 alpha-3 (e.g. "USA"). iOS only; `None` when unreachable.
pub async fn storefront() -> Result<Option<String>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Storefront {
        country_code: Option<String>,
    }
    let storefront: Storefront = crate::bridge::call("store.storefront", ()).await?;
    Ok(storefront.country_code)
}

#[cfg(test)]
mod tests {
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
}
