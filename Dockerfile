# syntax=docker/dockerfile:1
FROM node:22-alpine AS web
WORKDIR /src/web
COPY web/package.json web/pnpm-lock.yaml ./
RUN corepack enable && pnpm install --frozen-lockfile
COPY web ./
RUN pnpm build

FROM rust:1-slim-bookworm AS server
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN cargo build --release --locked -p vdb-server

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 vdb
COPY --from=server /src/target/release/vdb-server /usr/local/bin/
COPY --from=web /src/web/dist /srv/web
ENV VDB_WEB_DIR=/srv/web VDB_LISTEN=0.0.0.0:8080
USER vdb
EXPOSE 8080
ENTRYPOINT ["vdb-server"]
