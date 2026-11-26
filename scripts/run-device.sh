#!/usr/bin/env bash
# Usage: scripts/run-device.sh ios|android [debug|release]   (default debug)
# Builds, installs and launches the app on the connected physical device.
# iOS: picks the first connected physical device; set DEVICE=<udid|name> to choose.
set -euo pipefail
cd "$(dirname "$0")/.."
platform=${1:-}; config=${2:-debug}
bundle=com.github.wintersteve25.myelinrs

case $platform in
ios)
  json=$(mktemp); trap 'rm -f "$json"' EXIT
  xcrun devicectl list devices -q --json-output "$json" >/dev/null
  # Connected devices carry a transportType (wired / localNetwork); offline ones do not.
  device=${DEVICE:-$(python3 -c '
import json, sys
for d in json.load(open(sys.argv[1]))["result"]["devices"]:
    if d["hardwareProperties"]["reality"] == "physical" and "transportType" in d["connectionProperties"]:
        print(d["identifier"]); break' "$json")}
  [ -n "$device" ] || { echo "No connected iOS device (unlock it and trust this Mac)" >&2; exit 1; }
  [ "$config" = release ] && { echo "iOS release device builds are archives; use debug" >&2; exit 2; }
  app=$(ALLOW_PROVISIONING_UPDATES=1 scripts/build-ios.sh debug device | tail -1)
  codesign -v "$app" 2>/dev/null || { echo "App is unsigned; sign in to team P4Z946QP26 in Xcode > Settings > Accounts" >&2; exit 1; }
  xcrun devicectl device install app --device "$device" "$app"
  xcrun devicectl device process launch --device "$device" --terminate-existing "$bundle"
  ;;
android)
  [ "$(adb devices | grep -c 'device$')" -ge 1 ] || { echo "No Android device in 'adb devices'" >&2; exit 1; }
  scripts/build-android.sh "$config"
  adb install -r --user current "mobile/android/build/outputs/apk/$config/myelin-rs-$config.apk"
  adb shell am start -n "$bundle/com.github.wintersteve25.mobl.MoblActivity"
  echo "Logs: adb logcat -s mobl"
  ;;
*) echo "usage: $0 ios|android [debug|release]" >&2; exit 2 ;;
esac
