# Myelin on iOS

gpui-ce runs `crates/client` through `crates/mobl-adapter`; this directory is the Xcode shell (iOS 15+).

## Prerequisites

- Xcode (with an iOS simulator runtime) and `brew install xcodegen`
- `rustup target add aarch64-apple-ios-sim aarch64-apple-ios`

## Build and run

`scripts/build-ios.sh [debug|release] [simulator|device]` (default `debug simulator`) builds
`libclient.a` with cargo (`IPHONEOS_DEPLOYMENT_TARGET=15.0`), generates `Myelin.xcodeproj` from
`project.yml`, builds, and prints the output path.

```sh
app=$(scripts/build-ios.sh release simulator | tail -1)
xcrun simctl install booted "$app"
xcrun simctl launch booted com.github.wintersteve25.myelinrs
```

Release builds use thin LTO and `strip=debuginfo`, set through cargo `--config` flags in the script.

**Device.** `scripts/build-ios.sh debug device` builds the `.app`; `release device` produces
`target/ios/Myelin.xcarchive`. Signing uses team `P4Z946QP26`. If there is no provisioning profile for the bundle id, or no signing identity, it is
rebuilt unsigned (`CODE_SIGNING_ALLOWED=NO`); that archive cannot be
installed. To run on a phone, sign in to the team in Xcode, open `Myelin.xcodeproj` (after a script
run), pick the device and Run.

## UI tests

After `scripts/build-ios.sh` (debug simulator):

```sh
xcodebuild test -project mobile/ios/Myelin.xcodeproj -scheme Myelin \
  -destination 'platform=iOS Simulator,name=iPhone 17' -derivedDataPath target/ios
```

Screenshots are attached to each test in the `.xcresult`. Tests that need a setup that is missing
(StoreKit config, IME keyboard) skip with a message.

## Testing store purchases

The scheme's StoreKit configuration (`Myelin.storekit`) is applied only when Xcode launches the app.
Open `Myelin.xcodeproj`, choose the Myelin scheme and a simulator, and press Run. Under plain
`xcodebuild`, products are empty and `FeaturesTests.testStore` is skipped.

## Simulator IME keyboards

`testJapaneseIME` and `testChinesePinyinIME` need the IME keyboard to be the simulator's only
keyboard:

```sh
xcrun simctl spawn <udid> defaults write .GlobalPreferences AppleKeyboards -array 'ja_JP-Romaji@sw=QWERTY-Japanese;hw=Automatic'
# or 'zh_Hans-Pinyin@sw=Pinyin-Simplified;hw=Automatic'
```

Restart the app (or simulator) afterwards.
