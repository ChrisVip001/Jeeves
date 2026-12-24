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
mkdir -p "target/$profile"
stage=$(mktemp -d "target/$profile/.build-control.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
app="$stage/JeevesControl.app"
mkdir -p "$app/Contents/MacOS" target/swift-control-cache
cp "$src/Info.plist" "$app/Contents/Info.plist"
if [ "$profile" = desktop-fixture ]; then
    /usr/libexec/PlistBuddy -c 'Set :CFBundleIdentifier org.example.JeevesControlFixture' "$app/Contents/Info.plist"
    flags="$flags clients/desktop/tests/ControlFixture.swift clients/desktop/tests/ReviewChecks.swift clients/desktop/tests/VoiceFixture.swift"
    flags="$flags clients/desktop/tests/MacTrial.swift clients/desktop/tests/StreamChecks.swift clients/desktop/tests/CueChecks.swift"
elif [ "${JEEVES_DEV_SCREEN_CHECK:-}" = 1 ]; then
    flags="-D DESKTOP_DEVELOPMENT clients/desktop/tests/ScreenCheck.swift"
fi
# The pack is provisioned separately. Signing both libraries with the
# selected developer identity keeps library validation enabled.
set --
identity=-
printf '#include "%s/%s/Tones.h"\n' "$PWD" "$src" > "$stage/bridge.h"
if [ "$(uname -m)" = arm64 ] && [ -d target/desktop-speech ] && [ "${JEEVES_APPLE_SPEECH_ONLY:-}" != 1 ]; then
    python3 -B clients/desktop/scripts/prepare-speech.py --bundle "$app/Contents"
    identity=$(node -e '
        const fs = require("node:fs"), { execFileSync } = require("node:child_process");
        const { selectIdentity } = require("./clients/desktop/scripts/mac-dev-sign");
        const file = "output/desktop-dev-app.json";
        const pinned = fs.existsSync(file) && JSON.parse(fs.readFileSync(file, "utf8")).identity;
        const list = execFileSync("security", ["find-identity", "-v", "-p", "codesigning"], { encoding: "utf8" });
        console.log(selectIdentity(list, pinned, process.env.JEEVES_MAC_IDENTITY));
    ')
    codesign --force --sign "$identity" --options runtime "$app/Contents/Frameworks/"*.dylib
    printf '#include "%s/target/desktop-speech/c-api.h"\n' "$PWD" >> "$stage/bridge.h"
    set -- -D LOCAL_SPEECH \
        -L "$app/Contents/Frameworks" -lsherpa-onnx-c-api \
        -Xlinker -rpath -Xlinker @executable_path/../Frameworks
    if [ -d "$app/Contents/Frameworks/llama.framework" ]; then
        codesign --force --sign "$identity" --options runtime "$app/Contents/Frameworks/llama.framework"
        # A failed model load or GPU process cannot take the control gate
        # down with it. This child receives no screen / microphone grants.
        xcrun swiftc -swift-version 5 -O -target arm64-apple-macos13.3 \
            -module-cache-path target/swift-control-cache -F "$app/Contents/Frameworks" -framework llama \
            -Xlinker -rpath -Xlinker @executable_path/../Frameworks \
            "$src/field/main.swift" -o "$app/Contents/MacOS/JeevesField"
        codesign --force --sign "$identity" --options runtime "$app/Contents/MacOS/JeevesField"
        set -- "$@" -D LOCAL_FIELD
    fi
fi
# Deliberate word splitting for -D DESKTOP_FIXTURE.
xcrun swiftc -swift-version 5 -parse-as-library -O -target "$(uname -m)-apple-macos13.0" \
    -import-objc-header "$stage/bridge.h" -module-cache-path target/swift-control-cache \
    "$@" $flags "$src"/*.swift \
    -o "$app/Contents/MacOS/JeevesControl"
codesign --force --sign "$identity" --options runtime --entitlements "$src/Control.entitlements" "$app"
codesign --verify --deep --strict "$app"
if [ -d "target/$profile/JeevesControl.app" ]; then
    mv "target/$profile/JeevesControl.app" "$stage/old.app"
fi
if ! mv "$app" "target/$profile/JeevesControl.app"; then
    if [ -d "$stage/old.app" ]; then
        mv "$stage/old.app" "target/$profile/JeevesControl.app"
    fi
    exit 1
fi
