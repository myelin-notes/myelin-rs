use std::{ffi::c_void, ptr::NonNull, time::Duration};

use dispatch2::{
    DispatchQueue, DispatchQueueGlobalPriority, DispatchTime, GlobalQueueIdentifier,
};
use gpui::{PlatformDispatcher, Priority, RunnableVariant};
use objc2::MainThreadMarker;

/// GCD dispatcher, as in `gpui_macos`: main queue for the UI thread, global queues for background.
pub(crate) struct IosDispatcher;

impl PlatformDispatcher for IosDispatcher {
    fn is_main_thread(&self) -> bool {
        MainThreadMarker::new().is_some()
    }

    fn dispatch(&self, runnable: RunnableVariant, priority: Priority) {
        let priority = match priority {
            Priority::RealtimeAudio => {
                panic!("RealtimeAudio priority should use spawn_realtime, not dispatch")
            }
            Priority::High => DispatchQueueGlobalPriority::High,
            Priority::Medium => DispatchQueueGlobalPriority::Default,
            Priority::Low => DispatchQueueGlobalPriority::Low,
        };
        let queue = DispatchQueue::global_queue(GlobalQueueIdentifier::Priority(priority));
        unsafe { queue.exec_async_f(context(runnable), trampoline) };
    }

    fn dispatch_on_main_thread(&self, runnable: RunnableVariant, _priority: Priority) {
        unsafe { DispatchQueue::main().exec_async_f(context(runnable), trampoline) };
    }

    fn dispatch_after(&self, duration: Duration, runnable: RunnableVariant) {
        let queue = DispatchQueue::global_queue(GlobalQueueIdentifier::Priority(
            DispatchQueueGlobalPriority::High,
        ));
        let when = DispatchTime::NOW.time(duration.as_nanos() as i64);
        unsafe { DispatchQueue::exec_after_f(when, &queue, context(runnable), trampoline) };
    }

    fn spawn_realtime(&self, f: Box<dyn FnOnce() + Send>) {
        std::thread::spawn(f);
    }
}

fn context(runnable: RunnableVariant) -> *mut c_void {
    runnable.into_raw().as_ptr().cast()
}

extern "C" fn trampoline(context: *mut c_void) {
    let runnable = unsafe { RunnableVariant::from_raw(NonNull::new_unchecked(context.cast())) };
    let location = runnable.metadata().location;
    let spawned = runnable.metadata().spawned;
    gpui::profiler::update_running_task(spawned, location);
    runnable.run();
    gpui::profiler::save_task_timing();
}
