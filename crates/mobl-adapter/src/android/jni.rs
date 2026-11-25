//! JNI exports for `com.github.wintersteve25.mobl.MoblBridge`. All are called on the UI thread.

use ::jni::{
    JNIEnv,
    objects::{JClass, JObject},
    sys::{jboolean, jfloat, jint},
};
use gpui::AppLifecyclePhase;
use ndk::native_window::NativeWindow;

use super::{platform, window};

unsafe extern "C" {
    /// Exported by the app through `mobl_adapter::main!`.
    fn mobl_main();
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_start(
    _env: JNIEnv,
    _class: JClass,
) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("mobl"),
    );
    // Panics abort at the JNI boundary and stderr goes nowhere, so log them first.
    std::panic::set_hook(Box::new(|info| {
        log::error!("{info}\n{}", std::backtrace::Backtrace::force_capture());
    }));
    // SAFETY: `mobl_main` takes no arguments and is called once per process (MoblActivity).
    unsafe { mobl_main() };
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_surfaceCreated(
    env: JNIEnv,
    _class: JClass,
    surface: JObject,
) {
    // SAFETY: `env` is this thread's JNIEnv and `surface` a live `android.view.Surface`.
    let surface = unsafe { NativeWindow::from_surface(env.get_raw(), surface.as_raw()) };
    window::surface_created(surface.expect("Surface has an ANativeWindow"));
}

/// `width` and `height` are physical pixels; `density` is pixels per dp.
#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_surfaceChanged(
    _env: JNIEnv,
    _class: JClass,
    width: jint,
    height: jint,
    density: jfloat,
) -> jboolean {
    window::surface_changed(width, height, density).into()
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_surfaceDestroyed(
    _env: JNIEnv,
    _class: JClass,
) {
    window::surface_destroyed();
}

/// `phase` is one of `MoblBridge.PHASE_*`.
#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_lifecycle(
    _env: JNIEnv,
    _class: JClass,
    phase: jint,
) {
    platform::lifecycle(match phase {
        0 => AppLifecyclePhase::Active,
        1 => AppLifecyclePhase::Inactive,
        2 => AppLifecyclePhase::Background,
        3 => AppLifecyclePhase::Foreground,
        _ => panic!("MoblBridge.lifecycle: unknown phase {phase}"),
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_memoryWarning(
    _env: JNIEnv,
    _class: JClass,
) {
    platform::memory_warning();
}
