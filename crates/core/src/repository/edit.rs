use std::{collections::HashSet, io};

use serde_json::{Value, json};

use super::{
    CAPTURED, Change, KIND, KIND_VERSION, Node, NodeKind, OpKind, Repository, SRC_ID,
    SettingKind, Storage, TYPE_DOC, content, err,
    library::{free_name, is_templates_root, normalize_tag, tag_ancestors, tag_matches},
    manifest::{Entry, Manifest},
    media, new_uuid,
    storage::Op as Write,
    sync::{Kind, file_key, kind},
};
use crate::doc::Document;

const TEMPLATES_NAME: &str = ".myelin-templates";

/// Each deletion's root with every id it tombstones.
type Groups = Vec<(String, Vec<String>)>;

fn new_document(name: &str, parent: Option<&str>, now: u64) -> Node {
    let mut node = Node::new(&new_uuid(), name, NodeKind::File, now);
    node.parent_id = parent.map(Into::into);
    node.file_type = Some(TYPE_DOC.into());
    node
}

fn new_templates_root(now: u64) -> Node {
    let mut node = Node::new(&new_uuid(), TEMPLATES_NAME, NodeKind::Folder, now);
    node.system = Some(json!({ KIND: "templates-root" }));
    node
}

// A parent cycle nests nothing, so selected members of one are each treated as selected.
fn nested(m: &Manifest, id: &str, selected: &HashSet<&str>) -> bool {
    let mut seen = HashSet::from([id]);
    let mut cur = m.node(id);
    let mut found = false;
    while let Some(p) = cur.and_then(|n| n.parent_id.as_deref()) {
        if !seen.insert(p) {
            return false;
        }
        found |= selected.contains(p);
        cur = m.node(p);
    }
    found
}

/// `#rrggbb` in lowercase, or `None` if `color` isn't six hex digits with an optional `#`.
fn normalize_color(color: &str) -> Option<String> {
    let color = color.trim();
    let hex = color.strip_prefix('#').unwrap_or(color);
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("#{}", hex.to_ascii_lowercase()))
}

impl<S: Storage> Repository<S> {
    /// Stages tombstones for `ids`, their descendants and the saved versions of deleted files.
    pub(super) fn delete_into<I: AsRef<str>>(
        &mut self,
        c: &mut Change,
        ids: &[I],
    ) -> Vec<String> {
        let mut removed = Vec::new();
        if ids.is_empty() {
            return removed;
        }
        let selected: HashSet<&str> = ids.iter().map(AsRef::as_ref).collect();
        let children = self.manifest.children();
        let (inner, mut roots): (Vec<&str>, Vec<&str>) = ids
            .iter()
            .map(AsRef::as_ref)
            .filter(|id| self.manifest.node(id).is_some())
            .partition(|id| nested(&self.manifest, id, &selected));
        // Nested ids are already covered by the time they come up.
        roots.extend(inner);
        let mut covered = HashSet::new();
        // One op per root: replaying it must produce the tombstones written here, revision included.
        let mut groups = Groups::new();
        let take =
            |m: &Manifest, root: &str, covered: &mut HashSet<String>, groups: &mut Groups| {
                if covered.contains(root) {
                    return;
                }
                let mut group = m.subtree_in(&children, root);
                group.retain(|i| covered.insert(i.clone()));
                groups.push((root.to_owned(), group));
            };
        for root in roots {
            take(&self.manifest, root, &mut covered, &mut groups);
        }
        let files: HashSet<&str> = groups
            .iter()
            .flat_map(|(_, group)| group)
            .filter_map(|i| self.manifest.node(i))
            .filter(|n| n.kind == NodeKind::File)
            .map(|n| n.id.as_str())
            .collect();
        let mut versions: Vec<&Node> = self
            .manifest
            .live()
            .filter(|n| {
                n.system(KIND).and_then(Value::as_str) == Some(KIND_VERSION)
                    && n.system(SRC_ID)
                        .and_then(Value::as_str)
                        .is_some_and(|src| files.contains(src))
            })
            .collect();
        versions.sort_by_key(|n| (n.system(CAPTURED).and_then(Value::as_u64), &n.id));
        for v in versions {
            take(&self.manifest, &v.id, &mut covered, &mut groups);
        }
        for (root, group) in groups {
            let rev = self.queue(c, OpKind::DeleteNode, Some(&root));
            for i in group {
                c.writes.push(Write::Delete(content(&i)));
                c.writes.push(Write::Delete(media(&i)));
                // Synced images, tables and the like are stored under their own type.
                if let Some(n) = self.manifest.node(&i).filter(|n| kind(n) == Kind::Opaque) {
                    c.writes.push(Write::Delete(file_key(n)));
                }
                c.entries.push((i.clone(), Entry::deleted(&i, &rev)));
                removed.push(i);
            }
        }
        removed
    }

