//! Android backend; see docs/platform-adapter.md.
//!
//! Only `convert` (pure conversions) builds off Android, for host unit tests.

#[cfg(any(test, target_os = "android"))]
#[cfg_attr(not(target_os = "android"), allow(dead_code))] // host tests cover only part of it
mod convert;
#[cfg(target_os = "android")]
mod dispatcher;
#[cfg(target_os = "android")]
pub(crate) mod host;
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

#[cfg(target_os = "android")]
pub(crate) mod output;
