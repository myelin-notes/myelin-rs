use std::{collections::HashSet, io};

use super::{
    CONFLICT, Kind, Plan, RECOVERED, bad, file_key, kind, merge, relation, revision, set_live,
};
use crate::doc::Relation;
use crate::repository::{
    Captured, DOC_EXT, OUTBOX, Repository, SYNC, Storage, SyncState, err,
    manifest::{DIR, Entry, NodeKind, SETTINGS_KEY, meta_key},
    outbox::{self, Op, OpKind},
    refs,
    storage::Op as Write,
};

#[derive(Debug, Default)]
pub struct Changes {
    pub changed: Vec<String>,
    pub deleted: Vec<String>,
}

fn pushes(ops: &[Op], id: &str) -> bool {
    ops.iter()
        .any(|o| o.node_id.as_deref() == Some(id) && matches!(o.kind, OpKind::PushNote { .. }))
}

impl<S: Storage> Repository<S> {
    /// Folds an uploaded (or freshly downloaded) plan into local state in one batch; `captured` is what the plan was built from.
    pub fn apply_plan(
        &mut self,
        captured: &Captured,
        mut plan: Plan,
        mut sync: SyncState,
    ) -> io::Result<Changes> {
        let mut outbox: Vec<Op> = self
            .outbox
            .iter()
            .filter(|o| {
                !captured
                    .outbox
                    .iter()
                    .any(|c| c.queue_revision == o.queue_revision && c.node_id == o.node_id)
            })
            .cloned()
            .collect();
        let mut recovered = Vec::new();
        for op in outbox.clone() {
            let (OpKind::PushNote { .. }, Some(id)) = (&op.kind, &op.node_id) else {
                continue;
            };
            let Some(local) = self.manifest.node(id).filter(|n| kind(n) != Kind::Media) else {
                continue;
            };
            if plan.snapshot.manifest.deletion_id(id).is_none() {
                continue;
            }
            let queued = captured
                .outbox
                .iter()
                .find(|o| {
                    o.node_id.as_ref() == Some(id) && matches!(o.kind, OpKind::PushNote { .. })
                })
                .unwrap_or(&op);
            let rid = format!("{CONFLICT}{}", queued.queue_revision);
            let mut node = local.clone();
            let bytes = self
                .s
                .read(&file_key(&node))?
                .ok_or_else(|| bad("Queued repository file is missing"))?;
            let base = plan
                .snapshot
                .files
                .get(&rid)
                .map(|f| f.read().map(|b| b.into_owned()))
                .transpose()?;
            let bytes = if kind(&node) == Kind::Doc {
                merge(base.as_deref(), &bytes, false)?
            } else {
                bytes
            };
            node.id = rid.clone();
            node.name.push_str(RECOVERED);
            if node
                .parent_id
                .as_deref()
                .is_some_and(|p| plan.snapshot.manifest.node(p).is_none())
            {
                node.parent_id = None;
            }
            set_live(&mut plan.snapshot.manifest, &rid, node, None);
            plan.snapshot
                .files
                .insert(rid.clone(), super::SnapFile::Bytes(bytes));
            outbox.retain(|o| o.node_id.as_ref() != Some(id));
            recovered.push((rid, base.as_deref().and_then(revision)));
        }
        super::replay(&mut plan.snapshot.manifest, &self.manifest, &outbox)?;
        for op in &mut outbox {
            let (
                OpKind::PushNote {
                    base_file_revision, ..
                },
                Some(id),
            ) = (&mut op.kind, &op.node_id)
            else {
                continue;
            };
            if let (true, Some(f)) = (pushes(&captured.outbox, id), plan.snapshot.files.get(id))
            {
                *base_file_revision = revision(&f.read()?);
            }
        }
        let remaining: HashSet<&str> = outbox
            .iter()
            .filter(|o| matches!(o.kind, OpKind::PushNote { .. }))
            .filter_map(|o| o.node_id.as_deref())
            .collect();
        let next = &plan.snapshot.manifest;
        let mut changes = Changes::default();
        let mut writes = Vec::new();
        // Restored here since, so what the remote has of them is still unseen.
        let mut ahead = Vec::new();
        for n in next.live().filter(|n| n.kind == NodeKind::File) {
            let id = n.id.as_str();
            if self.manifest.node(id).is_some()
                && self.sync.file_revisions.get(id) == sync.file_revisions.get(id)
                && self.sync.file_ids.get(id) == sync.file_ids.get(id)
                && !remaining.contains(id)
                && !pushes(&captured.outbox, id)
            {
                continue;
            }
            let current = match self.manifest.node(id) {
                Some(old) => self.s.read(&file_key(old))?,
                None => None,
            };
            let Some(downloaded) = plan.snapshot.files.get(id) else {
                continue;
            };
            let downloaded = downloaded.read()?;
            let bytes = if kind(n) == Kind::Doc {
                match current.as_deref() {
                    None => merge(None, &downloaded, true)?,
                    Some(local) => match relation(local, &downloaded)? {
                        Relation::Same => merge(Some(local), &downloaded, false)?,
                        // A copy with unsent edits stays for the next sync to keep apart.
                        Relation::Older | Relation::Unrelated if !remaining.contains(id) => {
                            downloaded.into_owned()
                        }
                        Relation::Newer => {
                            ahead.push(id.to_owned());
                            local.to_vec()
                        }
                        _ => local.to_vec(),
                    },
                }
            } else if remaining.contains(id) {
                current.clone().unwrap_or_default()
            } else {
                downloaded.into_owned()
            };
            if bytes != current.as_deref().unwrap_or_default() {
                writes.push(Write::Put(file_key(n), bytes));
                changes.changed.push(id.into());
            }
        }
        // Media another device removed as unused stays if a document cites it; a node the remote has no record of at all is republished.
        let mut used = None;
        let mut keep = Vec::new();
        for n in self.manifest.live() {
            if next.node(&n.id).is_some() {
                continue;
            }
            if !next.entries.contains_key(&n.id) {
                keep.push(n.clone());
                continue;
            }
            if kind(n) == Kind::Media {
                let used = match &mut used {
                    Some(u) => u,
                    None => {
                        let mut u = HashSet::new();
                        for k in self.s.list(DIR)?.iter().filter(|k| k.ends_with(DOC_EXT)) {
                            let bytes = self.s.read(k)?.ok_or_else(|| {
                                err(
                                    io::ErrorKind::NotFound,
                                    "document disappeared during media scan",
                                )
                            })?;
                            u.extend(refs(&bytes)?);
                        }
                        for w in &writes {
                            if let Write::Put(k, b) = w {
                                if k.ends_with(DOC_EXT) {
                                    u.extend(refs(b)?);
                                }
                            }
                        }
                        used.insert(u)
                    }
                };
                if used.contains(&n.id) {
                    keep.push(n.clone());
                    continue;
                }
            } else {
                changes.deleted.push(n.id.clone());
            }
            if n.kind == NodeKind::File {
                writes.push(Write::Delete(file_key(n)));
            }
        }
        let push = || OpKind::PushNote {
            base_file_revision: None,
            replace_file: false,
        };
        let kept: HashSet<String> = keep.iter().map(|n| n.id.clone()).collect();
        for mut n in keep {
            let id = n.id.clone();
            if n.parent_id
                .as_deref()
                .is_some_and(|p| plan.snapshot.manifest.node(p).is_none() && !kept.contains(p))
            {
                n.parent_id = None;
            }
            let from = plan.snapshot.manifest.deletion_id(&id).map(str::to_owned);
            let file = n.kind == NodeKind::File;
            set_live(&mut plan.snapshot.manifest, &id, n, from);
            if file {
                outbox::queue(&mut outbox, push(), Some(id.clone()), (self.ids)());
            }
            outbox::queue(&mut outbox, OpKind::UpsertNode, Some(id), (self.ids)());
        }
        for id in ahead {
            if let Some(seen) = self.sync.file_revisions.get(&id) {
                sync.file_revisions.insert(id.clone(), seen.clone());
            }
            outbox::queue(&mut outbox, push(), Some(id), (self.ids)());
        }
        for (rid, base) in recovered {
            outbox::queue(
                &mut outbox,
                OpKind::PushNote {
                    base_file_revision: base,
                    replace_file: false,
                },
                Some(rid.clone()),
                (self.ids)(),
            );
            outbox::queue(&mut outbox, OpKind::UpsertNode, Some(rid), (self.ids)());
        }
        let manifest = plan.snapshot.manifest;
        for (id, e) in &manifest.entries {
            if self.manifest.entries.get(id) != Some(e) {
                writes.push(Write::Put(meta_key(id), serde_json::to_vec(e)?));
                if matches!(e, Entry::Live { .. }) && !changes.changed.contains(id) {
                    changes.changed.push(id.clone());
                }
            }
        }
        for id in self
            .manifest
            .entries
            .keys()
            .filter(|id| !manifest.entries.contains_key(*id))
        {
            writes.push(Write::Delete(meta_key(id)));
        }
        if manifest.settings != self.manifest.settings {
            writes.push(Write::Put(
                SETTINGS_KEY.into(),
                serde_json::to_vec(&manifest.settings)?,
            ));
        }
        if outbox != self.outbox {
            writes.push(Write::Put(OUTBOX.into(), serde_json::to_vec(&outbox)?));
        }
        sync.document_generations = std::mem::take(&mut self.sync.document_generations);
        sync.last_remote_sync_at = Some(crate::repository::remote::oauth::now_ms());
        writes.push(Write::Put(SYNC.into(), serde_json::to_vec(&sync)?));
        self.s.apply(&writes)?;
        self.manifest = manifest;
        self.outbox = outbox;
        self.sync = sync;
        Ok(changes)
    }
}
