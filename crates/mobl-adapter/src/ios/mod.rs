//! iOS backend. Owned by the iOS agent; see docs/mobl-adapter.md.

pub(crate) fn application() -> gpui::Application {
    todo!("M0: IosPlatform")
}

pub(crate) fn invoke(_id: u64, method: &str, _args: &str) -> anyhow::Result<()> {
    anyhow::bail!("{method}: bridge not implemented yet")
}
