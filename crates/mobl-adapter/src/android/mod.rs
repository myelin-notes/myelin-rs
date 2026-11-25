//! Android backend. Owned by the Android agent; see docs/mobl-adapter.md.
//!
//! Only `convert` (pure conversions) builds off Android, for host unit tests.

#[cfg(any(test, target_os = "android"))]
mod convert;
#[cfg(target_os = "android")]
mod dispatcher;
#[cfg(target_os = "android")]
mod host;
#[cfg(target_os = "android")]
mod input;
#[cfg(target_os = "android")]
mod jni;
#[cfg(target_os = "android")]
mod platform;
#[cfg(target_os = "android")]
mod window;

/// Called from `mobl_main` on the UI thread, which becomes gpui's main thread.
#[cfg(target_os = "android")]
pub(crate) fn application() -> gpui::Application {
    gpui::Application::with_platform(std::rc::Rc::new(platform::AndroidPlatform::new()))
}

#[cfg(target_os = "android")]
pub(crate) fn invoke(id: u64, method: &str, args: &str) -> anyhow::Result<()> {
    anyhow::ensure!(host::invoke(id, method, args), "{method}: no Kotlin bridge");
    Ok(())
}

#[cfg(target_os = "android")]
pub(crate) fn set_back_enabled(enabled: bool) {
    host::back_enabled(enabled);
}
