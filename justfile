python := "python3"

default:
    @just --list

# All checks run without model credentials.
check: check-architecture check-docs check-web
    cargo fmt --all --check
    cargo clippy --locked --workspace --all-targets -- -D warnings
    cargo test --locked --workspace
    cargo check --locked -p jeeves-kernel --no-default-features
    cargo check --locked -p jeeves-cli --bin jeeves

check-architecture:
    {{python}} -B scripts/test_architecture_edges.py
    {{python}} -B scripts/check_architecture.py

check-docs:
    {{python}} -B scripts/check_doc_links.py

check-web:
    npm --prefix clients/desktop run check

# Optional local browser regression, using Playwright and a loopback model fixture.
check-ui:
    cargo build --locked -p jeeves-cli --bin jeeves
    node clients/desktop/tests/general-ui.cjs
    node clients/desktop/tests/general-auth.cjs
    node clients/desktop/tests/follow-ui.cjs

# Replay redacted research data offline, then exercise the CLI with a scripted provider.
check-harness:
    {{python}} -B -m unittest discover -s evals/studies/decision-points
    cargo build --locked -p jeeves-cli --bin jeeves
    {{python}} -B evals/capabilities/run.py

# Optional fault injection using a temporary certificate and a loopback HTTP server.
check-eval-tls:
    {{python}} -B evals/studies/decision-points/check_tls.py

# The workspace tests already exercise recovery, device sessions and collaboration.
rehearse:
    cargo run --locked -p jeeves-kernel --example minimal

# Refuse an empty selection, including after a test rename.
smoke-native:
    #!/usr/bin/env bash
    set -euo pipefail
    report="$(cargo test --locked --offline -p jeeves --lib native_shell_ -- --test-threads=1)"
    printf '%s\n' "$report"
    for case in bounded_preview timeout_includes credentials log_failure; do
        grep -Eq "native_shell_$case.* \.\.\. ok$" <<< "$report"
    done
