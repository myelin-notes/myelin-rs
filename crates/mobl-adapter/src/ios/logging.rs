//! Routes `log` records and panics to the unified log through NSLog:
//! `xcrun simctl spawn booted log stream --predicate 'process == "Myelin"'`.

use objc2_foundation::{NSString, ns_string};

unsafe extern "C" {
    fn NSLog(format: *const NSString, ...);
}

struct NsLogger;

impl log::Log for NsLogger {
    // The `log` macros already filter by `max_level`.
    fn enabled(&self, _metadata: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        let message = format!("{} {}: {}", record.level(), record.target(), record.args());
        let message = NSString::from_str(&message);
        unsafe { NSLog(ns_string!("%@"), &*message as *const NSString) };
    }

    fn flush(&self) {}
}

pub(super) fn init() {
    if log::set_logger(&NsLogger).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("{info}");
        default_hook(info);
    }));
}
