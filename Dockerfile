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
COPY engine/kernel/Cargo.toml ./engine/kernel/
COPY engine/loop/Cargo.toml ./engine/loop/
COPY engine/verification/Cargo.toml ./engine/verification/
COPY engine/runtime/Cargo.toml ./engine/runtime/
COPY engine/harness/Cargo.toml ./engine/harness/
COPY infrastructure/config/Cargo.toml ./infrastructure/config/
COPY infrastructure/workspace/Cargo.toml ./infrastructure/workspace/
COPY infrastructure/state/Cargo.toml ./infrastructure/state/
COPY infrastructure/provider/Cargo.toml ./infrastructure/provider/
COPY infrastructure/memory/Cargo.toml ./infrastructure/memory/
COPY infrastructure/hooks/Cargo.toml ./infrastructure/hooks/
COPY infrastructure/tool-api/Cargo.toml ./infrastructure/tool-api/
COPY infrastructure/tools/Cargo.toml ./infrastructure/tools/
COPY infrastructure/mcp/Cargo.toml ./infrastructure/mcp/
COPY infrastructure/connector/Cargo.toml ./infrastructure/connector/
COPY infrastructure/device-hosts/Cargo.toml ./infrastructure/device-hosts/
COPY capabilities/packs/Cargo.toml ./capabilities/packs/
COPY capabilities/research-pack/Cargo.toml ./capabilities/research-pack/
COPY applications/engine-host/Cargo.toml ./applications/engine-host/
COPY applications/assistant/Cargo.toml ./applications/assistant/
COPY applications/ops/Cargo.toml ./applications/ops/
COPY applications/channels/Cargo.toml ./applications/channels/
COPY applications/client/Cargo.toml ./applications/client/
COPY applications/engine-local/Cargo.toml ./applications/engine-local/
COPY applications/app-server/Cargo.toml ./applications/app-server/
COPY evaluation/runner/Cargo.toml ./evaluation/runner/
COPY clients/cli/Cargo.toml ./clients/cli/
COPY protocol/Cargo.toml ./protocol/
COPY protocol/noop-macros/Cargo.toml ./protocol/noop-macros/
COPY protocol/settings/Cargo.toml ./protocol/settings/
# Every library crate gets an empty lib.rs and the CLI an empty main. Our own stub crates
# may fail to link against each other; `|| true` is fine because only the dependency
# artefacts are wanted from this step.
RUN for crate in engine/*/ infrastructure/config/ infrastructure/workspace/ infrastructure/state/ infrastructure/provider/ infrastructure/memory/ infrastructure/hooks/ infrastructure/tool-api/ infrastructure/tools/ infrastructure/mcp/ infrastructure/connector/ infrastructure/device-hosts/ capabilities/*/ applications/*/ clients/cli/ evaluation/runner/ protocol/ protocol/noop-macros/ protocol/settings/; do mkdir -p "$crate/src" && : > "$crate/src/lib.rs"; done \
    && rm clients/cli/src/lib.rs \
    && echo 'fn main() {}' > clients/cli/src/main.rs \
    && cargo build --release --locked -p jeeves-cli || true
# Then the real sources on top. Touch them: COPY keeps the context's mtimes, which can be
# older than the stubs, and cargo would then keep the stub builds.
COPY engine ./engine
COPY infrastructure ./infrastructure
COPY capabilities ./capabilities
COPY applications ./applications
COPY clients ./clients
COPY evaluation ./evaluation
COPY protocol ./protocol
RUN find engine infrastructure capabilities applications clients evaluation protocol -path '*/src/*.rs' -exec touch {} + \
    && cargo build --release --locked -p jeeves-cli

FROM golang:1.26-bookworm AS relay
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY platform/internal/cloudkit ./platform/internal/cloudkit
COPY platform/gateway ./platform/gateway
RUN CGO_ENABLED=0 go build -trimpath -o /out/jeeves-desktop-relay ./platform/gateway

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
RUN useradd --create-home --shell /bin/bash jeeves
USER jeeves
# The private gateway and control plane reach this listener over the cluster network.
ENV JEEVES_OPS_HOST=0.0.0.0
ENV JEEVES_HOME=/home/jeeves/.jeeves
VOLUME /home/jeeves/.jeeves
EXPOSE 7777

ENTRYPOINT ["jeeves"]
CMD ["runtime"]
