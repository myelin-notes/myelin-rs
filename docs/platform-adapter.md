# platform-adapter — design

`crates/platform-adapter` runs this repo's gpui-ce app (`crates/client`, the future Rust port of
myelin) on **iOS 15+** and **Android 7.0+ (API 24)**. It implements gpui-ce's existing
`gpui::Platform` / `PlatformWindow` traits; gpui-ce itself is not modified or forked.

It is **app-specific, not a general framework**: no extension/plugin system. myelin's native
features (Pencil, handwriting, purchases, web auth, folder access) are built straight into it.

## Decisions

| Topic | Decision | Why |
|---|---|---|
| Shape | One crate `platform-adapter` (lib `platform_adapter`), `src/ios`, `src/android` modules | One app, one adapter |
| Host shell | Thin Kotlin (`android/`) and Swift (`ios/`) shells forward events to Rust | Best IME, insets, back handling; myelin's native features are Kotlin/Swift anyway |
| Rust ↔ native | Private bridge: one Kotlin `MoblBridge` (JNI) and one Swift file of `@_cdecl` functions + a C header | Nothing needs to be generic |
| Renderer | `gpui_wgpu` on both. iOS: Metal. Android: **Vulkan only**; devices without working Vulkan are unsupported and get a plain native message | `gpui_apple`'s Metal renderer is `cfg(macos)` only. gpui-ce's GL path renders black on Android (ANGLE alignment bug + blank GL draws), and we don't patch gpui-ce |
| Text | `gpui_parley::ParleyTextSystem::new(SwashGlyphRasterizer::default())` (as `gpui_linux` does) | Portable |
| Stylus | Pen samples go to a `platform_adapter::pen` stream; fingers use gpui's normal touch path | gpui `TouchEvent` has only `force`; no gpui-ce changes |
| Android ABIs | `arm64-v8a`, `armeabi-v7a`, `x86_64` | 32-bit Android 7 phones + emulator |
| Window model | One fullscreen window | Phone/tablet; no multi-window in v1 |

Verified on gpui-ce `1fe3d94`: core `gpui` already compiles for `aarch64-apple-ios` and
`aarch64-linux-android`. `gpui_platform::current_platform` has no mobile branch, so on mobile
targets the client depends on `platform-adapter` instead of `gpui_platform`.

## Layout

```
crates/platform-adapter/
  src/lib.rs            application(), main! macro, feature modules (shared signatures)
  src/pen.rs …          shared feature types + API
  src/ios/              IosPlatform, IosWindow, dispatcher, ffi.rs, features
  src/android/          AndroidPlatform, AndroidWindow, dispatcher, jni.rs, features
  ios/                  Swift package "Mobl": app/scene delegate, MoblViewController, MoblView (UITextInput), features, mobl.h
  android/              Gradle Android library module "mobl" (Kotlin): MoblActivity, MoblSurfaceView, MoblInputConnection, MoblBridge, features
crates/client/          the app: lib target exporting the mobile entry; main.rs stays the desktop entry
mobile/ios/             XcodeGen project.yml for the app (links libclient.a + Mobl package)
mobile/android/         Gradle app project (includes :mobl from crates/platform-adapter/android)
scripts/                build-ios.sh, build-android.sh
```

## Run model

- **Entry.** `crates/client/src/lib.rs` has `run() -> ApplicationHandle`, which desktop `main.rs`
  also uses, plus `platform_adapter::main!(run)`. The macro exports `extern "C" fn mobl_main()`, which
  keeps the handle alive forever. Build the client with
  `cargo rustc -p client --lib --crate-type staticlib|cdylib --target …` so desktop builds stay rlib-only.
- **iOS.** The app's Swift `main` calls `mobl_main()`. `IosPlatform::run` stores the callback
  and calls `UIApplicationMain` (never returns). The scene delegate's `scene(_:willConnectTo:)`
  creates the window and `MoblView`, then calls `mobl_start(view)`, which runs the stored callback.
  The view doesn't exist yet in `didFinishLaunching`, and the iOS 27 SDK requires the scene lifecycle.
- **Android.** `MoblActivity.onCreate` loads `libclient.so` and calls `mobl_main` once per
  process. `AndroidPlatform::run` does not block (same as `gpui_web`). It runs the callback
  once the first surface exists and keeps the `ApplicationHandle` alive for the life of the process.
  Activity recreation (rotation, config change) must reattach to the existing gpui window, not
  create a new app.
