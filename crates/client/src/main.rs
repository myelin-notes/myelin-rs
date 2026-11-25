fn main() {
    #[cfg(target_family = "wasm")]
    gpui_platform::web_init();
    let _app = client::run();
    // The browser event loop outlives `main` on wasm; keep the app alive.
    #[cfg(target_family = "wasm")]
    std::mem::forget(_app);
}
