use std::collections::HashMap;

use myelin_core::{
    block::Id,
    code::{Lang, RunItem, RunOutput, RunResult, Stream, parse_display, trim_for_storage},
};
use serde_json::{Map, Value};
use web_time::Instant;

use super::{Poll, RawItem};

const MAX_ITEMS: usize = 2000;
const MAX_BYTES: usize = 64 * 1024 * 1024;

// Charge decoded payloads, including the slots in nested tables, without serializing them.
fn object_bytes(map: &Map<String, Value>) -> usize {
    map.iter().map(|(key, value)| size_of::<String>() + key.len() + value_bytes(value)).sum()
}

fn value_bytes(value: &Value) -> usize {
    size_of::<Value>() + match value {
        Value::String(s) => s.len(),
        Value::Array(a) => a.iter().map(value_bytes).sum(),
        Value::Object(m) => object_bytes(m),
        _ => 0,
    }
}

fn item_bytes(item: &RunItem) -> usize {
    size_of::<RunItem>() + match item {
        RunItem::Line { text, .. } => text.len(),
        RunItem::Display { data, metadata } => {
            // trim_for_storage can supply a missing text/plain entry with a null value.
            let fallback = size_of::<String>() + "text/plain".len() + size_of::<Value>();
            object_bytes(data).max(fallback) + object_bytes(metadata)
        }
    }
}

/// Scoped to a card. A detached card owns one immutable saved snapshot.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OutputId {
    Live(u64),
    Saved,
}

pub struct Session {
    pub generation: u64,
    pub output: RunOutput,
    pub started: Instant,
    pub cancelled: bool,
    bytes: usize,
}

impl Session {
    fn append(&mut self, items: impl IntoIterator<Item = RunItem>, budget: usize) {
        let output = &mut self.output;
        for item in items {
            self.bytes += item_bytes(&item);
            output.items.push(item);
        }
        let mut overflow = 0;
        while output.items.len() - overflow > MAX_ITEMS || self.bytes > budget {
            self.bytes -= item_bytes(&output.items[overflow]);
            overflow += 1;
        }
        output.items.drain(..overflow);
        output.dropped += overflow as u64;
    }

    /// Save only the retained suffix and strip alternate MIME representations.
    pub(super) fn snapshot(&self) -> RunOutput {
        let o = &self.output;
        RunOutput { language: o.language, items: o.items.iter().map(trim_for_storage).collect(), dropped: o.dropped, result: o.result.clone() }
    }

    pub fn running(&self) -> bool {
        self.output.result.is_none()
    }
}

/// Run sessions keyed by code node; in memory only, never persisted or synced.
#[derive(Default)]
pub struct Store {
    sessions: HashMap<Id, Session>,
    generation: u64,
}

fn stderr(text: String) -> RunItem {
    RunItem::Line { stream: Stream::Stderr, text }
}

impl Store {
    pub fn get(&self, id: Id) -> Option<&Session> {
        self.sessions.get(&id)
    }

    pub fn start(&mut self, id: Id, language: Lang) {
        let output = RunOutput { language, items: Vec::new(), dropped: 0, result: None };
        self.generation += 1;
        self.sessions.insert(id, Session { generation: self.generation, output, started: Instant::now(), cancelled: false, bytes: 0 });
    }

    pub fn append(&mut self, id: Id, items: impl IntoIterator<Item = RunItem>) {
        let Some(s) = self.sessions.get_mut(&id) else { return };
        s.append(items, MAX_BYTES);
    }

    pub fn finish(&mut self, id: Id, result: RunResult) {
        if let Some(s) = self.sessions.get_mut(&id) {
            s.output.result = Some(result);
        }
    }

    pub fn ids(&self) -> Vec<Id> {
        self.sessions.keys().copied().collect()
    }

    pub fn remove(&mut self, id: Id) -> bool {
        self.sessions.remove(&id).is_some()
    }

    /// Records that the user asked to stop, so the result reports `cancelled`.
    pub fn cancel(&mut self, id: Id) {
        if let Some(s) = self.sessions.get_mut(&id) {
            s.cancelled = true;
        }
    }

    /// Takes in one poll of the run; true once the run is finished and fully drained, after which the session holds its result.
    pub fn apply_poll(&mut self, id: Id, poll: Poll) -> bool {
        if poll.skipped > 0 {
            self.append(id, [stderr(format!("… {} lines skipped", poll.skipped))]);
        }
        let drained = poll.items.is_empty();
        let items = poll.items.into_iter().map(|item| match item {
            RawItem::Line { stream, text } => RunItem::Line { stream, text },
            RawItem::Display { bundle } => parse_display(&bundle).unwrap_or_else(|| stderr("[unreadable display output]".into())),
        });
        self.append(id, items);
        let done = poll.finished && drained;
        if done {
            self.end(id, poll.exit_code, poll.error);
        }
        done
    }

    /// Ends a run: notes a failure as a stderr line and records the result.
    pub fn end(&mut self, id: Id, exit_code: Option<i32>, error: Option<String>) {
        let Some(s) = self.sessions.get(&id) else { return };
        let (duration_ms, cancelled) = (s.started.elapsed().as_millis() as u64, s.cancelled);
        match &error {
            Some(e) => self.append(id, [stderr(e.clone())]),
            None if exit_code != Some(0) => self.append(id, [stderr(format!("Process exited with code {}", exit_code.map_or("null".into(), |c| c.to_string())))]),
            None => {}
        }
        self.finish(id, RunResult { exit_code, duration_ms, error, cancelled });
    }
}

#[test]
fn byte_eviction_includes_nested_metadata_and_survives_detach() {
    let mut store = Store::default();
    let id = Id { client: 1, counter: 1 };
    store.start(id, Lang::Python);
    let session = store.sessions.get_mut(&id).unwrap();
    let rich = parse_display(r#"{"data":{"text/html":"chart"},"metadata":{"text/html":{"rows":[1,2,3]}}}"#).unwrap();
    let budget = item_bytes(&rich);
    session.append([stderr("old".into())], budget);
    session.append([rich.clone()], budget);
    assert_eq!(session.output.items, [rich]);
    assert_eq!(session.output.dropped, 1);
    assert_eq!(session.snapshot(), session.output);

    // A single oversized item also advances the sequence number.
    session.append([stderr("x".repeat(budget)), stderr("last".into())], budget);
    let saved = session.snapshot();
    assert_eq!(saved.items, [stderr("last".into())]);
    assert_eq!(saved.dropped, 3);
    assert_eq!(session.bytes, item_bytes(&saved.items[0]));
}