- **Threads.** gpui's main thread is the UI thread on both platforms. Main dispatch uses the
  main `ALooper` (fd wakeup) on Android and the GCD main queue on iOS. Background
  dispatch uses a thread pool on Android and GCD global queues on iOS. Frames come from `AChoreographer`
  (API 24+) and `CADisplayLink`.
- **Surface lifecycle.** Android `surfaceDestroyed` drops the wgpu surface and
  `surfaceCreated` recreates it. iOS stops the display link in background. Both report `AppLifecyclePhase` and
  memory warnings.

## v1 scope — `Platform` / `PlatformWindow`

| Area | iOS | Android |
|---|---|---|
| Rendering, frame pacing, resize/rotation, scale factor | CAMetalLayer view | SurfaceView + ANativeWindow |
| Touch (fingers) → `PlatformInput::Touch` | UITouch | MotionEvent `TOOL_TYPE_FINGER` |
| Hardware keyboard + modifiers → KeyDown/KeyUp | UIPress / `pressesBegan` | KeyEvent |
| Pointer/trackpad → mouse + scroll events | UIPointerInteraction, indirect touches | `SOURCE_MOUSE` |
| Soft keyboard, IME composition (CJK), `TextInputConfiguration` | UITextInput on MoblView | InputConnection on MoblSurfaceView |
| `insets` / `on_insets_changed` (safe area + keyboard, animated) | `safeAreaInsets`, keyboard notifications | WindowInsetsCompat + WindowInsetsAnimationCompat |
| `on_app_lifecycle`, `on_memory_warning`, **and** emit to `platform_adapter::lifecycle` (gpui never registers the trait callbacks, so apps subscribe there) | scene/app notifications | Activity callbacks, `onTrimMemory` |
| `window_appearance` + change | `traitCollection` | `Configuration.uiMode` |
| `set_back_handler` / `set_back_enabled` | — | OnBackPressedDispatcher |
| Clipboard text + image | UIPasteboard | ClipboardManager |
| `open_url`, `on_open_urls` (deep links) | UIApplication.open, scene URL contexts | ACTION_VIEW, intent data / `onNewIntent` |
| Credentials | Keychain | AndroidKeyStore AES-GCM key + SharedPreferences |
| Haptics, `thermal_state` | UIFeedbackGenerator, ProcessInfo | `performHapticFeedback`, PowerManager (API 29+, else Nominal) |
| `prompt_for_paths` (files only) | UIDocumentPicker `asCopy` → temp path | ACTION_OPEN_DOCUMENT → copy to cache dir → path |
| `PlatformWindow::prompt` | UIAlertController | AlertDialog |
| `displays` / `primary_display` | UIScreen | Display metrics |
| Fonts incl. CJK + emoji fallback | system fonts via parley | `/system/fonts` via parley |

**Out of v1** (stub, no-op or `Err`): menus, dock, tabs, window move/resize/minimize,
multi-window / Stage Manager, cursor styles, screen capture, restart/hide, notifications,
accessibility, `reveal_path`, `open_with_system`, `prompt_for_new_path` (exports use
`folders`), `app_path`/auxiliary executables, folder selection via `prompt_for_paths` (use `folders`).

## myelin features (Rust API)

Native → Rust events come through `futures::channel::mpsc::UnboundedReceiver`, read in a gpui
foreground task. Async requests return `impl Future<Output = anyhow::Result<T>>`. Each one
replaces the myelin Tauri plugin named next to it. Port its behaviour and platform coverage as-is. On a
platform it doesn't cover, the function returns `Err(Unsupported)` or a stream that never yields.

| Module | API | iOS | Android | Ported from |
|---|---|---|---|---|
| `pen` | `subscribe() -> Receiver<PenSample>`; `set_capture_region(Option<Bounds<Pixels>>)` | Pencil `UITouch` (coalesced + predicted) | `TOOL_TYPE_STYLUS` / `ERASER` (historical samples) | new |
| `pencil` | `subscribe() -> Receiver<PencilGesture>` (double-tap / squeeze + preferred action) | UIPencilInteraction | — | `tauri-plugin-pencil` |
| `handwriting` | `recognize(lines) -> Result<Vec<String>>` | — | ML Kit Digital Ink | `tauri-plugin-handwriting` |
| `store` | `purchase_pro()`, `pro_entitlement()`, `storefront()` | StoreKit 2 | Play Billing | `apple-compliance`, `play-billing` |
| `web_auth` | `authenticate(url, callback_scheme) -> Result<String>`, `cancel()` | ASWebAuthenticationSession | — | `apple-compliance` |
| `folders` | `pick_folder`, `read_dir`, `exists`, `read_file`, `write_file`, `create_dir`, `remove_dir` | security-scoped bookmarks | SAF tree URI + persisted permission | `tauri-plugin-scoped-storage` |

