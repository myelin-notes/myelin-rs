use jni::{JNIEnv, objects::JClass};
use serde_json::json;
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::atomic::{AtomicI32, Ordering},
};

type Resize = Box<dyn Fn(i32)>;
thread_local! {
    static HANDLERS: RefCell<HashMap<i32, Resize>> = RefCell::default();
}

pub struct OutputView(i32);

impl OutputView {
    pub fn new(page: &str, resize: impl Fn(i32) + 'static) -> Option<Self> {
        static NEXT: AtomicI32 = AtomicI32::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        super::host::sync("output", &json!({"id":id,"page":page}).to_string())?;
        HANDLERS.with_borrow_mut(|map| map.insert(id, Box::new(resize)));
        Some(Self(id))
    }
    pub fn place(
        &self,
        bounds: [i32; 4],
        scale: f32,
        zoom: f32,
        clip: i32,
        mask: &[[i32; 4]],
    ) -> bool {
        super::host::sync(
            "output",
            &json!({"id":self.0,"bounds":bounds,"scale":scale,"zoom":zoom,"clip":clip,"mask":mask})
                .to_string(),
        )
        .is_some()
    }
    pub fn hide(&self) {
        super::host::sync("output", &json!({"id":self.0}).to_string());
    }
}

impl Drop for OutputView {
    fn drop(&mut self) {
        HANDLERS.with_borrow_mut(|map| map.remove(&self.0));
        super::host::sync("output", &json!({"id":self.0,"drop":true}).to_string());
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_github_wintersteve25_mobl_MoblBridge_outputHeight(
    _env: JNIEnv,
    _class: JClass,
    id: i32,
    height: i32,
) {
    HANDLERS.with_borrow(|map| {
        if let Some(resize) = map.get(&id) {
            resize(height);
        }
    });
}
