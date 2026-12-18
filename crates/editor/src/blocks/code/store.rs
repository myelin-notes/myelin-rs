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
    map.iter()
        .map(|(key, value)| size_of::<String>() + key.len() + value_bytes(value))
        .sum()
}

fn value_bytes(value: &Value) -> usize {
    size_of::<Value>()
        + match value {
            Value::String(s) => s.len(),
            Value::Array(a) => a.iter().map(value_bytes).sum(),
            Value::Object(m) => object_bytes(m),
            _ => 0,
        }
}

fn item_bytes(item: &RunItem) -> usize {
    size_of::<RunItem>()
        + match item {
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

#[cfg(not(any(target_family = "wasm", target_os = "ios", target_os = "android")))]
struct Process {
    run: super::runner::Run,
    cursor: u64,
}

pub struct Session {
    pub generation: u64,
    pub output: RunOutput,
    started: Instant,
    stop_requested: bool,
    #[cfg(not(any(target_family = "wasm", target_os = "ios", target_os = "android")))]
    process: Option<Process>,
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
        RunOutput {
            language: o.language,
            items: o.items.iter().map(trim_for_storage).collect(),
            dropped: o.dropped,
            result: o.result.clone(),
        }
    }

    pub fn running(&self) -> bool {
        self.output.result.is_none()
    }

    pub fn cancelled(&self) -> bool {
        self.output
            .result
            .as_ref()
            .map_or(self.stop_requested, |result| result.cancelled)
    }

    fn cancel(&mut self) {
        if self.running() {
            self.stop_requested = true;
            #[cfg(not(any(target_family = "wasm", target_os = "ios", target_os = "android")))]
            if let Some(process) = &self.process {
                process.run.cancel();
            }
        }
    }

    /// A finished run with backlog is drained at once.
    #[cfg(not(any(target_family = "wasm", target_os = "ios", target_os = "android")))]
    fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Some(process) = &mut self.process {
            let poll = process.run.poll(process.cursor);
            process.cursor = poll.next_cursor;
            changed |= !poll.items.is_empty() || poll.skipped > 0 || poll.finished;
            let backlog = poll.finished && !poll.items.is_empty();
            self.apply_poll(poll);
            if !backlog {
                break;
            }
        }
        changed
    }

    /// Takes in one poll of the run; true once the run is finished and fully drained, after which the session holds its result.
    fn apply_poll(&mut self, poll: Poll) -> bool {
        if !self.running() {
            return true;
        }
        if poll.skipped > 0 {
            self.append(
                [stderr(format!("… {} lines skipped", poll.skipped))],
                MAX_BYTES,
            );
        }
        let drained = poll.items.is_empty();
        let items = poll.items.into_iter().map(|item| match item {
            RawItem::Line { stream, text } => RunItem::Line { stream, text },
            RawItem::Display { bundle } => parse_display(&bundle)
                .unwrap_or_else(|| stderr("[unreadable display output]".into())),
        });
        self.append(items, MAX_BYTES);
        let done = poll.finished && drained;
        if done {
            self.end(poll.exit_code, poll.error);
        }
        done
    }

    /// Ends a run: notes a failure as a stderr line and records the result.
    fn end(&mut self, exit_code: Option<i32>, error: Option<String>) {
        if !self.running() {
            return;
        }
        #[cfg(not(any(target_family = "wasm", target_os = "ios", target_os = "android")))]
        self.process.take();
        let duration_ms = self.started.elapsed().as_millis() as u64;
        let cancelled = std::mem::take(&mut self.stop_requested);
        match &error {
            Some(e) => self.append([stderr(e.clone())], MAX_BYTES),
            None if exit_code != Some(0) => self.append(
                [stderr(format!(
                    "Process exited with code {}",
                    exit_code.map_or("null".into(), |c| c.to_string())
                ))],
                MAX_BYTES,
            ),
            None => {}
        }
        self.output.result = Some(RunResult {
            exit_code,
            duration_ms,
            error,
            cancelled,
        });
    }
}

/// Run sessions keyed by code node; in memory only, never persisted or synced.
#[derive(Default)]
pub struct Store {
    sessions: HashMap<Id, Session>,
    generation: u64,
}

fn stderr(text: String) -> RunItem {
    RunItem::Line {
        stream: Stream::Stderr,
        text,
    }
}

impl Store {
    pub fn get(&self, id: Id) -> Option<&Session> {
        self.sessions.get(&id)
    }

    /// Start a session fed by direct polls. Replacing an existing session drops its process.
    pub fn start(&mut self, id: Id, language: Lang) {
        self.begin(id, language);
    }

