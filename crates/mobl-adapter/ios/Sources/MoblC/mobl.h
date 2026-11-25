// Rust functions exported by the app's staticlib (crates/mobl-adapter/src/ios/ffi.rs and the
// `mobl_adapter::main!` macro). Call them on the main thread only.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <CoreGraphics/CGGeometry.h>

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

// Safe area and keyboard overlap (from the view's bottom edge) in view points, every
// display-link tick; the overlap follows the keyboard animation while it runs.
void mobl_insets(double top, double left, double bottom, double right, double ime_bottom);

// Text input. MoblTextView (UITextInput) serves gpui's focused text field. Offsets are UTF-16.

// MoblTextState.changes bits.
#define MOBL_TEXT_FOCUS 1          // become first responder if `focused`, else hand it back
#define MOBL_TEXT_CONFIGURATION 2  // apply the traits below
#define MOBL_TEXT_CHANGED 4        // gpui changed text or selection: notify the inputDelegate
typedef struct {
    bool focused;
    int32_t changes;
    bool autocorrect;
    bool suggestions;
    long autocapitalization;  // UITextAutocapitalizationType raw value
    long return_key;          // UIReturnKeyType raw value
} MoblTextState;

// Once per display-link tick, after mobl_frame: what gpui changed since the last call.
void mobl_text_sync(MoblTextState *state);

bool mobl_text_selected_range(size_t *start, size_t *end);
bool mobl_text_marked_range(size_t *start, size_t *end);
size_t mobl_text_length(void);
// NULL without a focused field; free the result with mobl_text_free.
char *mobl_text_in_range(size_t start, size_t end);
void mobl_text_free(char *text);
// insertText: replaces the marked text, else the selection. "\n" goes to gpui's enter binding first.
void mobl_text_insert(const char *text);
void mobl_text_replace(size_t start, size_t end, const char *text);
// setMarkedText; the selection is relative to `text`.
void mobl_text_set_marked(const char *text, size_t selected_start, size_t selected_end);
void mobl_text_unmark(void);
void mobl_text_select(size_t start, size_t end);
// deleteBackward, through gpui's backspace binding.
void mobl_text_delete_backward(void);
// Caret (empty range) or the range's first rect, in view points.
bool mobl_text_rect(size_t start, size_t end, CGRect *rect);

// System services. The Swift side (Services.swift) is declared in src/ios/native.rs.

// The OS opened the app with a URL (cold launch or running).
void mobl_open_url(const char *url);
// The scene's user interface style changed; Rust re-reads it with `mobl_appearance`.
void mobl_appearance_changed(void);
// ProcessInfo thermal state changed.
void mobl_thermal_changed(void);
// Answers `mobl_invoke` (bridge.rs): `ok_json` or `err`, one of them NULL.
void mobl_complete(uint64_t id, const char *ok_json, const char *err);
// An unsolicited event for the bridge (bridge.rs `event`): `topic` "pencil", `json` as pencil.rs parses it.
void mobl_event(const char *topic, const char *json);
