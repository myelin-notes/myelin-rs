//! Decodes imported audio with the OS codecs; the stored bytes stay as they were imported.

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

pub struct Decoded {
    /// Interleaved.
    pub samples: Vec<i16>,
    pub rate: u32,
    /// 1 or 2; further channels are mixed down or dropped by the platform.
    pub channels: usize,
}

pub fn decode(bytes: &[u8]) -> Result<Decoded, String> {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "windows",
        target_os = "android"
    ))]
    return os::decode(bytes);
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
