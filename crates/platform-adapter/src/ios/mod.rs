//! iOS backend; see docs/platform-adapter.md.
//!
//! Only `convert` (pure conversions) builds off iOS, for host unit tests.

#[cfg(any(test, target_os = "ios"))]
#[cfg_attr(not(target_os = "ios"), allow(dead_code))] // host tests cover only part of it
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
mod native;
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
pub(crate) use native::invoke;
