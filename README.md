# myelin-rs

Rust port of Myelin on [gpui-ce](https://github.com/gpui-ce/gpui-ce), for desktop, iOS 15+ and Android 7+ (API 24, Vulkan 1.1 required).

- `crates/core`, `crates/ui`, `crates/editor`, `crates/client`: the app. What each owns and may depend on: [docs/architecture.md](docs/architecture.md).
- `crates/client`: `run()` is shared by desktop `main.rs` and the mobile entry (`platform_adapter::main!`).
- `crates/platform-adapter`: gpui-ce `Platform` backend for iOS and Android, plus myelin's native features (Pencil, handwriting, store, web auth, folders). Design and decisions: [docs/platform-adapter.md](docs/platform-adapter.md).

## Rust formatting

Run `cargo fmt` from the repository root to format workspace members, or `cargo fmt --check` to check without writing files. Omit `--all` to leave vendored path dependencies alone.

Rustfmt targets 96 columns. Comments, string literals and some macro calls can exceed that width.

## Run

| Target | Command | Details |
|---|---|---|
| Desktop | `cargo run -p client` | |
| iOS simulator | `scripts/build-ios.sh` then `xcrun simctl install booted <app> && xcrun simctl launch booted com.github.wintersteve25.myelinrs` | [mobile/ios/README.md](mobile/ios/README.md) |
| iOS release / device | `scripts/build-ios.sh release [simulator\|device]` | device archive is unsigned until a provisioning profile exists |
| Android | `scripts/build-android.sh [debug\|release]` then `adb install -r <apk>` | [mobile/android/README.md](mobile/android/README.md) |
| Run on a connected device | `scripts/run-device.sh ios\|android [debug\|release]` (builds, installs, launches) | iOS: `DEVICE=<udid\|name>` to pick a device |

Linux HTML results use Wry with GTK 3 and WebKitGTK 4.1. Install their development packages before building (on Debian or Ubuntu, `libgtk-3-dev libwebkit2gtk-4.1-dev`). The app prefers X11 or XWayland for embedded results. Wayland-only sessions use alternate output formats when available.

Unit tests: `cargo test -p platform-adapter -p myelin-core -p editor` (host).
