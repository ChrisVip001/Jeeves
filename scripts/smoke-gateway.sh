#!/usr/bin/env bash
# End-to-end smoke test for the Rust channel gateways (`jeeves-channels` + `jeeves-ops::gateways`).
#
#   ./scripts/smoke-gateway.sh

source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

need_bin

cargo test -p jeeves-channels --lib --offline
cargo test -p jeeves-ops --lib gateways::tests --offline

go test -count=1 -run '^TestTwoRuntimeScopes$' ./products/agent-server/gateway -args -runtime-binary "$BIN"

echo "  ✓ Two isolated Runtime scopes, Rust channel gateways, protobuf codec, inbox recovery and ops supervision passed"
