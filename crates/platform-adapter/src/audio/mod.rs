//! Decodes imported audio with the OS codecs, a block at a time; the stored bytes stay as they were imported.

use std::sync::Arc;

#[cfg(target_os = "android")]
#[path = "android.rs"]
mod os;
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[path = "apple.rs"]
mod os;
#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod os;
#[cfg(any(test, target_os = "macos", target_os = "ios"))]
mod webm;

/// Beyond this the platform resamples, since no output device needs more.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "windows"))]
const MAX_RATE: u32 = 48_000;

/// Audio decoded in front of a seek target and thrown away, so the codec has settled by the time it is reached.
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "windows",
    target_os = "android"
))]
const PREROLL_MS: u64 = 250;

/// An open decoder over one file. It belongs to the thread that opened it.
pub trait Decoder {
    fn rate(&self) -> u32;
    /// 1 or 2; further channels are mixed down or dropped by the platform.
    fn channels(&self) -> usize;
    /// Replaces `out` with the next interleaved samples, leaving it empty at the end.
    fn read(&mut self, out: &mut Vec<i16>) -> Result<(), String>;
    /// The next `read` starts at `frame`, or finds the end if that is past it.
    fn seek(&mut self, frame: u64) -> Result<(), String>;
}

pub fn open(bytes: Arc<[u8]>) -> Result<Box<dyn Decoder>, String> {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "windows",
        target_os = "android"
    ))]
    return os::open(bytes);
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "windows",
        target_os = "android"
    )))]
    {
        let _ = bytes;
        Err("no audio decoder on this platform".into())
    }
}
