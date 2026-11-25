use std::{
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use gpui::{PlatformDispatcher, Priority, RunnableVariant};
use ndk::looper::{FdEvent, ThreadLooper};

const MIN_THREADS: usize = 2;

/// Main-thread work runs on the UI thread's `ALooper`, woken through an eventfd. Background work
/// runs on a worker pool and timers on one timer thread, as in `gpui_linux`. gpui's priority
/// queue is not built for Android, so both queues are FIFO (`gpui_macos` ignores main-thread
/// priority too).
pub(crate) struct AndroidDispatcher {
    main_sender: mpsc::Sender<RunnableVariant>,
    wake_fd: OwnedFd,
    background_sender: mpsc::Sender<RunnableVariant>,
    timer_sender: mpsc::Sender<(Instant, RunnableVariant)>,
    main_thread_id: thread::ThreadId,
}

impl AndroidDispatcher {
    /// Must be called on the UI thread, whose looper then runs main-thread work.
    pub(crate) fn new() -> Self {
        let (main_sender, main_receiver) = mpsc::channel::<RunnableVariant>();
        // SAFETY: eventfd returns a new fd that nothing else owns, or -1.
        let raw = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        assert!(raw >= 0, "eventfd failed");
        let wake_fd = unsafe { OwnedFd::from_raw_fd(raw) };
        // The fd stays registered for the life of the process: the platform is never dropped.
        ThreadLooper::for_thread()
            .expect("the UI thread has a looper")
            .add_fd_with_callback(wake_fd.as_fd(), FdEvent::INPUT, move |fd, _| {
                let mut count = 0u64;
                // SAFETY: reads 8 bytes into `count`, which resets the eventfd counter.
                unsafe { libc::read(fd.as_raw_fd(), (&raw mut count).cast(), 8) };
                while let Ok(runnable) = main_receiver.try_recv() {
                    runnable.run();
                }
                true
            })
            .expect("register the main-thread wake fd");

        let (background_sender, background_receiver) = mpsc::channel::<RunnableVariant>();
        let background_receiver = Arc::new(Mutex::new(background_receiver));
        let thread_count =
            thread::available_parallelism().map_or(MIN_THREADS, |n| n.get().max(MIN_THREADS));
        for i in 0..thread_count {
            let receiver = background_receiver.clone();
            thread::Builder::new()
                .name(format!("Worker-{i}"))
                .spawn(move || {
                    loop {
                        let Ok(runnable) = receiver.lock().unwrap().recv() else {
                            return;
                        };
                        runnable.run();
                    }
                })
                .expect("spawn worker thread");
        }

        let (timer_sender, timer_receiver) = mpsc::channel::<(Instant, RunnableVariant)>();
        thread::Builder::new()
            .name("Timer".to_owned())
            .spawn(move || {
                let mut timers: Vec<(Instant, RunnableVariant)> = Vec::new();
                loop {
                    let next = timers.iter().map(|(due, _)| *due).min();
                    let received = match next {
                        Some(due) => timer_receiver
                            .recv_timeout(due.saturating_duration_since(Instant::now())),
                        None => timer_receiver
                            .recv()
                            .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                    };
                    match received {
                        Ok(timer) => timers.push(timer),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                    let now = Instant::now();
                    let (due, pending) = timers.drain(..).partition(|(due, _)| *due <= now);
                    timers = pending;
                    for (_, runnable) in due {
                        runnable.run();
                    }
                }
            })
            .expect("spawn timer thread");

        Self {
            main_sender,
            wake_fd,
            background_sender,
            timer_sender,
            main_thread_id: thread::current().id(),
        }
    }
}

impl PlatformDispatcher for AndroidDispatcher {
    fn is_main_thread(&self) -> bool {
        thread::current().id() == self.main_thread_id
    }

    fn dispatch(&self, runnable: RunnableVariant, _priority: Priority) {
        self.background_sender
            .send(runnable)
            .unwrap_or_else(|_| panic!("background workers exited"));
    }

    fn dispatch_on_main_thread(&self, runnable: RunnableVariant, _priority: Priority) {
        if let Err(error) = self.main_sender.send(runnable) {
            // The runnable may hold a !Send future; it must not be dropped off the main thread.
            std::mem::forget(error);
            return;
        }
        let one = 1u64;
        // SAFETY: writes 8 bytes from `one`; a non-blocking eventfd write only fails on overflow.
        unsafe { libc::write(self.wake_fd.as_raw_fd(), (&raw const one).cast(), 8) };
    }

    fn dispatch_after(&self, duration: Duration, runnable: RunnableVariant) {
        if let Err(error) = self
            .timer_sender
            .send((Instant::now() + duration, runnable))
        {
            std::mem::forget(error);
        }
    }

    fn spawn_realtime(&self, f: Box<dyn FnOnce() + Send>) {
        thread::spawn(f);
    }
}
