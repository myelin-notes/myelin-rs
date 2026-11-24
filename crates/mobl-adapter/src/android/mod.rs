//! Android backend. Owned by the Android agent; see docs/mobl-adapter.md.

mod dispatcher;
mod jni;
mod platform;
mod window;

use std::rc::Rc;

/// Called from `mobl_main` on the UI thread, which becomes gpui's main thread.
pub(crate) fn application() -> gpui::Application {
    gpui::Application::with_platform(Rc::new(platform::AndroidPlatform::new()))
}

pub(crate) fn invoke(_id: u64, method: &str, _args: &str) -> anyhow::Result<()> {
    anyhow::bail!("{method}: bridge not implemented yet")
}
