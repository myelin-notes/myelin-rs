#!/usr/bin/env bash
# Usage: scripts/build-android.sh [debug|release]   (default debug)
# Builds libclient.so for every Android ABI, then the APK (and, for release, the AAB):
#   mobile/android/build/outputs/apk/debug/myelin-rs-debug.apk
#   mobile/android/build/outputs/apk/release/myelin-rs-release.apk
#   mobile/android/build/outputs/bundle/release/myelin-rs-release.aab
# Release signing: keystore.properties or MOBL_KEYSTORE* env (see mobile/android/build.gradle.kts);
# with neither, the release is signed with the DEBUG keystore and must NOT be uploaded to a store.
set -euo pipefail

PROFILE="${1:-debug}"
case "$PROFILE" in debug | release) ;; *) echo "usage: $0 [debug|release]" >&2; exit 2 ;; esac

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export ANDROID_HOME="${ANDROID_HOME:-/opt/homebrew/share/android-commandlinetools}"
TOOLCHAIN="$ANDROID_HOME/ndk/26.3.11579264/toolchains/llvm/prebuilt/darwin-x86_64/bin"
MIN_SDK=24
JNI_LIBS="$ROOT/mobile/android/src/main/jniLibs"
# Full debug info makes each libclient.so ~450 MB; panics still log their file:line without it.
export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-0}"

# build <rust target> <android abi> <ndk clang prefix>
build() {
  local target=$1 abi=$2 clang="$TOOLCHAIN/$3$MIN_SDK-clang"
  local env_target=${target//-/_}
  local upper_target
  upper_target=$(echo "$env_target" | tr '[:lower:]' '[:upper:]')
  export "CC_$env_target=$clang" "AR_$env_target=$TOOLCHAIN/llvm-ar"
  export "CARGO_TARGET_${upper_target}_LINKER=$clang"
  # whisper-rs-sys links ggml-blas whenever the build HOST is macOS, whatever the target; an empty archive satisfies it.
  mkdir -p "$ROOT/target/android-stub"
  "$TOOLCHAIN/llvm-ar" rc "$ROOT/target/android-stub/libggml-blas.a"
  export "CARGO_TARGET_${upper_target}_RUSTFLAGS=-L native=$ROOT/target/android-stub"
  # With debug assertions wgpu labels Vulkan objects, which crashes the emulator's Vulkan driver
  # (vulkan.ranchu.so in vkSetDebugUtilsObjectNameEXT); gpui gives no way to turn the labels off.
  if [ "$PROFILE" = release ]; then
    # Size flags live here, not in the workspace Cargo.toml.
    cargo rustc --manifest-path "$ROOT/Cargo.toml" -p client --lib --crate-type cdylib --target "$target" \
      --release --config 'profile.release.lto="thin"' --config 'profile.release.strip="symbols"' \
      --config 'profile.release.opt-level=2'
  else
    cargo rustc --manifest-path "$ROOT/Cargo.toml" -p client --lib --crate-type cdylib --target "$target" \
      --config 'profile.dev.package.wgpu-types.debug-assertions=false'
  fi
  mkdir -p "$JNI_LIBS/$abi"
  cp "${CARGO_TARGET_DIR:-$ROOT/target}/$target/$PROFILE/libclient.so" "$JNI_LIBS/$abi/"
}

build aarch64-linux-android arm64-v8a aarch64-linux-android
build armv7-linux-androideabi armeabi-v7a armv7a-linux-androideabi
build x86_64-linux-android x86_64 x86_64-linux-android

cd "$ROOT/mobile/android"
if [ "$PROFILE" = release ]; then
  ./gradlew assembleRelease bundleRelease
else
  ./gradlew assembleDebug
fi
