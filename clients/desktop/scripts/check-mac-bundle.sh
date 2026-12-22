#!/bin/sh
# A packaging check must not register another copy of the user's Dock app.
set -eu
cd "$(dirname "$0")/.."
stage=$(mktemp -d "${TMPDIR:-/tmp}/jeeves-check.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
dist=$(node -p 'require("path").join(require("path").dirname(require.resolve("electron/package.json")), "dist")')
CSC_IDENTITY_AUTO_DISCOVERY=false node_modules/.bin/electron-builder --mac --dir --publish never \
    -c.appId=com.jeeves.validation -c.productName="Jeeves Validation" -c.mac.identity=- \
    -c.extraMetadata.jeevesDevBuild=true -c.electronDist="$dist" -c.directories.output="$stage"
set -- "$stage"/mac*/"Jeeves Validation.app"
test "$#" -eq 1
test "$(/usr/bin/plutil -extract CFBundleIdentifier raw "$1/Contents/Info.plist")" = com.jeeves.validation
test -x "$1/Contents/Resources/bin/jeevesd"
test -x "$1/Contents/Resources/bin/JeevesControl.app/Contents/MacOS/JeevesControl"
/usr/bin/codesign --verify --deep --strict "$1"
echo "Verified disposable Jeeves Validation.app"
