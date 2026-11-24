// Rust functions exported by the app's staticlib (crates/mobl-adapter/src/ios/ffi.rs and the
// `mobl_adapter::main!` macro). Call them on the main thread only.
#pragma once

#include <stdbool.h>

// Starts gpui; never returns (calls UIApplicationMain with MoblAppDelegate).
void mobl_main(void);

// Once per process, when the root MoblView is in a window: gpui opens its window on it.
// `view` is an unretained `UIView *`.
void mobl_start(void *view);

// One CADisplayLink tick.
void mobl_frame(void);

// One UITouch from a MoblView touches{Began,Moved,Ended,Cancelled} set, with its UIEvent (or NULL).
// Both unretained.
void mobl_touch(void *touch, void *event);

// One UIPress from a MoblView presses{Began,Ended,Cancelled} set, unretained. Returns whether
// gpui handled it; pass unhandled presses to super.
bool mobl_press(void *press);

// MoblView was laid out. Rust reads the view's bounds and scale, and redraws if they changed.
void mobl_resize(void);

// Scene lifecycle phases (gpui's AppLifecyclePhase). The shell pauses its display link before
// reporting BACKGROUND and resumes it after reporting FOREGROUND.
#define MOBL_ACTIVE 0
#define MOBL_INACTIVE 1
#define MOBL_BACKGROUND 2
#define MOBL_FOREGROUND 3
void mobl_lifecycle(int phase);

// UIApplicationDelegate.applicationDidReceiveMemoryWarning.
void mobl_memory_warning(void);
