# Multi-stage minimal Dockerfile for Syathir (~30MB runtime)
# Stage 1: Build binary
FROM rust:1.85-bookworm AS builder
WORKDIR /workspace
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY examples/sample_app ./examples/sample_app
WORKDIR /workspace/examples/sample_app
RUN cargo build --release

# Stage 2: Minimal runtime image
FROM debian:bookworm-slim AS runner
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 wget && rm -rf /var/lib/apt/lists/*
RUN useradd -m -u 1001 -s /bin/sh syathir
WORKDIR /app

COPY --from=builder --chown=syathir:syathir /workspace/examples/sample_app/target/release/sample_app /app/server
COPY --from=builder --chown=syathir:syathir /workspace/examples/sample_app/migrations /app/migrations
COPY --from=builder --chown=syathir:syathir /workspace/examples/sample_app/src/views /app/views

USER syathir
# APP_PORT defaults to 8000 — override in docker-compose.yml or .env
ARG APP_PORT=8000
ENV APP_PORT=${APP_PORT}
EXPOSE ${APP_PORT}
HEALTHCHECK --interval=5s --timeout=3s --retries=3 CMD wget -qO- http://127.0.0.1:${APP_PORT}/readyz || exit 1

CMD ["/app/server"]
