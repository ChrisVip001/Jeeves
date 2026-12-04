# Jeeves's container image: a multi-stage build; the runtime image keeps only the binary, the
# sandbox and CA certificates.
#
#   docker build -t jeeves .
#   Deploy on the private Runtime network. The Go gateway owns the public listener.
#   docker run --rm -it -v jeeves-state:/home/jeeves/.jeeves -e ANTHROPIC_API_KEY=… jeeves app-server
#
# All state (state.db, SOUL.md, skills, outbox, traces) lives in JEEVES_HOME, so one volume
# carries it.

# ---- Build -----------------------------------------------------------------
# Builder and runtime share one Debian release (trixie), so the binary's glibc matches.
FROM rust:1.100-slim-trixie AS builder
WORKDIR /src
# Manifests first, with stub sources: the dependency layer is cached by Docker, so a code
# change does not rebuild every dependency.
COPY Cargo.toml Cargo.lock ./
COPY core/protocol/kernel/Cargo.toml ./core/protocol/kernel/
COPY core/harness/loop/Cargo.toml ./core/harness/loop/
COPY core/verify/Cargo.toml ./core/verify/
COPY core/runtime/Cargo.toml ./core/runtime/
COPY core/security/Cargo.toml ./core/security/
COPY core/context/Cargo.toml ./core/context/
COPY core/planner/Cargo.toml ./core/planner/
COPY core/harness/Cargo.toml ./core/harness/
COPY core/eval/Cargo.toml ./core/eval/
COPY capabilities/coding/Cargo.toml ./capabilities/coding/
COPY products/channels/Cargo.toml ./products/channels/
COPY core/config/Cargo.toml ./core/config/
COPY core/state/workspace/Cargo.toml ./core/state/workspace/
COPY core/state/Cargo.toml ./core/state/
COPY core/model/Cargo.toml ./core/model/
COPY core/memory/Cargo.toml ./core/memory/
COPY core/harness/hooks/Cargo.toml ./core/harness/hooks/
COPY core/tools/api/Cargo.toml ./core/tools/api/
COPY core/tools/Cargo.toml ./core/tools/
COPY core/mcp/Cargo.toml ./core/mcp/
COPY core/connectors/Cargo.toml ./core/connectors/
COPY capabilities/computer-use/Cargo.toml ./capabilities/computer-use/
COPY execution/autonomous/Cargo.toml ./execution/autonomous/
COPY execution/workflow/Cargo.toml ./execution/workflow/
COPY execution/hybrid/Cargo.toml ./execution/hybrid/
COPY examples/reconciliation/Cargo.toml ./examples/reconciliation/
COPY examples/reconciliation-agent/Cargo.toml ./examples/reconciliation-agent/
COPY capabilities/personal-ops/Cargo.toml ./capabilities/personal-ops/
COPY capabilities/deep-research/Cargo.toml ./capabilities/deep-research/
COPY products/cli/engine-host/Cargo.toml ./products/cli/engine-host/
COPY products/cli/assistant/Cargo.toml ./products/cli/assistant/
COPY products/cli/ops/Cargo.toml ./products/cli/ops/
COPY capabilities/personal-ops/channels/Cargo.toml ./capabilities/personal-ops/channels/
COPY core/protocol/client/Cargo.toml ./core/protocol/client/
COPY products/cli/engine-local/Cargo.toml ./products/cli/engine-local/
COPY products/cli/app-server/Cargo.toml ./products/cli/app-server/
COPY products/cli/eval-driver/Cargo.toml ./products/cli/eval-driver/
COPY products/cli/Cargo.toml ./products/cli/
COPY core/protocol/Cargo.toml ./core/protocol/
COPY core/protocol/noop-macros/Cargo.toml ./core/protocol/noop-macros/
# Warm the dependency cache using the workspace manifests and minimal crate roots.
RUN find . -mindepth 2 -name Cargo.toml -exec sh -c 'for manifest do dir=$(dirname "$manifest"); mkdir -p "$dir/src"; : > "$dir/src/lib.rs"; done' sh {} + \
    && echo 'fn main() {}' > products/cli/src/main.rs \
    && echo 'fn main() {}' > examples/reconciliation-agent/src/main.rs \
    && cargo build --release --locked -p jeeves-cli
# Then the real sources on top. Touch them: COPY keeps the context's mtimes, which can be
# older than the stubs, and cargo would then keep the stub builds.
COPY core ./core
COPY execution ./execution
COPY profiles ./profiles
COPY capabilities ./capabilities
COPY products ./products
COPY evals ./evals
COPY examples ./examples
RUN find core execution profiles capabilities products examples evals -path '*/src/*.rs' -exec touch {} + \
    && cargo build --release --locked -p jeeves-cli

FROM golang:1.26-bookworm AS relay
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY products/agent-server/cloudkit ./products/agent-server/cloudkit
COPY products/agent-server/gateway ./products/agent-server/gateway
RUN CGO_ENABLED=0 go build -trimpath -o /out/jeeves-desktop-relay ./products/agent-server/gateway

# ---- Runtime ---------------------------------------------------------------
FROM debian:trixie-slim
# bubblewrap = the Linux sandbox backend. run_command executes nothing without it (on
# purpose: never outside a sandbox), so the exec tools inside a container need it.
# ca-certificates for provider and MCP HTTPS.
RUN apt-get update \
    && apt-get install -y --no-install-recommends bubblewrap ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /src/target/release/jeeves /usr/local/bin/jeeves
COPY --from=relay /out/jeeves-desktop-relay /usr/local/bin/jeeves-desktop-relay

# Run as non-root: nothing in the container needs privilege.
RUN useradd --uid 1000 --create-home --shell /bin/bash jeeves \
    && install -d -m 0700 -o 1000 -g 1000 /home/jeeves/.jeeves
USER 1000:1000
# The private gateway and control plane reach this listener over the cluster network.
ENV JEEVES_OPS_HOST=0.0.0.0
ENV JEEVES_HOME=/home/jeeves/.jeeves
VOLUME /home/jeeves/.jeeves
EXPOSE 7777

ENTRYPOINT ["jeeves"]
CMD ["runtime"]
