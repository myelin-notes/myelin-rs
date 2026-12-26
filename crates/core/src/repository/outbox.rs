use std::collections::{HashMap, hash_map::Entry};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SettingKind {
    Colors,
    TagRegistry,
    PenPresets,
    FlagTypes,
    LiveSecret,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum OpKind {
    UpsertNode,
    DeleteNode,
    PushNote {
        base_file_revision: Option<String>,
        replace_file: bool,
    },
    SyncSetting(SettingKind),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Op {
    pub kind: OpKind,
    pub node_id: Option<String>,
    pub queue_revision: String,
}

fn same(a: &OpKind, b: &OpKind) -> bool {
    match (a, b) {
        (OpKind::SyncSetting(x), OpKind::SyncSetting(y)) => x == y,
        _ => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}

fn requeue(old: &mut Op, kind: &OpKind, queue_revision: String) {
    old.queue_revision = queue_revision;
    if let (
        OpKind::PushNote {
            base_file_revision,
            replace_file,
        },
        OpKind::PushNote {
            replace_file: true, ..
        },
    ) = (&mut old.kind, kind)
    {
        *replace_file = true;
        *base_file_revision = None;
    }
}

pub fn queue(ops: &mut Vec<Op>, kind: OpKind, node_id: Option<String>, queue_revision: String) {
    match ops
        .iter_mut()
        .find(|o| o.node_id == node_id && same(&o.kind, &kind))
    {
        Some(old) => requeue(old, &kind, queue_revision),
        None => ops.push(Op {
            kind,
            node_id,
            queue_revision,
        }),
    }
}

/// `queue` for many ops at once, without a linear search per op.
pub fn queue_all(ops: &mut Vec<Op>, new: Vec<(OpKind, Option<String>, String)>) {
    let key = |kind: &OpKind, id: &Option<String>| {
        let setting = match kind {
            OpKind::SyncSetting(k) => Some(*k),
            _ => None,
        };
        (std::mem::discriminant(kind), setting, id.clone())
    };
    let mut at = HashMap::with_capacity(ops.len() + new.len());
    for (i, o) in ops.iter().enumerate() {
        at.entry(key(&o.kind, &o.node_id)).or_insert(i);
    }
    for (kind, node_id, queue_revision) in new {
        match at.entry(key(&kind, &node_id)) {
            Entry::Occupied(e) => requeue(&mut ops[*e.get()], &kind, queue_revision),
            Entry::Vacant(e) => {
                e.insert(ops.len());
                ops.push(Op {
                    kind,
                    node_id,
                    queue_revision,
                });
            }
        }
    }
}
