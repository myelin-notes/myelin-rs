use std::{collections::HashMap, io};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{
    outbox::SettingKind,
    storage::{Storage, read_json},
};

pub const DIR: &str = "files/";
pub const SETTINGS_KEY: &str = "repository.json";
const META_EXT: &str = ".meta.json";

pub fn is_record(key: &str) -> bool {
    key == SETTINGS_KEY || is_meta(key)
}

fn is_meta(key: &str) -> bool {
    key.starts_with(DIR) && key.ends_with(META_EXT)
}

pub fn meta_key(id: &str) -> String {
    format!("{DIR}{id}{META_EXT}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    File,
    Folder,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: NodeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_type: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    pub tags: Vec<String>,
    pub created_at: u64,
    pub modified_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Node {
    pub fn new(id: &str, name: &str, kind: NodeKind, now: u64) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind,
            file_type: None,
            parent_id: None,
            tags: Vec::new(),
            created_at: now,
            modified_at: now,
            system: None,
            color: None,
            extra: Map::new(),
        }
    }

    pub fn system(&self, key: &str) -> Option<&Value> {
        self.system.as_ref()?.get(key)
    }
}

/// One `files/<id>.meta.json` record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
#[allow(clippy::large_enum_variant)]
pub enum Entry {
    #[serde(rename_all = "camelCase")]
    Deleted {
        version: u32,
        id: String,
        deleted: bool,
        deletion_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Live {
        version: u32,
        node: Node,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        restored_from: Option<String>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
}

impl Entry {
    pub fn live(node: Node, restored_from: Option<String>) -> Self {
        Self::Live {
            version: 1,
            node,
            restored_from,
            extra: Map::new(),
        }
    }

    pub fn deleted(id: &str, deletion_id: &str) -> Self {
        Self::Deleted {
            version: 1,
            id: id.into(),
            deleted: true,
            deletion_id: deletion_id.into(),
        }
    }

    fn id(&self) -> &str {
        match self {
            Self::Live { node, .. } => &node.id,
            Self::Deleted { id, .. } => id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub version: u32,
    #[serde(default = "default_colors")]
    pub colors: Value,
    #[serde(default = "empty_list")]
    pub tag_registry: Value,
    #[serde(default = "empty_list")]
    pub pen_presets: Value,
    #[serde(default = "empty_list")]
    pub flag_types: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_secret: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_colors() -> Value {
    json!({ "pen": [], "highlighter": [], "text": [], "folder": [] })
}

fn empty_list() -> Value {
    json!([])
}

impl Default for Settings {
    fn default() -> Self {
        serde_json::from_value(json!({ "version": 1 })).unwrap()
    }
}

impl Settings {
    pub fn resolve_flag_type(&self, id: &str) -> Option<&Value> {
        let definitions = self.flag_types.as_array()?;
        definitions
            .iter()
            .find(|value| value.get("id").and_then(Value::as_str) == Some(id))
            .or_else(|| {
                definitions
                    .iter()
                    .find(|value| value.get("id").and_then(Value::as_str).is_some())
            })
    }

    pub fn get(&self, kind: SettingKind) -> Value {
        match kind {
            SettingKind::Colors => self.colors.clone(),
            SettingKind::TagRegistry => self.tag_registry.clone(),
            SettingKind::PenPresets => self.pen_presets.clone(),
            SettingKind::FlagTypes => self.flag_types.clone(),
            SettingKind::LiveSecret => self.live_secret.clone().into(),
        }
    }

    pub fn set(&mut self, kind: SettingKind, v: Value) {
        match kind {
            SettingKind::Colors => self.colors = v,
            SettingKind::TagRegistry => self.tag_registry = v,
            SettingKind::PenPresets => self.pen_presets = v,
            SettingKind::FlagTypes => self.flag_types = v,
            SettingKind::LiveSecret => self.live_secret = v.as_str().map(Into::into),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Manifest {
    pub entries: HashMap<String, Entry>,
    pub settings: Settings,
}

impl Manifest {
    pub fn load<S: Storage>(s: &S) -> io::Result<Self> {
        let mut m = Self {
            settings: read_json(s, SETTINGS_KEY)?.unwrap_or_default(),
            ..Self::default()
        };
        let mut keys = s.list(DIR)?;
        keys.retain(|k| k.ends_with(META_EXT));
        for bytes in s.read_many(&keys)? {
            let bytes = bytes
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "metadata vanished"))?;
            m.insert(serde_json::from_slice(&bytes)?);
        }
        Ok(m)
    }

    /// Records that fail to parse, or name an id other than their path's, are skipped and returned sorted.
    pub fn from_records(records: &HashMap<String, Vec<u8>>) -> (Self, Vec<String>) {
        let mut m = Self::default();
        let mut corrupt = Vec::new();
        for (k, v) in records {
            if k == SETTINGS_KEY {
                match serde_json::from_slice(v) {
                    Ok(s) => m.settings = s,
                    Err(_) => corrupt.push(k.clone()),
                }
            } else if is_meta(k) {
                match serde_json::from_slice::<Entry>(v) {
                    Ok(e) if e.id() == &k[DIR.len()..k.len() - META_EXT.len()] => m.insert(e),
                    _ => corrupt.push(k.clone()),
                }
            }
        }
        corrupt.sort();
        (m, corrupt)
    }

    fn insert(&mut self, e: Entry) {
        self.entries.insert(e.id().to_owned(), e);
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        match self.entries.get(id)? {
            Entry::Live { node, .. } => Some(node),
            Entry::Deleted { .. } => None,
        }
    }

    pub fn deletion_id(&self, id: &str) -> Option<&str> {
        match self.entries.get(id)? {
            Entry::Deleted { deletion_id, .. } => Some(deletion_id),
            Entry::Live { .. } => None,
        }
    }

    pub fn live(&self) -> impl Iterator<Item = &Node> {
        self.entries.values().filter_map(|e| match e {
            Entry::Live { node, .. } => Some(node),
            Entry::Deleted { .. } => None,
        })
    }

    /// Live child ids by parent id.
    pub fn children(&self) -> HashMap<String, Vec<String>> {
        let mut children: HashMap<String, Vec<String>> = HashMap::new();
        for n in self.live() {
            if let Some(p) = &n.parent_id {
                children.entry(p.clone()).or_default().push(n.id.clone());
            }
        }
        children
    }

    /// `id` and every live descendant.
    pub fn subtree(&self, id: &str) -> Vec<String> {
        self.subtree_in(&self.children(), id)
    }

    /// `subtree` over a `children` map that may predate deletions, but no other change.
    pub fn subtree_in(&self, children: &HashMap<String, Vec<String>>, id: &str) -> Vec<String> {
        let mut out = vec![id.to_string()];
        let mut seen = std::collections::HashSet::from([id.to_string()]);
        let mut i = 0;
        while i < out.len() {
            for c in children.get(out[i].as_str()).into_iter().flatten() {
                if self.node(c).is_some() && seen.insert(c.to_string()) {
                    out.push(c.to_string());
                }
            }
            i += 1;
        }
        out
    }
}
