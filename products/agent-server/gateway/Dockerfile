FROM node:22-bookworm-slim AS web
WORKDIR /app
COPY package.json package-lock.json tsconfig.base.json ./
COPY products/browser-worker/package.json ./products/browser-worker/
COPY products/web/ ./products/web/
COPY core/protocol/schema/typescript/ ./core/protocol/schema/typescript/
COPY core/protocol/typescript/ ./core/protocol/typescript/
RUN npm ci && npm run build --workspace @jeeves/dashboard

FROM golang:1.26-bookworm AS build
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY products/agent-server/cloudkit ./products/agent-server/cloudkit
COPY products/agent-server/gateway ./products/agent-server/gateway
RUN CGO_ENABLED=0 go build -trimpath -o /out/jeeves-gateway ./products/agent-server/gateway

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/jeeves-gateway /usr/local/bin/jeeves-gateway
COPY --from=web /app/products/web/dist /app/dashboard
ENV GW_DASHBOARD_DIR=/app/dashboard
USER 1000:1000
EXPOSE 8080
ENTRYPOINT ["jeeves-gateway"]
