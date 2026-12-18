//! Rust → Kotlin calls into `MoblBridge`'s `@JvmStatic` functions. UI thread only.

use std::sync::OnceLock;

use ::jni::{
    JNIEnv, JavaVM,
    errors::Result,
    objects::{GlobalRef, JClass, JString, JValue},
};

static HOST: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();

/// Caches `MoblBridge`: `FindClass` on a thread with no Java frame (a looper or choreographer
/// callback) can't see app classes, so look it up from `MoblBridge.start`.
pub(super) fn init(env: &mut JNIEnv, class: &JClass) {
    let class = env.new_global_ref(class).expect("global ref to MoblBridge");
    HOST.set((env.get_java_vm().expect("JavaVM"), class)).ok();
}

/// Runs `f` with `MoblBridge`'s class on an attached thread. `None` when it fails or before `init`.
fn with_bridge<T>(name: &str, f: impl FnOnce(&mut JNIEnv, JClass) -> Result<T>) -> Option<T> {
    let (vm, class) = HOST.get()?;
    let result = vm.attach_current_thread().and_then(|mut env| {
        // SAFETY: `class` is the global ref to a `java.lang.Class`.
        let class = unsafe { JClass::from_raw(class.as_obj().as_raw()) };
        let result = f(&mut env, class);
        // A pending Java exception would make the next JNI call abort.
        if result.is_err() {
            env.exception_clear().ok();
        }
        result
    });
    result
        .inspect_err(|error| log::error!("MoblBridge.{name}: {error}"))
        .ok()
}

fn call(name: &str, sig: &str, args: &[JValue]) {
    with_bridge(name, |env, class| {
        env.call_static_method(class, name, sig, args).map(drop)
    });
}

pub(super) fn text_input_config(input_type: i32, ime_options: i32) {
    call(
        "textInputConfig",
        "(II)V",
        &[JValue::Int(input_type), JValue::Int(ime_options)],
    );
}

pub(super) fn text_input_active(active: bool) {
    call("textInputActive", "(Z)V", &[JValue::Bool(active.into())]);
}

pub(super) fn text_state_changed() {
    call("textStateChanged", "()V", &[]);
}

pub(super) fn back_enabled(enabled: bool) {
    call("backEnabled", "(Z)V", &[JValue::Bool(enabled.into())]);
}

/// A synchronous service call (`MoblBridge.sync`). `None` when Kotlin returns null or throws.
pub(super) fn sync(method: &str, arg: &str) -> Option<String> {
    with_bridge("sync", |env, class| {
        let (method, arg) = (env.new_string(method)?, env.new_string(arg)?);
        let result = env
            .call_static_method(
                class,
                "sync",
                "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&method), JValue::Object(&arg)],
            )?
            .l()?;
        if result.is_null() {
            return Ok(None);
        }
        Ok(Some(String::from(env.get_string(&JString::from(result))?)))
    })
    .flatten()
}

/// `Settings.Global.animator_duration_scale == 0`, which is how Android's "remove animations" and battery saver apply.
pub(crate) fn animations_disabled() -> bool {
    with_bridge("animations_disabled", |env, _| {
        let app = env
            .call_static_method(
                "android/app/ActivityThread",
                "currentApplication",
                "()Landroid/app/Application;",
                &[],
            )?
            .l()?;
        let resolver = env
            .call_method(
                &app,
                "getContentResolver",
                "()Landroid/content/ContentResolver;",
                &[],
            )?
            .l()?;
        let key = env.new_string("animator_duration_scale")?;
        env.call_static_method(
            "android/provider/Settings$Global",
            "getFloat",
            "(Landroid/content/ContentResolver;Ljava/lang/String;F)F",
            &[
                JValue::Object(&resolver),
                JValue::Object(&key),
                JValue::Float(1.0),
            ],
        )?
        .f()
        .map(|scale| scale == 0.0)
    })
    .unwrap_or(false)
}

/// Starts the feature call `id` (see `bridge::call`); Kotlin answers through `MoblBridge.complete`.
pub(super) fn invoke(id: u64, method: &str, args: &str) -> bool {
    with_bridge("invoke", |env, class| {
        let (method, args) = (env.new_string(method)?, env.new_string(args)?);
        env.call_static_method(
            class,
            "invoke",
            "(JLjava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Long(id as i64),
                JValue::Object(&method),
                JValue::Object(&args),
            ],
        )
        .map(drop)
    })
    .is_some()
}
