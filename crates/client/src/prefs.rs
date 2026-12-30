#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;

use editor::{CanvasColorMode, CanvasImage, CanvasPattern, DeviceCanvasStyle};
use gpui::{App, Global};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use ui::Keybinds;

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

    /// Created on first use and kept, so this device still owns its empty recording slots after a restart.
    pub fn peer_id(&mut self) -> String {
        const KEY: &str = "peerId";
        if let Some(id) = self.get::<String>(KEY).filter(|id| !id.trim().is_empty()) {
            return id;
        }
        let id = editor::new_uuid();
        self.set(KEY, &id);
        id
    }

    pub fn remove(&mut self, key: &str) {
        if self.map.remove(key).is_some() {
            self.save();
        }
    }
}

const PATTERN: &str = "canvas-background";
const BACKGROUND_MODE: &str = "canvas-background-color-mode";
const BACKGROUND: &str = "canvas-background-color";
const PATTERN_MODE: &str = "canvas-pattern-color-mode";
const PATTERN_COLOR: &str = "canvas-pattern-color";
const IMAGE: &str = "canvas-background-image";

/// Tauri's stored shape of a background image.
#[derive(Serialize, Deserialize, PartialEq)]
struct StoredImage {
    src: String,
    width: f32,
    height: f32,
}

pub fn canvas_style(prefs: &Prefs) -> DeviceCanvasStyle {
    let string = |key| prefs.get::<String>(key);
    let mode = |key| string(key).and_then(|v| CanvasColorMode::parse(&v));
    DeviceCanvasStyle {
        pattern: string(PATTERN).and_then(|v| CanvasPattern::parse(&v)),
        background_mode: mode(BACKGROUND_MODE),
        background: string(BACKGROUND),
        pattern_mode: mode(PATTERN_MODE),
        pattern_color: string(PATTERN_COLOR),
        image: prefs
            .get::<StoredImage>(IMAGE)
            .and_then(|i| CanvasImage::from_data_url(&i.src, [i.width, i.height])),
    }
}

/// Writes only what differs, and never removes, so a value this build cannot read survives.
pub fn set_canvas_style(prefs: &mut Prefs, style: &DeviceCanvasStyle) {
    let strings = [
        (PATTERN, style.pattern.map(CanvasPattern::name)),
        (
            BACKGROUND_MODE,
            style.background_mode.map(CanvasColorMode::name),
        ),
        (BACKGROUND, style.background.as_deref()),
        (PATTERN_MODE, style.pattern_mode.map(CanvasColorMode::name)),
        (PATTERN_COLOR, style.pattern_color.as_deref()),
    ];
    for (key, value) in strings {
        if let Some(value) = value
            && prefs.get::<String>(key).as_deref() != Some(value)
        {
            prefs.set(key, value);
        }
    }
    if let Some(image) = &style.image {
        let [width, height] = image.world_size();
        let stored = StoredImage {
            src: image.data_url(),
            width,
            height,
        };
        if prefs.get::<StoredImage>(IMAGE).as_ref() != Some(&stored) {
            prefs.set(IMAGE, stored);
        }
    }
}

const KEYBINDS: &str = "keybindings";

pub fn keybinds(prefs: &Prefs) -> Keybinds {
    Keybinds::from_json(&prefs.get(KEYBINDS).unwrap_or_default())
}

/// Changes the keybinds for every window and keeps them.
pub fn edit_keybinds(cx: &mut App, f: impl FnOnce(&mut Keybinds)) {
    let mut keybinds = Keybinds::get(cx).clone();
    f(&mut keybinds);
    cx.global_mut::<Prefs>().set(KEYBINDS, keybinds.to_json());
    cx.set_global(keybinds);
    cx.refresh_windows();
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
