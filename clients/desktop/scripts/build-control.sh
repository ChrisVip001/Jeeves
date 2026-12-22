#!/bin/sh
# A signed helper owns the permission prompts and both ends of the input gate.
set -eu
cd "$(dirname "$0")/../../.."
case "${1:-debug}" in
    debug|release) profile=${1:-debug}; flags="" ;;
    fixture) profile=desktop-fixture; flags="-D DESKTOP_FIXTURE" ;;
    *) echo "usage: build-control.sh [debug|release|fixture]" >&2; exit 2 ;;
esac
src=clients/desktop/native
app="target/$profile/JeevesControl.app"
mkdir -p "$app/Contents/MacOS" target/swift-control-cache
cp "$src/Info.plist" "$app/Contents/Info.plist"
if [ "$profile" = desktop-fixture ]; then
    /usr/libexec/PlistBuddy -c 'Set :CFBundleIdentifier org.example.JeevesControlFixture' "$app/Contents/Info.plist"
    flags="$flags clients/desktop/tests/ControlFixture.swift clients/desktop/tests/ReviewChecks.swift clients/desktop/tests/VoiceFixture.swift"
    flags="$flags clients/desktop/tests/MacTrial.swift clients/desktop/tests/StreamChecks.swift"
elif [ "${JEEVES_DEV_SCREEN_CHECK:-}" = 1 ]; then
    flags="-D DESKTOP_DEVELOPMENT clients/desktop/tests/ScreenCheck.swift"
fi
# Deliberate word splitting for -D DESKTOP_FIXTURE.
xcrun swiftc -swift-version 5 -parse-as-library -O -target "$(uname -m)-apple-macos13.0" \
    -module-cache-path target/swift-control-cache $flags "$src"/*.swift \
    -o "$app/Contents/MacOS/JeevesControl"
codesign --force --sign - --options runtime --entitlements "$src/Control.entitlements" "$app"
codesign --verify --strict "$app"
