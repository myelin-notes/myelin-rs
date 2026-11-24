#!/usr/bin/env bash
# Builds the iOS simulator app (debug): Rust libclient.a, then the Xcode project around it.
# Prints the .app path. Install and run it with:
#   xcrun simctl install booted <app> && xcrun simctl launch booted com.github.wintersteve25.myelinrs
set -euo pipefail
cd "$(dirname "$0")/.."

cargo rustc -p client --lib --crate-type staticlib --target aarch64-apple-ios-sim
xcodegen generate --spec mobile/ios/project.yml --quiet
xcodebuild build -quiet \
  -project mobile/ios/Myelin.xcodeproj -scheme Myelin -configuration Debug \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath target/ios

echo "$PWD/target/ios/Build/Products/Debug-iphonesimulator/Myelin.app"
