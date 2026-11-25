//! Regions the system covers: safe area (status bar, notch, home indicator) and the soft
//! keyboard. gpui-ce never reads `PlatformWindow::insets`, so apps subscribe here instead.

use futures::channel::mpsc::UnboundedReceiver;
pub use gpui::WindowInsets;

use crate::subscriber::Subscriber;

pub(crate) static INSETS: Subscriber<WindowInsets> = Subscriber::replaying();

/// The current insets, then every change, including interpolated values while the keyboard
/// animates. Replaces any earlier subscriber. Pad content by `WindowInsets::effective()`.
pub fn subscribe() -> UnboundedReceiver<WindowInsets> {
    INSETS.subscribe()
}
