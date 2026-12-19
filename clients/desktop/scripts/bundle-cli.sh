#!/bin/sh
# Build the self-developed agent-general binary that desktop packages bundle.
set -eu
cd "$(dirname "$0")/../../.."
cargo build --locked --release -p agent-cli --bin agent-general
printf 'agent-general built at %s\n' "$(pwd)/target/release/agent-general"