    fn begin(&mut self, id: Id, language: Lang) -> &mut Session {
        let output = RunOutput {
            language,
            items: Vec::new(),
            dropped: 0,
            result: None,
        };
        self.generation += 1;
        self.sessions
            .entry(id)
            .insert_entry(Session {
                generation: self.generation,
                output,
                started: Instant::now(),
                stop_requested: false,
                bytes: 0,
                #[cfg(not(any(
                    target_family = "wasm",
                    target_os = "ios",
                    target_os = "android"
                )))]
                process: None,
            })
            .into_mut()
    }

    pub(super) fn execute(&mut self, id: Id, language: Lang, source: &str) {
        let session = self.begin(id, language);
        #[cfg(not(any(target_family = "wasm", target_os = "ios", target_os = "android")))]
        match super::runner::start(language.name(), source) {
            Ok(run) => session.process = Some(Process { run, cursor: 0 }),
            Err(error) => session.end(None, Some(error)),
        }
        #[cfg(any(target_family = "wasm", target_os = "ios", target_os = "android"))]
        {
            let _ = source;
            session.end(
                None,
                Some("Running code is not supported on this platform.".into()),
            );
        }
    }

    pub(super) fn live(&self) -> bool {
        self.sessions.values().any(Session::running)
    }

    pub(super) fn poll(&mut self) -> bool {
        #[cfg(not(any(target_family = "wasm", target_os = "ios", target_os = "android")))]
        {
            let mut changed = false;
            for session in self.sessions.values_mut() {
                changed |= session.poll();
            }
            changed
        }
        #[cfg(any(target_family = "wasm", target_os = "ios", target_os = "android"))]
        false
    }

    pub fn append(&mut self, id: Id, items: impl IntoIterator<Item = RunItem>) {
        if let Some(s) = self.sessions.get_mut(&id).filter(|s| s.running()) {
            s.append(items, MAX_BYTES);
        }
    }

    pub fn ids(&self) -> Vec<Id> {
        self.sessions.keys().copied().collect()
    }

    pub(super) fn retain(&mut self, keep: impl Fn(Id) -> bool) {
        self.sessions.retain(|id, _| keep(*id));
    }

    pub fn remove(&mut self, id: Id) -> bool {
        self.sessions.remove(&id).is_some()
    }

    /// Keep polling after a stop request so the last buffered output reaches the card.
    pub fn cancel(&mut self, id: Id) {
        if let Some(s) = self.sessions.get_mut(&id) {
            s.cancel();
        }
    }

    pub fn apply_poll(&mut self, id: Id, poll: Poll) -> bool {
        self.sessions
            .get_mut(&id)
            .is_some_and(|s| s.apply_poll(poll))
    }

    pub fn end(&mut self, id: Id, exit_code: Option<i32>, error: Option<String>) {
        if let Some(s) = self.sessions.get_mut(&id) {
            s.end(exit_code, error);
        }
    }
}

#[test]
fn byte_eviction_includes_nested_metadata_and_survives_detach() {
    let mut store = Store::default();
    let id = Id {
        client: 1,
        counter: 1,
    };
    store.start(id, Lang::Python);
    let session = store.sessions.get_mut(&id).unwrap();
    let rich = parse_display(
        r#"{"data":{"text/html":"chart"},"metadata":{"text/html":{"rows":[1,2,3]}}}"#,
    )
    .unwrap();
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

#[cfg(all(test, unix, not(any(target_os = "ios", target_os = "android"))))]
mod tests {
    use super::*;
    use std::{sync::atomic::Ordering::Relaxed, thread, time::Duration};

    const NODE: Id = Id {
        client: 1,
        counter: 1,
    };

    #[test]
    fn replacing_removing_and_ending_sessions_drop_their_process() {
        let mut store = Store::default();
        let launch = |store: &mut Store| {
            store.execute(NODE, Lang::Bash, "sleep 30; echo stale");
            store
                .get(NODE)
                .unwrap()
                .process
                .as_ref()
                .unwrap()
                .run
                .cancellation_flag()
        };
        let first = launch(&mut store);
        let second = launch(&mut store);
        assert!(first.load(Relaxed));
        assert!(!second.load(Relaxed));
        assert!(store.remove(NODE));
        assert!(second.load(Relaxed));
        assert!(!store.live());

        let third = launch(&mut store);
        store.end(NODE, Some(0), None);
        assert!(third.load(Relaxed));
        store.cancel(NODE);
        assert!(!store.get(NODE).unwrap().cancelled());
        assert!(!store.live());
    }

    #[test]
    fn cancellation_drains_the_owned_cursor_once_and_preserves_the_result() {
        if std::process::Command::new("bash")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let mut store = Store::default();
        store.execute(NODE, Lang::Bash, "echo ready; sleep 30; echo stale");
        let start = Instant::now();
        while store.get(NODE).unwrap().output.items.is_empty() {
            assert!(start.elapsed() < Duration::from_secs(5));
            store.poll();
            thread::sleep(Duration::from_millis(10));
        }
        store.cancel(NODE);
        assert!(store.live());
        while store.live() {
            assert!(start.elapsed() < Duration::from_secs(5));
            store.poll();
            thread::sleep(Duration::from_millis(10));
        }
        let session = store.get(NODE).unwrap();
        assert!(session.process.is_none());
        assert!(session.output.result.as_ref().unwrap().cancelled);
        let stdout = session
            .output
            .items
            .iter()
            .filter_map(|item| match item {
                RunItem::Line {
                    stream: Stream::Stdout,
                    text,
                } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(stdout, ["ready"]);
        assert!(!store.poll());
    }
}
