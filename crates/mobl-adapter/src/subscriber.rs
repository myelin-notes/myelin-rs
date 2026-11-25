use std::sync::Mutex;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// A single-subscriber event stream that platform code feeds from any thread.
pub(crate) struct Subscriber<T> {
    tx: Mutex<Option<UnboundedSender<T>>>,
    /// Set for state streams: the latest event, replayed to a new subscriber.
    latest: Option<Mutex<Option<T>>>,
}

impl<T: Clone> Subscriber<T> {
    pub(crate) const fn new() -> Self {
        Self {
            tx: Mutex::new(None),
            latest: None,
        }
    }

    /// A stream whose new subscriber first receives the latest event, e.g. the current phase.
    pub(crate) const fn replaying() -> Self {
        Self {
            tx: Mutex::new(None),
            latest: Some(Mutex::new(None)),
        }
    }

    /// Replaces any earlier subscriber.
    pub(crate) fn subscribe(&self) -> UnboundedReceiver<T> {
        let (tx, rx) = unbounded();
        let mut slot = self.tx.lock().unwrap();
        if let Some(latest) = self.latest.as_ref().and_then(|l| l.lock().unwrap().clone()) {
            tx.unbounded_send(latest).ok();
        }
        *slot = Some(tx);
        rx
    }

    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    pub(crate) fn emit(&self, event: T) {
        let slot = self.tx.lock().unwrap();
        if let Some(latest) = &self.latest {
            *latest.lock().unwrap() = Some(event.clone());
        }
        if let Some(tx) = &*slot {
            tx.unbounded_send(event).ok();
        }
    }
}

#[cfg(test)]
#[path = "tests/subscriber.rs"]
mod tests;
