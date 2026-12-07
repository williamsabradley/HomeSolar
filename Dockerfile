# Production image: builds the web UI and both Rust binaries (server, collector).
FROM node:22-alpine AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY db db
COPY registers.yaml .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release && cp target/release/server target/release/collector /usr/local/bin/

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates tzdata && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=build /usr/local/bin/server /usr/local/bin/collector /usr/local/bin/
COPY --from=web /web/dist /app/web/dist
COPY registers.yaml /app/registers.yaml
ENV WEB_DIR=/app/web/dist REGISTERS_FILE=/app/registers.yaml HTTP_PORT=9000
EXPOSE 9000
CMD ["server"]
