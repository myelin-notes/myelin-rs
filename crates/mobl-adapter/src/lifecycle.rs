//! App lifecycle and memory pressure. gpui-ce declares `Platform::on_app_lifecycle` and
//! `on_memory_warning`, but nothing in gpui registers them, so apps subscribe here instead.

use futures::channel::mpsc::UnboundedReceiver;
pub use gpui::AppLifecyclePhase;

use crate::subscriber::Subscriber;

pub(crate) static PHASES: Subscriber<AppLifecyclePhase> = Subscriber::replaying();
pub(crate) static MEMORY_WARNINGS: Subscriber<()> = Subscriber::new();

/// The current phase, then each change; replaces any earlier subscriber. Save user data on `Background`: the
/// process may be killed without further notice, and iOS suspends it within seconds.
pub fn subscribe() -> UnboundedReceiver<AppLifecyclePhase> {
    PHASES.subscribe()
}

/// One item per OS memory warning (iOS `didReceiveMemoryWarning`, Android `onTrimMemory`).
pub fn memory_warnings() -> UnboundedReceiver<()> {
    MEMORY_WARNINGS.subscribe()
}
