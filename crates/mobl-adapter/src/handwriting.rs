//! Handwriting recognition via ML Kit Digital Ink (Android only). Port of myelin's `tauri-plugin-handwriting`.

use anyhow::Result;
use serde_json::json;

/// Returns one string per line, in order. Each line is a list of strokes; each stroke is flat
/// `[x, y, x, y, …]`. The first call downloads the ~20MB model for the device language.
pub async fn recognize(lines: Vec<Vec<Vec<f32>>>) -> Result<Vec<String>> {
    crate::bridge::call("handwriting.recognize", json!({ "lines": lines })).await
}
