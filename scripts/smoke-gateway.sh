#!/usr/bin/env bash
# End-to-end smoke test for the Rust channel gateways (`jeeves-connector::channels` + `jeeves-ops::gateways`).
#
#   ./scripts/smoke-gateway.sh

source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

need_bin

cargo test -p jeeves-connector --lib channels::tests --offline
cargo test -p jeeves-ops --lib gateways::tests --offline

echo "  ✓ Rust channel gateways, protobuf codec, inbox recovery and ops supervision passed"
