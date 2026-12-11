# myelin-rs on Android

The `client` crate runs on Android through `crates/platform-adapter` (a gpui platform backend) and its
Kotlin library `crates/platform-adapter/android/`. Vulkan only, minSdk 24, ABIs arm64-v8a, armeabi-v7a, x86_64.

## Prerequisites

- Android SDK (default `ANDROID_HOME=/opt/homebrew/share/android-commandlinetools`) with platform 36,
  build-tools, platform-tools and the emulator.
- NDK `26.3.11579264` under `$ANDROID_HOME/ndk/`. The script links with its `<abi>24-clang` wrappers (API 24).
- JDK 25 (the Gradle wrapper, `./gradlew`, is checked in; no separate Gradle needed).
- Rust targets: `rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android`.
- Optional, to share the build directory: `export CARGO_TARGET_DIR=<path>`.

## Build

```sh
scripts/build-android.sh           # debug:   mobile/android/build/outputs/apk/debug/myelin-rs-debug.apk
scripts/build-android.sh release   # release: .../apk/release/myelin-rs-release.apk and
                                   #          .../bundle/release/myelin-rs-release.aab
```

Release builds `libclient.so` with `--release` (thin LTO, stripped, opt-level 2) and runs R8 with
shrinking; the keep rules for the Rust/JNI boundary are in `crates/platform-adapter/android/consumer-rules.pro`.

**Signing.** Release is signed with `keystore.properties` in this directory (`storeFile`, `storePassword`,
`keyAlias`, `keyPassword`; gitignored) or the env vars `MOBL_KEYSTORE`, `MOBL_KEYSTORE_PASSWORD`,
`MOBL_KEY_ALIAS`, `MOBL_KEY_PASSWORD`. With neither it falls back to the **debug keystore**: it installs
and runs, but is **not for store upload**.

## Run

```sh
adb install -r mobile/android/build/outputs/apk/debug/myelin-rs-debug.apk   # or the release apk
adb shell am start -n com.github.wintersteve25.myelinrs/com.github.wintersteve25.mobl.MoblActivity
adb logcat -s mobl
```

AVDs used for testing (arm64 images on Apple silicon, x86_64 on Intel; GPU must be host/Vulkan-capable):

```sh
sdkmanager "system-images;android-36;google_apis;arm64-v8a" "system-images;android-24;google_apis;arm64-v8a"
avdmanager create avd -n mobl_api36 -k "system-images;android-36;google_apis;arm64-v8a"
avdmanager create avd -n mobl_api24 -k "system-images;android-24;google_apis;arm64-v8a"
emulator -avd mobl_api36 -gpu host
```

## Vulkan 1.1 requirement

The manifest requires `android.hardware.vulkan.version` 1.1 (wgpu hides Vulkan 1.0 devices), so Play
filters out other devices. A device that installs anyway but has no working Vulkan driver shows an
"unsupported device" message instead of crashing (`surfaceChanged` returns false).

## Emoji font

Android's system emoji font is COLRv1, which gpui can't draw, so the app bundles the CBDT Noto Color
Emoji (`crates/platform-adapter/android/src/main/assets/`, OFL license alongside) and registers it at startup.
