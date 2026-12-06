//! Every env var the app reads. Add new ones here.

use std::sync::LazyLock;

/// Debug builds only: lay out as a tablet regardless of device.
pub static FORCE_TABLET_LAYOUT: LazyLock<bool> = LazyLock::new(|| cfg!(debug_assertions) && std::env::var_os("MYELIN_FORCE_TABLET_LAYOUT").is_some());
