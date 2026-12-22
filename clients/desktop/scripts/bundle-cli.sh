#!/bin/sh
# Build the Jeeves service binary that desktop packages bundle.
set -eu
cd "$(dirname "$0")/../../.."
cargo build --locked --release -p jeeves --bin jeevesd
if [ "$(uname -s)" = Darwin ]; then
    sh clients/desktop/scripts/build-control.sh release
fi
printf 'jeevesd built at %s\n' "$(pwd)/target/release/jeevesd"