    /// Tombstones the node, its descendants and their files' versions.
    pub fn delete(&mut self, id: &str) -> io::Result<()> {
        self.live(id)?;
        self.delete_many(&[id])?;
        Ok(())
    }

    /// `delete` for a selection in one commit; ids already gone are skipped. Returns what was removed.
    pub fn delete_many<I: AsRef<str>>(&mut self, ids: &[I]) -> io::Result<Vec<String>> {
        let mut c = Change::default();
        let removed = self.delete_into(&mut c, ids);
        self.commit(c)?;
        Ok(removed)
    }

    fn stage_node(&mut self, c: &mut Change, node: &Node) -> io::Result<()> {
        c.entries
            .push((node.id.clone(), self.entry_for(node, None)?));
        self.queue(c, OpKind::UpsertNode, Some(&node.id));
        Ok(())
    }

    /// Moves a selection in one commit and returns the ids that moved. A missing or non-folder
    /// target, a folder moved into itself, and a node already there are silently left alone.
    pub fn move_many<I: AsRef<str>>(
        &mut self,
        ids: &[I],
        new_parent: Option<&str>,
        now: u64,
    ) -> io::Result<Vec<String>> {
        let mut moved = Vec::new();
        if new_parent.is_some_and(|p| self.get(p).is_none_or(|n| n.kind != NodeKind::Folder)) {
            return Ok(moved);
        }
        let mut above = HashSet::new();
        let mut cur = new_parent;
        while let Some(p) = cur.filter(|p| above.insert(*p)) {
            cur = self.manifest.node(p).and_then(|n| n.parent_id.as_deref());
        }
        let selected: HashSet<&str> = ids.iter().map(AsRef::as_ref).collect();
        let mut seen = HashSet::new();
        let nodes: Vec<Node> = ids
            .iter()
            .map(AsRef::as_ref)
            .filter(|id| seen.insert(*id))
            .filter(|id| !nested(&self.manifest, id, &selected))
            .filter_map(|id| self.manifest.node(id))
            .filter(|n| n.parent_id.as_deref() != new_parent)
            .filter(|n| n.kind != NodeKind::Folder || !above.contains(n.id.as_str()))
            .cloned()
            .collect();
        let mut c = Change::default();
        for mut n in nodes {
            n.parent_id = new_parent.map(Into::into);
            n.modified_at = now;
            self.stage_node(&mut c, &n)?;
            moved.push(n.id);
        }
        self.commit(c)?;
        Ok(moved)
    }

    fn update(&mut self, id: &str, edit: impl FnOnce(&mut Node) -> bool) -> io::Result<()> {
        let Some(mut node) = self.get(id).cloned() else {
            return Ok(());
        };
        if !edit(&mut node) {
            return Ok(());
        }
        let mut c = Change::default();
        self.stage_node(&mut c, &node)?;
        self.commit(c)
    }

    /// Does nothing for a missing node.
    pub fn rename(&mut self, id: &str, name: &str, now: u64) -> io::Result<()> {
        self.update(id, |n| {
            n.name = name.into();
            n.modified_at = now;
            true
        })
    }

    /// Does nothing for a missing node.
    pub fn set_tags(&mut self, id: &str, tags: Vec<String>, now: u64) -> io::Result<()> {
        self.update(id, |n| {
            n.tags = tags;
            n.modified_at = now;
            true
        })
    }

    /// Does nothing unless `id` is a folder.
    pub fn set_folder_color(
        &mut self,
        id: &str,
        color: Option<&str>,
        now: u64,
    ) -> io::Result<()> {
        let color = color
            .map(|c| {
                normalize_color(c)
                    .ok_or_else(|| err(io::ErrorKind::InvalidInput, "invalid color"))
            })
            .transpose()?;
        self.update(id, |n| {
            if n.kind != NodeKind::Folder {
                return false;
            }
            n.color = color;
            n.modified_at = now;
            true
        })
    }

    fn create(&mut self, node: Node) -> io::Result<Node> {
        let mut c = Change::default();
        self.stage_node(&mut c, &node)?;
        self.commit(c)?;
        Ok(node)
    }

    pub fn create_folder(
        &mut self,
        name: &str,
        parent: Option<&str>,
        now: u64,
    ) -> io::Result<Node> {
        let mut node = Node::new(&new_uuid(), name, NodeKind::Folder, now);
        node.parent_id = parent.map(Into::into);
        self.create(node)
    }