Plugin sources: `../myelin/src-tauri/plugins/*`. Folder ops are only the ones myelin uses
(`../myelin/src/lib/folder-reader.ts`, `src/pages/library/export/write-vault.ts`).

**The shared Rust side of every feature is already written** (`src/{pen,pencil,handwriting,store,web_auth,folders}.rs`).
Each feature call goes through `bridge::call("<module>.<method>", args)`. The method name and the
JSON shapes in those files **are the native contract**. Platform work per feature is the
Kotlin/Swift handler for those method names. Pen and lifecycle are the exceptions: platform Rust code calls `pen::captures`,
`pen::SAMPLES.emit`, `lifecycle::PHASES.emit`, `lifecycle::MEMORY_WARNINGS.emit`, `insets::INSETS.emit` and
`back::PRESSES.emit` directly. gpui-ce never reads `PlatformWindow::insets` or calls `set_back_handler`/`set_back_enabled`,
so apps use `platform_adapter::insets` and `platform_adapter::back` instead.

**Pen routing.** `PenSample { id, phase, position, pressure (0..=1), altitude (rad, π/2 =
perpendicular), azimuth (rad, 0 = +x), eraser, predicted, timestamp }`. Pen contacts that
start inside the capture region go **only** to the pen stream. Outside it, they go to gpui as
ordinary touches, so the pen taps buttons and scrolls lists like a finger. The drawing canvas sets the
region to its bounds on every paint.

**Bridge** (`src/bridge.rs` has the exact contract). Hot paths (touch, keys, frames, text input)
pass primitive JNI/C arguments. Feature calls use the message bridge. Each platform implements:
- `crate::<platform>::invoke(id, method, args_json)`: Rust → native.
- Exported `complete(id, ok_json, err)` → `bridge::complete`.
- Exported `event(topic, json)` → `bridge::event`.

Native → Rust exports: iOS uses `@_cdecl`/`extern "C"` declared in `mobl.h`. Android uses JNI
`external fun` on `MoblBridge`.

