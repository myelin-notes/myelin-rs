//! Rust → Kotlin calls into `MoblBridge`'s `@JvmStatic` functions. UI thread only.

use std::sync::OnceLock;

use ::jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JClass, JValue},
};

static HOST: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();

/// Caches `MoblBridge`: `FindClass` on a thread with no Java frame (a looper or choreographer
/// callback) can't see app classes, so look it up from `MoblBridge.start`.
pub(super) fn init(env: &mut JNIEnv, class: &JClass) {
    let class = env.new_global_ref(class).expect("global ref to MoblBridge");
    HOST.set((env.get_java_vm().expect("JavaVM"), class)).ok();
}

fn call(name: &str, sig: &str, args: &[JValue]) {
    let Some((vm, class)) = HOST.get() else {
        return;
    };
    let result = vm.attach_current_thread().and_then(|mut env| {
        // SAFETY: `class` is the global ref to a `java.lang.Class`.
        let class = unsafe { JClass::from_raw(class.as_obj().as_raw()) };
        env.call_static_method(class, name, sig, args)
    });
    if let Err(error) = result {
        log::error!("MoblBridge.{name}: {error}");
    }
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
