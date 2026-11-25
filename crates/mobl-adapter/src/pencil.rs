//! Apple Pencil double-tap and squeeze (iOS only). Port of myelin's `tauri-plugin-pencil`.

use futures::channel::mpsc::UnboundedReceiver;
use serde::Deserialize;

use crate::subscriber::Subscriber;

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PencilGesture {
    pub kind: PencilGestureKind,
    /// The user's system setting for this gesture.
    pub action: PencilAction,
    /// Hover position in window coordinates, when the pencil is in hover range (iOS 17.5+).
    pub x: Option<f32>,
    pub y: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PencilGestureKind {
    DoubleTap,
    Squeeze,
}

/// `ignore` and `runSystemShortcut` are never sent: the first is the user opting out, the second the system's to run.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PencilAction {
    SwitchEraser,
    SwitchPrevious,
    ShowColorPalette,
    ShowInkAttributes,
    ShowContextualPalette,
}

static GESTURES: Subscriber<PencilGesture> = Subscriber::new();

/// Starts delivering gestures, replacing any earlier subscriber. Never yields off iOS.
pub fn subscribe() -> UnboundedReceiver<PencilGesture> {
    GESTURES.subscribe()
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn emit(json: &str) {
    match serde_json::from_str(json) {
        Ok(gesture) => GESTURES.emit(gesture),
        Err(error) => log::error!("pencil gesture {json}: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_swift_payload() {
        let gesture: PencilGesture = serde_json::from_str(
            r#"{"kind":"squeeze","action":"showContextualPalette","x":10.5,"y":null}"#,
        )
        .unwrap();
        assert_eq!(gesture.kind, PencilGestureKind::Squeeze);
        assert_eq!(gesture.action, PencilAction::ShowContextualPalette);
        assert_eq!((gesture.x, gesture.y), (Some(10.5), None));
    }
}
