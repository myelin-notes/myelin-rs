use std::sync::Mutex;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// An event stream to every subscriber that platform code feeds from any thread.
pub(crate) struct Subscriber<T> {
    tx: Mutex<Vec<UnboundedSender<T>>>,
    /// Set for state streams: the latest event, replayed to a new subscriber.
    latest: Option<Mutex<Option<T>>>,
}

impl<T: Clone> Subscriber<T> {
    pub(crate) const fn new() -> Self {
        Self {
            tx: Mutex::new(Vec::new()),
            latest: None,
        }
    }

    /// A stream whose new subscriber first receives the latest event, e.g. the current phase.
    pub(crate) const fn replaying() -> Self {
        Self {
            tx: Mutex::new(Vec::new()),
            latest: Some(Mutex::new(None)),
        }
    }

    /// Dropping the receiver unsubscribes.
    pub(crate) fn subscribe(&self) -> UnboundedReceiver<T> {
        let (tx, rx) = unbounded();
        let mut slot = self.tx.lock().unwrap();
        if let Some(latest) = self.latest.as_ref().and_then(|l| l.lock().unwrap().clone()) {
            tx.unbounded_send(latest).ok();
        }
        slot.retain(|tx| !tx.is_closed());
        slot.push(tx);
        rx
    }

    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    pub(crate) fn emit(&self, event: T) {
        let mut slot = self.tx.lock().unwrap();
        if let Some(latest) = &self.latest {
            *latest.lock().unwrap() = Some(event.clone());
        }
        slot.retain(|tx| tx.unbounded_send(event.clone()).is_ok());
    }
}

#[cfg(test)]
#[path = "tests/subscriber.rs"]
mod tests;
