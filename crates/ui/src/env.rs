//! Every env var the app reads. Add new ones here; local values live in the gitignored `.cargo/config.toml` `[env]` table.

use std::sync::LazyLock;

/// Debug builds only: lay out as a tablet regardless of device.
pub static FORCE_TABLET_LAYOUT: LazyLock<bool> = LazyLock::new(|| {
    cfg!(debug_assertions) && std::env::var_os("MYELIN_FORCE_TABLET_LAYOUT").is_some()
});

pub const GITHUB_CLIENT_ID: &str = match option_env!("MYELIN_GITHUB_CLIENT_ID") {
    Some(id) => id,
    None => "Ov23lio3GBRJhHIcx6ow",
};
// GitHub demands a secret even on PKCE; it has no default and ships only through the build environment.
pub const GITHUB_CLIENT_SECRET: &str = match option_env!("MYELIN_GITHUB_CLIENT_SECRET") {
    Some(secret) => secret,
    None => "",
};
