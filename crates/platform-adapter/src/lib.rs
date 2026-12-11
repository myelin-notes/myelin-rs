//! gpui-ce platform backend that runs this app on iOS and Android. Design: docs/platform-adapter.md.

pub mod back;
mod bridge;
pub mod folders;
pub mod handwriting;
pub mod insets;
pub mod lifecycle;
pub mod pen;
pub mod pencil;
pub mod store;
pub mod tablet;
pub mod touch;
mod subscriber;
pub mod web_auth;

// `test`: android/convert.rs is pure and its tests run on the host.
#[cfg(any(test, target_os = "android"))]
mod android;
// `test`: ios/convert.rs is pure and its tests run on the host.
#[cfg(any(test, target_os = "ios"))]
mod ios;

/// Mobile counterpart of `gpui_platform::application()`.
#[cfg(any(target_os = "ios", target_os = "android"))]
pub fn application() -> gpui::Application {
    #[cfg(target_os = "ios")]
    return ios::application();
    #[cfg(target_os = "android")]
    return android::application();
}

/// The OS "reduce motion" accessibility setting; Android has no such flag, so it means animations are turned off.
pub fn reduce_motion() -> bool {
    #[cfg(target_os = "macos")]
    return objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    #[cfg(target_os = "ios")]
    return objc2_ui_kit::UIAccessibilityIsReduceMotionEnabled();
    #[cfg(target_os = "android")]
    return android::host::animations_disabled();
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "android")))]
    return false;
}

/// Exports `$run` as `mobl_main`, which the Swift/Kotlin shell calls once per process.
/// `$run` must return the `gpui::ApplicationHandle` from `Application::run`.
#[macro_export]
macro_rules! main {
    ($run:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn mobl_main() {
            // Android's run loop is the Activity's, so `run` returns; dropping the handle would release the app.
            ::std::mem::forget($run());
        }
    };
}
