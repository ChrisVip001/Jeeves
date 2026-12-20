#!/bin/sh
# Build the Jeeves service binary that desktop packages bundle.
set -eu
cd "$(dirname "$0")/../../.."
cargo build --locked --release -p jeeves --bin jeevesd
printf 'jeevesd built at %s\n' "$(pwd)/target/release/jeevesd"
