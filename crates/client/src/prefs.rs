#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;

use gpui::Global;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

/// Per-device preferences, keyed like Tauri's `UserPrefs` without the `myelin:` prefix; unknown keys survive every write.
pub struct Prefs {
    map: Map<String, Value>,
    #[cfg(not(target_family = "wasm"))]
    path: Option<PathBuf>,
}

impl Global for Prefs {}

impl Prefs {
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        serde_json::from_value(self.map.get(key)?.clone()).ok()
    }

    pub fn set(&mut self, key: &str, value: impl Serialize) {
        let Ok(value) = serde_json::to_value(value) else {
            return;
        };
        self.map.insert(key.to_owned(), value);
        self.save();
    }

    pub fn remove(&mut self, key: &str) {
        if self.map.remove(key).is_some() {
            self.save();
        }
    }
}

fn parse(raw: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str(raw) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

#[cfg(not(target_family = "wasm"))]
impl Prefs {
    pub fn load() -> Self {
        match platform_adapter::app_data_dir() {
            Some(dir) => Self::open(dir.join("prefs.json")),
            None => {
                log::warn!("no app data directory; prefs won't persist");
                Self {
                    map: Map::new(),
                    path: None,
                }
            }
        }
    }

    pub fn open(path: PathBuf) -> Self {
        let map = match std::fs::read_to_string(&path) {
            Ok(raw) => parse(&raw).unwrap_or_else(|| {
                // Keep the unreadable file for recovery instead of overwriting it on the next save.
                let _ = std::fs::rename(&path, path.with_extension("json.corrupt"));
                Map::new()
            }),
            Err(_) => Map::new(),
        };
        Self {
            map,
            path: Some(path),
        }
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let write = || -> std::io::Result<()> {
            myelin_core::repository::storage::write_atomic(
                path,
                &serde_json::to_vec_pretty(&self.map)?,
            )
        };
        if let Err(e) = write() {
            log::warn!("saving prefs failed: {e}");
        }
    }
}

#[cfg(target_family = "wasm")]
impl Prefs {
    const KEY: &str = "myelin:prefs";

    pub fn load() -> Self {
        let raw = storage().and_then(|s| s.get_item(Self::KEY).ok().flatten());
        Self {
            map: raw.as_deref().and_then(parse).unwrap_or_default(),
        }
    }

    fn save(&self) {
        if let (Some(s), Ok(raw)) = (storage(), serde_json::to_string(&self.map)) {
            let _ = s.set_item(Self::KEY, &raw);
        }
    }
}

#[cfg(target_family = "wasm")]
fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}
