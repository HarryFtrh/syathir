# Cloudflare Pingora Rust Edge Gateway Dockerfile
FROM rust:1.85-alpine AS builder
RUN apk add --no-cache musl-dev perl make cmake clang llvm-dev gcc g++

WORKDIR /build
COPY Cargo.toml ./
COPY src/ ./src/
RUN cargo build --release

FROM alpine:3.21
RUN apk add --no-cache ca-certificates libgcc
WORKDIR /app
COPY --from=builder /build/target/release/syathir-pingora-gateway /app/gateway

EXPOSE 80 443
CMD ["/app/gateway"]
