use std::path::{Path, PathBuf};

use gpui::Global;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

/// Per-device preferences, keyed like Tauri's `UserPrefs` without the `myelin:` prefix; unknown keys survive every write.
pub struct Prefs {
    map: Map<String, Value>,
    #[cfg(not(target_family = "wasm"))]
    path: PathBuf,
}

impl Global for Prefs {}

impl Prefs {
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        serde_json::from_value(self.map.get(key)?.clone()).ok()
    }

    pub fn set(&mut self, key: &str, value: impl Serialize) {
        let Ok(value) = serde_json::to_value(value) else { return };
        self.map.insert(key.to_owned(), value);
        self.save();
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
        Self::open(data_dir().join("prefs.json"))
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
        Self { map, path }
    }

    fn save(&self) {
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(self.path.parent().unwrap_or(Path::new(".")))?;
            let tmp = self.path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(&self.map)?)?;
            std::fs::rename(&tmp, &self.path)
        };
        if let Err(e) = write() {
            log::warn!("saving prefs failed: {e}");
        }
    }
}

#[cfg(not(target_family = "wasm"))]
fn data_dir() -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    return home().join("Library/Application Support/Myelin");
    #[cfg(target_os = "windows")]
    return std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join("Myelin");
    // ponytail: the package name is the process name, so this is user 0's files dir only; ask the activity for `getFilesDir()` through the bridge to support other users.
    #[cfg(target_os = "android")]
    return {
        let cmdline = std::fs::read("/proc/self/cmdline").unwrap_or_default();
        let package = cmdline.split(|b| *b == 0).next().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
        PathBuf::from("/data/data").join(package).join("files")
    };
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "windows", target_os = "android")))]
    return std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("myelin");
}

#[cfg(target_family = "wasm")]
impl Prefs {
    const KEY: &str = "myelin:prefs";

    pub fn load() -> Self {
        let raw = storage().and_then(|s| s.get_item(Self::KEY).ok().flatten());
        Self { map: raw.as_deref().and_then(parse).unwrap_or_default() }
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
