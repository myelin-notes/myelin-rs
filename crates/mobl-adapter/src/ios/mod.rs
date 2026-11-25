//! iOS backend. Owned by the iOS agent; see docs/mobl-adapter.md.
//!
//! Only `convert` (pure conversions) builds off iOS, for host unit tests.

#[cfg(any(test, target_os = "ios"))]
mod convert;
#[cfg(target_os = "ios")]
mod dispatcher;
#[cfg(target_os = "ios")]
mod ffi;
#[cfg(target_os = "ios")]
mod input;
#[cfg(target_os = "ios")]
mod logging;
#[cfg(target_os = "ios")]
mod platform;
#[cfg(target_os = "ios")]
mod text;
#[cfg(target_os = "ios")]
mod window;

#[cfg(target_os = "ios")]
pub(crate) fn application() -> gpui::Application {
    logging::init();
    gpui::Application::with_platform(std::rc::Rc::new(platform::IosPlatform::new()))
}

#[cfg(target_os = "ios")]
pub(crate) fn invoke(_id: u64, method: &str, _args: &str) -> anyhow::Result<()> {
    anyhow::bail!("{method}: bridge not implemented yet")
}
