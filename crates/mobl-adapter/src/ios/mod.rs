//! iOS backend. Owned by the iOS agent; see docs/mobl-adapter.md.

mod dispatcher;
mod ffi;
mod logging;
mod platform;
mod window;

pub(crate) fn application() -> gpui::Application {
    logging::init();
    gpui::Application::with_platform(std::rc::Rc::new(platform::IosPlatform::new()))
}

pub(crate) fn invoke(_id: u64, method: &str, _args: &str) -> anyhow::Result<()> {
    anyhow::bail!("{method}: bridge not implemented yet")
}
