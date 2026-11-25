//! JNI exports for `com.github.wintersteve25.mobl.MoblBridge`. All are called on the UI thread.

use ::jni::{
    JNIEnv,
    objects::{JClass, JObject},
    sys::{jboolean, jfloat, jint, jlong},
};
use gpui::AppLifecyclePhase;
use ndk::native_window::NativeWindow;

use super::{
    input::Pointer,
    platform,
    window::{self, current_window},
};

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

/// One sample of one pointer. `x`, `y` are view pixels; `time_ms` is `MotionEvent` event time.
#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_pointer(
    _env: JNIEnv,
    _class: JClass,
    phase: jint,
    id: jint,
    x: jfloat,
    y: jfloat,
    pressure: jfloat,
    tool: jint,
    tilt: jfloat,
    orientation: jfloat,
    time_ms: jlong,
) {
    if let Some(window) = current_window() {
        window.pointer(Pointer {
            phase,
            id,
            x,
            y,
            pressure,
            tool,
            tilt,
            orientation,
            time_ms,
        });
    }
}

/// `kind` is one of `MoblBridge.MOUSE_*`. Returns whether gpui handled it.
#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_mouse(
    _env: JNIEnv,
    _class: JClass,
    kind: jint,
    x: jfloat,
    y: jfloat,
    buttons: jint,
    dx: jfloat,
    dy: jfloat,
) -> jboolean {
    current_window()
        .is_some_and(|window| window.mouse(kind, x, y, buttons, dx, dy))
        .into()
}

/// A hardware `KeyEvent`. Returns whether gpui handled it; if not, the system gets it.
#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_key(
    _env: JNIEnv,
    _class: JClass,
    down: jboolean,
    code: jint,
    meta: jint,
    chars: jint,
    base: jint,
    repeat: jint,
) -> jboolean {
    current_window()
        .is_some_and(|window| window.key(down != 0, code, meta, chars as u32, base as u32, repeat))
        .into()
}