This is an in-process call (JNI / C ABI), not IPC. JSON is used only for these
once-per-user-action calls. Bulk data never goes through JSON: `folders.openRead`/`openWrite` return an
**owned file descriptor** that Rust reads or writes directly (Android: `detachFd()`; iOS: `open()` under
the folder's security-scoped access).

**Android shell duty.** Set `TMPDIR` to `cacheDir` before calling `mobl_main`.
`std::env::temp_dir()` is unusable on Android otherwise.

## Milestones

Each milestone is done when its check passes on the **iOS simulator** and the
**Android emulator**, with output or screenshots attached.

| | Milestone | Done when |
|---|---|---|
| M0 | Skeleton | `scripts/build-*.sh` produce an installable app from `crates/client`. A gpui window clears to a solid color. `cargo check` passes for all 5 targets (2 iOS, 3 Android). Desktop `cargo run -p client` is unchanged |
| M1 | Run loop + rendering + lifecycle | The current `client` UI renders and resizes on rotation. Background → foreground restores the surface. Lifecycle callbacks fire |
| M2 | Input | Taps, scroll with momentum and long-press work. Hardware keyboard works. Pen stream delivers pressure and tilt (unit-check the conversion) |
| M3 | Text input + insets | A text field accepts typing and IME composition (Japanese and Chinese keyboards). Content avoids the keyboard and safe areas while animating |
| M4 | System services | Every in-scope row above works or has a documented device-only gap |
| M5 | myelin features | Each feature works where testable; store and Pencil hardware are listed for manual device testing |
| M6 | Integration | Both platforms build release artifacts. `minSdk 24` and the iOS 15 deployment target are enforced in the build. README has the run steps |

**Work split.** The PM created the shared skeleton (manifests, `lib.rs`, `bridge.rs`, feature
modules, client entry). An **iOS agent** and an **Android agent** each take their platform through
M0–M5 in separate worktrees, one milestone per assignment.

| Owner | Files |
|---|---|
| iOS agent | `crates/platform-adapter/src/ios/**`, `crates/platform-adapter/ios/**`, `mobile/ios/**`, `scripts/*ios*`, the `cfg(target_os = "ios")` section of `crates/platform-adapter/Cargo.toml` |
| Android agent | `crates/platform-adapter/src/android/**`, `crates/platform-adapter/android/**`, `mobile/android/**`, `scripts/*android*`, the `cfg(target_os = "android")` section of `crates/platform-adapter/Cargo.toml` |
| PM only | everything else (shared modules, workspace `Cargo.toml`, client, this doc). Ask for changes in your report |

Dev app identifier: `com.github.wintersteve25.myelinrs` (bundle ID and applicationId) until release.

**Environment.** iOS simulators: iOS 26.5 runtime (iPhone 17, iPad Pro 11" M5). Android
AVDs: `mobl_api24` (Google APIs) and `mobl_api36` (Play Store), arm64. SDK:
`/opt/homebrew/share/android-commandlinetools`, NDK `26.3.11579264`. JDK 25 only. Rust targets
for all 5 triples are installed. `xcodegen` is installed. The user has an iPad + Apple Pencil and
an Android stylus tablet for hardware-only checks.

## Conventions for agents

- Minimum code that fully works. Reuse gpui-ce's own backends (`gpui_linux`, `gpui_web`,
  `gpui_macos`) as reference and copy their patterns. Don't invent new abstractions.
- No speculative options or "for later" code. Out-of-scope `Platform` methods get the
  trait default or a one-line stub.
- Comments only for what the code can't say: platform quirks, threading or ordering constraints,
  coordinate spaces (points vs pixels vs dp).
- Tests: unit-test pure logic (coordinate/pressure conversion, JSON payloads, key mapping).
  Platform behaviour is verified on the simulator or emulator, and anything that needs real hardware
  (Pencil, stylus, store purchases) is listed for manual testing, never faked.
- Report every check you ran with its output. Say plainly what was not verified.

## Status (2026-11-25)

M0–M6 are done on both platforms and merged on `platform-adapter`. Verified on the iPhone 17 / iPad Pro simulators (iOS 26.5) and the API 36 emulator; API 24 only checks the unsupported-device message.

**Hardware-only checks still open**
- iPad + Apple Pencil: ink pressure/tilt in the lab pen pad, strokes leaving the pad keep inking, Pencil outside the pad taps/scrolls, double-tap and squeeze show `pencil <kind> <action>`.
- Android stylus tablet: pressure, tilt, azimuth direction, eraser end, palm resting while drawing, smooth fast strokes.
- Store: StoreKit purchase via Xcode Run (or a sandbox device); a real Play purchase from a Play-installed build.
- Real-device keyboards: hardware backspace and key repeat on iOS, CJK IMEs on Android.
- Release builds on armv7/x86_64 Android devices and on a real iOS 15 device; signed iOS archive and Android keystore signing.

## Risks

- **Android emoji use a bundled font.** Recent Android's system `NotoColorEmoji` is COLRv1, which gpui-ce's swash rasterizer can't draw. The `mobl` module ships Google's CBDT build (renamed family "Noto Color Emoji CBDT", ~10.7 MB APK asset) as the first fallback family. It won't follow system emoji updates. Drop it if gpui-ce gains COLRv1.
- **Android clipboard is text only.** Images are dropped.

- **Keystroke display.** gpui-ce's `Keystroke` display/`unparse` have no iOS/Android branch: they uppercase the key and drop cmd. Wherever myelin shows shortcuts on mobile, it formats them itself (see `key_label` in `crates/client/src/lab.rs`).

- **Saving on background.** `lifecycle` events reach the app on the next main-loop turn. iOS allows a few seconds after `didEnterBackground`, so a slow save may need `beginBackgroundTask`. Revisit when myelin's save path is ported.

- **Vulkan-only Android.** Many Android 7–9 phones lack Vulkan or ship buggy drivers, and those can't run the app. The API 24 emulator image has no Vulkan, so it only checks non-rendering paths and the unsupported-device message. Rendering on old Android needs the user's real devices.
- **iOS 15.** Only the iOS 26.5 simulator runtime is installed, so iOS 15 is enforced by the deployment
  target and `#available` checks, not by running on an iOS 15 device.
- **Store, Pencil and stylus hardware** can't be fully verified on simulators.
- **Toolchain.** Only JDK 25 is installed, so the Android build needs Gradle ≥ 9.1 and a compatible AGP.
