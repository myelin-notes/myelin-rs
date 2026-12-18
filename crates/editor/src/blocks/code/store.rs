use std::collections::HashMap;

use myelin_core::{
    block::Id,
    code::{Lang, RunItem, RunOutput, RunResult, Stream, parse_display},
};
use web_time::Instant;

use super::{Poll, RawItem};

const MAX_ITEMS: usize = 2000;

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
}

impl Session {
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
        self.sessions.insert(id, Session { generation: self.generation, output, started: Instant::now(), cancelled: false });
    }

    pub fn append(&mut self, id: Id, items: impl IntoIterator<Item = RunItem>) {
        let Some(s) = self.sessions.get_mut(&id) else { return };
        s.output.items.extend(items);
        let overflow = s.output.items.len().saturating_sub(MAX_ITEMS);
        s.output.items.drain(..overflow);
        s.output.dropped += overflow as u64;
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
