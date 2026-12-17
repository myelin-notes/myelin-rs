fn main() {
    // Wry child windows require X11. Prefer XWayland when both backends are available.
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty()) {
        // Before GPUI or any worker threads start.
        unsafe { std::env::remove_var("WAYLAND_DISPLAY") };
    }
    #[cfg(target_family = "wasm")]
    gpui_platform::web_init();
    let _app = client::run();
    // The browser event loop outlives `main` on wasm; keep the app alive.
    #[cfg(target_family = "wasm")]
    std::mem::forget(_app);
}
