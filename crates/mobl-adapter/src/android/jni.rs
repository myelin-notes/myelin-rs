//! JNI exports for `com.github.wintersteve25.mobl.MoblBridge`. All are called on the UI thread.

use ::jni::{
    JNIEnv,
    objects::{JClass, JObject, JString},
    sys::{jboolean, jfloat, jint, jintArray, jlong, jstring},
};
use gpui::{AppLifecyclePhase, Edges};
use ndk::native_window::NativeWindow;

use super::{
    host,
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
    mut env: JNIEnv,
    class: JClass,
) {
    host::init(&mut env, &class);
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

/// Edges in physical pixels: `[left, top, right, bottom]` of each of the two insets.
#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_insets(
    env: JNIEnv,
    _class: JClass,
    safe: jintArray,
    ime: jintArray,
    density: jfloat,
) {
    // SAFETY: both are live `int[4]` from MoblSurfaceView.
    let edges = |array| {
        let array = unsafe { ::jni::objects::JIntArray::from_raw(array) };
        let mut e = [0; 4];
        env.get_int_array_region(&array, 0, &mut e).ok();
        Edges {
            left: e[0] as f32,
            top: e[1] as f32,
            right: e[2] as f32,
            bottom: e[3] as f32,
        }
    };
    window::insets_changed(edges(safe), edges(ime), density);
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_backPressed(
    _env: JNIEnv,
    _class: JClass,
) {
    window::back_pressed();
}

/// `[selection start, end, marked start, end, length]` (see `WindowInner::text_state`), or null
/// when no text field is focused.
#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_textState(
    env: JNIEnv,
    _class: JClass,
) -> jintArray {
    let Some(state) = current_window().and_then(|window| window.text_state()) else {
        return std::ptr::null_mut();
    };
    let array = env.new_int_array(5).expect("int[5]");
    env.set_int_array_region(&array, 0, &state).ok();
    array.into_raw()
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_textRange(
    env: JNIEnv,
    _class: JClass,
    start: jint,
    end: jint,
) -> jstring {
    current_window()
        .and_then(|window| window.text_range(start.max(0) as usize, end.max(0) as usize))
        .and_then(|text| env.new_string(text).ok())
        .map_or(std::ptr::null_mut(), JString::into_raw)
}

/// `start` < 0 means no range.
#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_textReplace(
    mut env: JNIEnv,
    _class: JClass,
    start: jint,
    end: jint,
    text: JString,
) {
    if let (Some(window), Ok(text)) = (current_window(), env.get_string(&text)) {
        window.text_replace(range(start, end), &String::from(text));
    }
}

/// `start` < 0 means no range; `sel_start`..`sel_end` is relative to `text`.
#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_textMark(
    mut env: JNIEnv,
    _class: JClass,
    start: jint,
    end: jint,
    text: JString,
    sel_start: jint,
    sel_end: jint,
) {
    if let (Some(window), Ok(text)) = (current_window(), env.get_string(&text)) {
        let selection = sel_start.max(0) as usize..sel_end.max(0) as usize;
        window.text_mark(range(start, end), &String::from(text), selection);
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_textUnmark(
    _env: JNIEnv,
    _class: JClass,
) {
    if let Some(window) = current_window() {
        window.text_unmark();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_textSelect(
    _env: JNIEnv,
    _class: JClass,
    start: jint,
    end: jint,
) {
    if let Some(window) = current_window() {
        window.text_select(start.max(0) as usize..end.max(0) as usize);
    }
}

/// Answers `bridge::call` number `id`; exactly one of `ok` (JSON) and `err` is non-null.
#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_complete(
    mut env: JNIEnv,
    _class: JClass,
    id: jlong,
    ok: JString,
    err: JString,
) {
    let mut text = |string: &JString| {
        (!string.is_null()).then(|| env.get_string(string).map(String::from).unwrap_or_default())
    };
    let result = match text(&err) {
        Some(err) => Err(err),
        None => Ok(text(&ok).unwrap_or_else(|| "null".into())),
    };
    crate::bridge::complete(id as u64, result);
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_openUrl(
    mut env: JNIEnv,
    _class: JClass,
    url: JString,
) {
    if let Ok(url) = env.get_string(&url) {
        platform::open_url_received(url.into());
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_appearanceChanged(
    _env: JNIEnv,
    _class: JClass,
) {
    platform::appearance_changed();
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_thermalChanged(
    _env: JNIEnv,
    _class: JClass,
) {
    platform::thermal_changed();
}

fn range(start: jint, end: jint) -> Option<std::ops::Range<usize>> {
    (start >= 0).then(|| start as usize..end.max(start) as usize)
}
