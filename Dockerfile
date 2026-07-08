# syntax=docker/dockerfile:1.7

ARG DEBIAN_VERSION=bookworm-slim
ARG NODE_VERSION=22-bookworm-slim
ARG RUST_VERSION=1-bookworm

FROM node:${NODE_VERSION} AS frontend-builder
WORKDIR /app/frontend

COPY frontend/package.json frontend/package-lock.json ./
RUN npm ci

COPY frontend/ ./
ARG VITE_ALLOWED_PARENT_ORIGIN=
ENV VITE_ALLOWED_PARENT_ORIGIN=${VITE_ALLOWED_PARENT_ORIGIN}
RUN npm run build

FROM rust:${RUST_VERSION} AS backend-builder
WORKDIR /app

COPY Cargo.toml Cargo.lock ./
COPY src/ ./src/
RUN cargo build --release --locked && strip target/release/mooncode

FROM debian:${DEBIAN_VERSION} AS luals-downloader

ARG LUA_LS_VERSION=3.18.2
ARG TARGETARCH
ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl tar \
    && rm -rf /var/lib/apt/lists/*

RUN set -eux; \
    arch="${TARGETARCH:-$(dpkg --print-architecture)}"; \
    case "$arch" in \
      amd64) lua_ls_arch="x64" ;; \
      arm64) lua_ls_arch="arm64" ;; \
      *) echo "unsupported architecture: $arch" >&2; exit 1 ;; \
    esac; \
    curl -fsSL \
      "https://github.com/LuaLS/lua-language-server/releases/download/${LUA_LS_VERSION}/lua-language-server-${LUA_LS_VERSION}-linux-${lua_ls_arch}.tar.gz" \
      -o /tmp/lua-language-server.tar.gz; \
    mkdir -p /opt/lua-language-server; \
    tar -xzf /tmp/lua-language-server.tar.gz -C /opt/lua-language-server; \
    rm /tmp/lua-language-server.tar.gz; \
    /opt/lua-language-server/bin/lua-language-server --version

FROM debian:${DEBIAN_VERSION} AS runtime

ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl libstdc++6 tini \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 app \
    && useradd --uid 10001 --gid app --home-dir /app --shell /usr/sbin/nologin app \
    && mkdir -p /app/frontend /tmp/mooncode \
    && chown -R app:app /app /tmp/mooncode

COPY --from=backend-builder /app/target/release/mooncode /usr/local/bin/mooncode
COPY --from=frontend-builder --chown=app:app /app/frontend/dist/ /app/frontend/
COPY --from=luals-downloader /opt/lua-language-server/ /opt/lua-language-server/

ENV MOONCODE_ADDR=0.0.0.0:3000 \
    MOONCODE_STATIC_DIR=/app/frontend \
    MOONCODE_TMP_ROOT=/tmp/mooncode \
    MOONCODE_LUA_RUNTIME="Lua 5.4" \
    PATH="/opt/lua-language-server/bin:${PATH}" \
    RUST_LOG=mooncode=info,tower_http=info

USER app
EXPOSE 3000

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD curl -fsS http://127.0.0.1:3000/editor >/dev/null || exit 1

ENTRYPOINT ["tini", "--"]
CMD ["mooncode"]
