//! Rust half of the private Rust ↔ Kotlin/Swift bridge for low-frequency feature calls.
//!
//! Contract with the native shells:
//! - Rust calls native `invoke(id, method, args_json)` from any thread. Native hops to the main
//!   thread itself if the handler needs it.
//! - Native answers every `invoke` exactly once with `complete(id, ok_json, err)` from any thread:
//!   `ok_json` is JSON text (`null` for no value) when `err` is null. A method the platform does
//!   not handle completes with `err = "unsupported"`.
//! - Native pushes unsolicited events with `event(topic, json)`.

use std::{
    collections::HashMap,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::{Result, anyhow};
use futures::channel::oneshot;
use serde::{Serialize, de::DeserializeOwned};

type Pending = HashMap<u64, oneshot::Sender<Result<String, String>>>;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static PENDING: LazyLock<Mutex<Pending>> = LazyLock::new(Default::default);

pub(crate) async fn call<T: DeserializeOwned>(method: &str, args: impl Serialize) -> Result<T> {
    let args = serde_json::to_string(&args)?;
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    PENDING.lock().unwrap().insert(id, tx);
    if let Err(error) = invoke(id, method, &args) {
        PENDING.lock().unwrap().remove(&id);
        return Err(error);
    }
    let json = rx
        .await
        .map_err(|_| anyhow!("{method}: dropped by the native side"))?
        .map_err(|error| anyhow!("{method}: {error}"))?;
    Ok(serde_json::from_str(&json)?)
}

#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn complete(id: u64, result: Result<String, String>) {
    if let Some(tx) = PENDING.lock().unwrap().remove(&id) {
        tx.send(result).ok();
    }
}

// Only iOS pushes events today (Pencil gestures).
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn event(topic: &str, json: &str) {
    match topic {
        "pencil" => crate::pencil::emit(json),
        _ => log::warn!("mobl bridge: unknown event topic {topic}"),
    }
}

fn invoke(id: u64, method: &str, args: &str) -> Result<()> {
    #[cfg(target_os = "ios")]
    return crate::ios::invoke(id, method, args);
    #[cfg(target_os = "android")]
    return crate::android::invoke(id, method, args);
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let _ = (id, args);
        anyhow::bail!("{method}: unsupported on this platform")
    }
}
