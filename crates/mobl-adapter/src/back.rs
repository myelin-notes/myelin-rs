//! System back (Android back button/gesture; iOS has none). gpui-ce never registers the
//! platform's back handler, so apps use this instead.

use futures::channel::mpsc::UnboundedReceiver;

use crate::subscriber::Subscriber;

pub(crate) static PRESSES: Subscriber<()> = Subscriber::new();

/// One item per back press, delivered only while [`set_enabled`] is true. Replaces any
/// earlier subscriber.
pub fn subscribe() -> UnboundedReceiver<()> {
    PRESSES.subscribe()
}

/// Whether the app handles back right now (e.g. navigation depth > 0). While false, the system
/// handles it and backgrounds the app.
pub fn set_enabled(enabled: bool) {
    #[cfg(target_os = "android")]
    crate::android::set_back_enabled(enabled);
    #[cfg(not(target_os = "android"))]
    let _ = enabled;
}
