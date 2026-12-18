use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

pub fn queue(ops: &mut Vec<Op>, kind: OpKind, node_id: Option<String>, queue_revision: String) {
    let Some(old) = ops
        .iter_mut()
        .find(|o| o.node_id == node_id && same(&o.kind, &kind))
    else {
        return ops.push(Op {
            kind,
            node_id,
            queue_revision,
        });
    };
    old.queue_revision = queue_revision;
    if let (
        OpKind::PushNote {
            base_file_revision,
            replace_file,
        },
        OpKind::PushNote {
            replace_file: true, ..
        },
    ) = (&mut old.kind, &kind)
    {
        *replace_file = true;
        *base_file_revision = None;
    }
}
