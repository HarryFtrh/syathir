# Changelog

All notable changes to the **Syathir** framework workspace are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.1] - 2026-12-06

### Fixed
- **`App::with_broadcast` SSE Route Normalization (`syathir-http`)**:
  - Automatically appends `/{channel}` when callers pass a prefix path (e.g. `"/api/v1/realtime/stream"`) so `authorized_sse_channel_handler` (`Path<String>`) never 404s.

## [1.0.0] - 2026-12-06

### Added
- **First-Class Runtime Worker & Version CLI (`syathir-http`, `syathir-core`, `syathir`)**:
  - Added `App::run_cli_with_worker(|state| ...)` so applications can expose a native `<app> work` subcommand alongside `serve`, `down`, `up`, `version`, and `help` without custom arg interception.
  - Added `syathir::VERSION` (`syathir_core::VERSION`) and built-in `version` / `--version` / `-V` runtime CLI command.

### Fixed
- **Database Pool Acquire Timeout (`syathir-orm`)**:
  - Wired `.acquire_timeout(opts.connect_timeout)` on SQLx/SeaORM connection pools so exhausted pools fail fast cleanly instead of hanging indefinitely under load.
  - Improved `RowExt` typed column extraction ergonomics.
- **RBAC & Validation (`syathir-auth`, `syathir-validation`)**:
  - Refined configurable `RbacPolicy` matching and request validation helpers.

## [0.1.0] - 2026-11-28

### Added
- **Core & Modular Architecture (`syathir`, `syathir-core`, `syathir-module`)**:
  - One-liner convention-over-configuration application boot (`syathir::boot()`), DI `ServiceContainer`, `Contract<T>` request/container extractor, async `Pipeline`, and modular bounded-context architecture.
  - Workspace-wide `#![forbid(unsafe_code)]` enforced across all 24 crates.
- **Ergonomic Procedural Macros (`syathir-macros`)**:
  - `#[syathir::main]` async entrypoint attribute macro.
  - `#[syathir::job(...)]` attribute macro generating `Job` implementations with configurable queue, retries, backoff, timeout, delay, unique lock TTL, and JSON payload serialization.
  - `#[derive(ApiResource)]` derive macro supporting `#[resource(skip)]`, `#[resource(rename = "...")]`, and `#[resource(skip_if_none)]`.
- **HTTP, Security, Real-Time & API Layer (`syathir-http`, `syathir-validation`, `syathir-limiter`)**:
  - Built on Axum 0.8 & Tower with CSRF protection, ETag, HTTP Range responses, Idempotency keys, RFC 9457 Problem Details, Server-Timing, CSP builder, API Versioning, Maintenance Mode, ACME HTTP-01 challenges, `robots.txt` / `sitemap.xml`, and `security.txt`.
  - Application security primitives (`syathir::security`): `escape_html`, `validate_upload_bytes` (allowlist + magic-bytes signature checks), `safe_upload_headers` (`nosniff` + `CSP: sandbox`), `LoginThrottle`, plus `CsvBuilder` / `csv_response` with Excel formula-injection neutralization.
  - Programmatic `OpenApiBuilder` (OpenAPI v3.1) with `:param` path normalization, `.merge_spec()` integration, and built-in Scalar (`/docs`) & Swagger UI (`/docs/swagger`).
  - RFC 6455 `WebSocketHub` multi-room broadcast, W3C Server-Sent Events (`SseStream` / `LastEventId`), and NDJSON streaming.
  - `FormRequest` validation extractors, fluent `Password` complexity rule, signed URLs, webhook signature verification (Stripe, GitHub, Midtrans), and sliding-window / tiered rate limiting (Memory, Database, Redis).
- **Database, Search, Seeding & Feature Flags (`syathir-orm`, `syathir-search`, `syathir-cache`, `syathir-feature`)**:
  - SeaORM integration for PostgreSQL, SQLite, and MySQL with read/write replica routing (`ReplicatedDb`), soft deletes, `RowExt` row extraction, O(1) keyset `CursorPage` pagination, audit trails, and fail-closed PostgreSQL Row Level Security (RLS) with generic N-scope `with_scope_transaction`.
  - Model factories, deterministic `Faker`, and `DatabaseSeeder` with progress reporting.
  - Full-text search (`syathir-search`) across PostgreSQL, SQLite FTS, and Meilisearch.
  - Multi-driver `Cache` with tags, distributed locks, stale-while-revalidate (SWR), and `SingleFlight` stampede protection.
  - Runtime feature flags (`syathir-feature`) with global, scoped, and deterministic percentage rollouts.
- **Authentication & Security (`syathir-auth`)**:
  - Argon2id password hashing, session & bearer token guards, password reset flows, login throttling, TOTP 2FA, Passkey / WebAuthn, JWKS verification, configurable zero-hardcode `RbacPolicy`, and OAuth2 social login (`oauth`: Google & GitHub).
- **Queues, Scheduling, Events, Mail & Notifications (`syathir-queue`, `syathir-schedule`, `syathir-event`, `syathir-mail`, `syathir-notify`)**:
  - Multi-driver job queues (Memory, Database transactional queue, Redis) with `JobBatch`, sequential `JobChain`, unique job deduplication, Dead-Letter Queue (DLQ), and worker pools with configurable graceful shutdown drain (`with_drain_timeout`), memory/time/job limits, pause/resume, and rolling restarts.
  - Cron & interval task scheduler with distributed locks (Memory, Database, Redis) and timezone support.
  - Synchronous & queued domain `EventBus` with CloudEvents v1.0 formatting, SMTP/Fake `Mailer`, and multi-channel notifications (Mail, Database, Slack/Discord HTTP Webhooks).
- **Frontend, Views, Storage & i18n (`syathir-inertia`, `syathir-view`, `syathir-storage`, `syathir-i18n`)**:
  - Full Inertia.js v2 protocol support (shared props, partial reloads, deferred & merge props) for Svelte 5, Vue 3, and React TSX.
  - SSTI-safe `ViewEngine` supporting `@extends`, `@section`/`@yield`, `@include`, `@if`/`@else`/`@unless`, and `@foreach`/`@empty`.
  - Unified `Storage` abstraction (Local, Memory, S3/MinIO/R2) with streaming downloads, spooled uploads, presigned GET & PUT upload URLs, and Windows 8.3 short-name path hardening.
  - Locale negotiation middleware and JSON/nested translation catalogs (`syathir-i18n`).
- **Observability, Testing & CLI (`syathir-telemetry`, `syathir-test`, `syathir-cli`)**:
  - Structured JSON/Pretty logs, W3C `traceparent` & `baggage` propagation, Prometheus `/metrics`, OpenTelemetry OTLP/HTTP JSON trace exporter (`OtlpConfig` / `OtlpLayer`), and `/__syathir/inspector` request dashboard.
  - Declarative `.syathir` Schema DSL compiler with LSP server, reversible migration diffing, OpenAPI 3.1 codegen, and Svelte/Vue/React/Flutter client generation.
  - Full `syathir` / `cargo-syathir` CLI (`new`, `dev`, `work`, `repl`, `docs`, `check`, `split`, `env:encrypt`, `down`/`up`, queue & schedule management, Docker/Systemd/Reverse-Proxy scaffolding).