    pub fn create_document(
        &mut self,
        name: &str,
        parent: Option<&str>,
        doc: &Document,
        now: u64,
    ) -> io::Result<Node> {
        self.create_tagged(name, parent, Vec::new(), doc, now)
    }

    /// The node, its tags and its content appear in one commit.
    pub fn create_tagged(
        &mut self,
        name: &str,
        parent: Option<&str>,
        tags: Vec<String>,
        doc: &Document,
        now: u64,
    ) -> io::Result<Node> {
        let mut node = new_document(name, parent, now);
        node.tags = tags;
        let mut c = Change::default();
        self.stage_document(&mut c, node.clone(), doc, now)?;
        self.commit(c)?;
        Ok(node)
    }

    fn templates_root(&self) -> Option<&Node> {
        self.manifest
            .live()
            .filter(|n| n.parent_id.is_none() && is_templates_root(n))
            .min_by_key(|n| (n.created_at, &n.id))
    }

    pub fn ensure_templates_root(&mut self, now: u64) -> io::Result<Node> {
        match self.templates_root() {
            Some(root) => Ok(root.clone()),
            None => self.create(new_templates_root(now)),
        }
    }

    /// Adds templates, and their folder if there is none, in one commit; a taken name gets a
    /// number. Returns the folder's id and the templates'.
    pub fn add_templates(
        &mut self,
        templates: &[(String, Document)],
        now: u64,
    ) -> io::Result<(String, Vec<String>)> {
        let mut c = Change::default();
        let root = match self.templates_root() {
            Some(root) => root.id.clone(),
            None => {
                let root = new_templates_root(now);
                self.stage_node(&mut c, &root)?;
                root.id
            }
        };
        let siblings = self.manifest.live();
        let siblings = siblings.filter(|n| n.parent_id.as_ref() == Some(&root));
        let mut taken: HashSet<String> = siblings.map(|n| n.name.clone()).collect();
        let mut ids = Vec::new();
        for (name, doc) in templates {
            let name = free_name(name, |n| taken.contains(n));
            let node = new_document(&name, Some(&root), now);
            ids.push(node.id.clone());
            self.stage_document(&mut c, node, doc, now)?;
            taken.insert(name);
        }
        self.commit(c)?;
        Ok((root, ids))
    }

    fn registry(&self) -> Vec<Value> {
        let tags = self.manifest.settings.tag_registry.as_array();
        tags.cloned().unwrap_or_default()
    }

    fn stage_registry(&mut self, c: &mut Change, tags: Vec<Value>) {
        let mut settings = self.manifest.settings.clone();
        settings.set(SettingKind::TagRegistry, tags.into());
        c.settings = Some(settings);
        self.queue(c, OpKind::SyncSetting(SettingKind::TagRegistry), None);
    }

    /// Registers the tags and their ancestors, so a parent works as a filter before anything has it.
    pub fn add_registry_tags<I: AsRef<str>>(&mut self, tags: &[I]) -> io::Result<()> {
        let mut registry = self.registry();
        let mut known: HashSet<String> = registry
            .iter()
            .filter_map(|v| v.as_str().map(Into::into))
            .collect();
        let before = registry.len();
        for tag in tags {
            for t in tag_ancestors(&normalize_tag(tag.as_ref())) {
                if !t.is_empty() && known.insert(t.into()) {
                    registry.push(t.into());
                }
            }
        }
        if registry.len() == before {
            return Ok(());
        }
        let mut c = Change::default();
        self.stage_registry(&mut c, registry);
        self.commit(c)
    }

    /// Removes `tag` and its children from every node and the registry. Returns the changed node ids.
    pub fn delete_tag(&mut self, tag: &str, now: u64) -> io::Result<Vec<String>> {
        let mut nodes: Vec<Node> = self
            .manifest
            .live()
            .filter(|n| n.system.is_none() && n.tags.iter().any(|t| tag_matches(t, tag)))
            .cloned()
            .collect();
        nodes.sort_by(|a, b| a.id.cmp(&b.id));
        let mut c = Change::default();
        let mut changed = Vec::new();
        for mut n in nodes {
            n.tags.retain(|t| !tag_matches(t, tag));
            n.modified_at = now;
            self.stage_node(&mut c, &n)?;
            changed.push(n.id);
        }
        let mut registry = self.registry();
        let before = registry.len();
        registry.retain(|v| !v.as_str().is_some_and(|t| tag_matches(t, tag)));
        if registry.len() != before {
            self.stage_registry(&mut c, registry);
        }
        self.commit(c)?;
        Ok(changed)
    }
}
