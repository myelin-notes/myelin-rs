use std::sync::Mutex;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// A single-subscriber event stream that platform code feeds from any thread.
pub(crate) struct Subscriber<T>(Mutex<Option<UnboundedSender<T>>>);

impl<T> Subscriber<T> {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// Replaces any earlier subscriber.
    pub(crate) fn subscribe(&self) -> UnboundedReceiver<T> {
        let (tx, rx) = unbounded();
        *self.0.lock().unwrap() = Some(tx);
        rx
    }

    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    pub(crate) fn emit(&self, event: T) {
        if let Some(tx) = &*self.0.lock().unwrap() {
            tx.unbounded_send(event).ok();
        }
    }
}
