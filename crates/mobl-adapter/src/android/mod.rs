//! Android backend. Owned by the Android agent; see docs/mobl-adapter.md.

pub(crate) fn application() -> gpui::Application {
    todo!("M0: AndroidPlatform")
}

pub(crate) fn invoke(_id: u64, method: &str, _args: &str) -> anyhow::Result<()> {
    anyhow::bail!("{method}: bridge not implemented yet")
}
