#!/usr/bin/env bash
# Builds the iOS app: Rust libclient.a, then the Xcode project around it.
# Usage: scripts/build-ios.sh [debug|release] [simulator|device]   (defaults: debug simulator)
#   simulator: prints the .app path. Install and run it with:
#     xcrun simctl install booted <app> && xcrun simctl launch booted com.github.wintersteve25.myelinrs
#   device + release: prints the .xcarchive path. Signed (team P4Z946QP26) if a provisioning profile
#     for the bundle id exists, else rebuilt with CODE_SIGNING_ALLOWED=NO (unsigned, not installable).
#   device + debug: builds the .app only (same signing rule).
set -euo pipefail
cd "$(dirname "$0")/.."

config=${1:-debug}
dest=${2:-simulator}
case $config in debug) Config=Debug ;; release) Config=Release ;; *) echo "config: debug|release" >&2; exit 2 ;; esac
case $dest in
  simulator) triple=aarch64-apple-ios-sim; xdest='generic/platform=iOS Simulator'; sdk=iphonesimulator ;;
  device) triple=aarch64-apple-ios; xdest='generic/platform=iOS'; sdk=iphoneos ;;
  *) echo "destination: simulator|device" >&2; exit 2 ;;
esac

# Keep in sync with deploymentTarget in project.yml and Package.swift.
export IPHONEOS_DEPLOYMENT_TARGET=15.0
cargo_flags=()
[ "$config" = release ] && cargo_flags=(--release --config 'profile.release.lto="thin"' --config 'profile.release.strip="debuginfo"')
cargo rustc -p client --lib --crate-type staticlib --target "$triple" ${cargo_flags[@]+"${cargo_flags[@]}"}
xcodegen generate --spec mobile/ios/project.yml --quiet

args=(-quiet -project mobile/ios/Myelin.xcodeproj -scheme Myelin -configuration "$Config"
  -destination "$xdest" -derivedDataPath target/ios)
# Opt-in (scripts/run-device.sh sets it): let Xcode create the profile and register the device.
[ "${ALLOW_PROVISIONING_UPDATES:-}" = 1 ] && args+=(-allowProvisioningUpdates)
if [ "$dest" = device ] && [ "$config" = release ]; then
  xc=(archive -archivePath target/ios/Myelin.xcarchive); out=target/ios/Myelin.xcarchive
else
  xc=(build); out=target/ios/Build/Products/$Config-$sdk/Myelin.app
fi
rm -rf "$out"
if ! xcodebuild "${xc[@]}" "${args[@]}"; then
  [ "$dest" = device ] || exit 1
  # No profile for the bundle id (and no ALLOW_PROVISIONING_UPDATES): build unsigned.
  echo "Signing failed: rebuilding unsigned (CODE_SIGNING_ALLOWED=NO); the result cannot be installed" >&2
  xcodebuild "${xc[@]}" "${args[@]}" CODE_SIGNING_ALLOWED=NO
fi
echo "$PWD/$out"
