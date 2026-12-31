> [!NOTE]
> **Penggunaan Pribadi / Personal-Use Project** — Syathir dikembangkan utamanya untuk kebutuhan produksi pribadi/internal penulis dan dibagikan secara terbuka di bawah lisensi **[MIT](LICENSE)**.

# Changelog

All notable changes to the **Syathir** framework workspace are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [3.2.0] - 2026-12-31

### Added
- **Standalone Hyper Slowloris & Connection Cap Hardening (`syathir-http`)**: Replaced default `axum::serve` with `hyper::server::conn::http1::Builder` enforcing `HTTP_HEADER_READ_TIMEOUT_SECS` (default `10s`), `HTTP_MAX_CONNECTIONS` TCP connection cap (`4096`), `HTTP_MAX_CONCURRENT_REQUESTS` load shedding, `HTTP_PRE_DRAIN_DELAY_MS` K8s readiness drain window, `with_upgrades()` WebSocket support, and graceful drain with `ConnectInfo<SocketAddr>`.
- **Opt-In GraphQL (`--features graphql`) & gRPC (`--features grpc`) Transports**: Added `syathir_http::graphql` (`async-graphql 7` + `async-graphql-axum`, fail-closed `max_depth=10`, `max_complexity=200`, `max_body_bytes=1 MiB`, introspection/playground disabled by default, `IsolationScopes` propagation) and `syathir_http::grpc` (`tonic 0.13`, bounded concurrency per connection, HTTP/2 keepalive, W3C `traceparent` + `IsolationScopes` metadata extractors, and `serve_grpc_with_tasks` graceful drain).
- **6 Enterprise Service & Ops Primitives**: Added `ServiceCircuitBreaker` / `CircuitBreakerRegistry` (`Closed -> Open -> HalfOpen` single-probe gate), generic `DistributedLock` (`LockGuard`, `MemoryLockBackend`, `ScheduleLockAdapter`, lease-loss abort via `tokio::select!`), declarative `StateMachine<S, Ctx>` & multi-level `ApprovalChain`, chunked `RetentionRunner` (with optional S3/LocalDisk NDJSON archival), SaaS `EntitlementManager` + `PaymentWebhookVerifier`, and protected `ops_dashboard_router` (constant-time SHA-256 Bearer auth + `Cache-Control: no-store`).
- **Global `BackgroundTasks` (`TaskTracker` + `CancellationToken`)**: Added `AppState::tasks` (`spawn_background`, `shutdown_token`, `cancel_and_drain`) automatically drained in `App::serve()`, plus automatic `OtlpExporter` (`flush_otlp`) and `AppAuditExt::with_audit_sink` graceful shutdown flushing.
- **Compile-Time `Record::COLUMNS`, Typed `QueryBuilder`, & `Record::verify_schema`**: Added `Record::COLUMNS` on the `Record` trait and `#[derive(Record)]`, `QueryBuilder::where_col_eq`/`where_col_ne`/`where_col_in`/`order_col_asc`/`order_col_desc` taking `Column<M, T>`, `Record::verify_schema(&db)` startup drift probe, re-exported `hash_password_async`/`verify_password_async` (semaphore-bounded), and added `parse_xlsx_async`, `PdfDocument::render_async`/`into_response_async`, `UploadedFile::validate_max_size_async`, `escape_like_prefix`, and `App::route_layer`.
- **Redis Cluster `{tag}` Safety**: Added sanitized Redis Cluster hash-tags (`{tag}`) across `RedisThrottleStore` and `RedisSessionRegistryStore` and replaced cross-slot `MGET`/`DEL` with single-key pipelined commands.
- **Repeatable Benchmarks & Production Soak Suite**: Added zero-dependency `cargo bench -p syathir --features "full,testing" --bench hot_paths` and 4-pillar release soak suite `tests/prod_soak_sustain.rs` (Slowloris, 400k-row Postgres `EXPLAIN ANALYZE` 0 `Seq Scan`, 10x pool saturation, and sustained mixed-load RSS/FD/latency soak).

### Performance & Big-O
- **N+1 SQL & Redis Elimination**: Batched Redis `MGET`/`redis::pipe()` in `RefreshTokenStore`, `RedisTokenStore`, `TaggedCache` (`get_many`/`set_many`), and `RedisQueue` unique-lock rollback; batched SQL `IN (...)` & multi-row `INSERT` in `DatabaseOutbox`, `Pivot`, `DatabaseRbacStore`, `RbacSeeder`, and `FixtureLoader`; parallelized `Schedule::run_due`/`run_all`, `Notifier::send`, and `dispatch_alerts`.
- **Algorithmic & Lock Contention Upgrades**: 64-shard `MemoryLimiter` with monotonic `Instant` & `select_nth_unstable_by`; min-heap `BinaryHeap` in `MemoryDriver`; `VecDeque` FIFO in `IdempotencyStore`, `SseReplayBuffer`, `QueryProfiler`, and `InMemoryAlertSink`; `O(k)` reverse-index `client_rooms` in `WebSocketHub`; `AtomicU64` expiry fast-path & lazy unique locks in `MemoryQueue`; read-lock fast-path in `EventBus::dispatch_queued`; `Arc<[BeforeHook]>` in `Gate`; zero-alloc ASCII search in `MemoryEngine`; pre-serialized `Bytes` in `App::with_openapi_spec`.
- **Cross-Engine DB Indexes**: Added 8 idempotent indexes across Postgres, MySQL/MariaDB, and SQLite (`_syathir_jobs`, `_syathir_jobs_failed`, `auth_oauth_states`, `schedule_runs`, `schedule_dead_letters`, `auth_device_sessions`, `auth_purpose_tokens`, `cache` Postgres `varchar_pattern_ops`, `user_roles`).

### Security & Production Blind Spots
- Fixed `MatchedPath` ordering in `App::with_metrics` (via `route_layer`), allowlisted HTTP `method` Prometheus labels, excluded `text/event-stream` (SSE) & small payloads (`<512B`) from `CompressionLayer`, enforced default body limit + `Content-Length` guard in `into_router()`, moved `RedisLimiter` & `DatabaseScheduleLockDriver` to authoritative server clocks, added `LIKE ... ESCAPE` in `cursor.rs`, hardened `deny.toml` (`yanked = "deny"`, banned `openssl-sys`/`native-tls`), deduplicated `base64 = "0.22"`, and closed all cross-cutting multi-tenant/auth/worker/outbox flow findings.

## [3.1.0] - 2026-12-29

### Added
- **Documents, Import, Barcode & Image Ops**: Added built-in PDF export (`syathir_http::export::pdf`), CSV/XLSX data import (`syathir_http::import`), QR/Barcode generation (`syathir_http::barcode`), and storage image operations (`syathir_services::storage::image_ops`).
- **Zero-Dependency Pure-Rust Cron Parser**: Replaced the external `cron` (`phf` / `phf_macros` / `syn 2`) dependency with a fast pure-Rust 5/6/7-field + `@` shorthand cron parser (`syathir_services::schedule::cron_expr`).
- **Shared Redis Crate & Architecture Hardening**: Unified Redis connection management in `syathir-redis`, expanded security/auth/ORM/CLI hardening across all 9 workspace crates, and updated MSRV to Rust `1.94`.

## [3.0.1] - 2026-12-20

### Security & Hardening
- **Storage `SYENC2` Streaming Encryption**: Fixed exact 64 KiB multiple authentication mismatch via final empty authenticated chunk, implemented `Driver::put_stream` with private `0o600` temp spooling (no full-RAM buffering), fixed `EncryptedDisk::size()` header read, bounded default `Driver::put_stream` via `STORAGE_MAX_STREAM_BYTES`, and validated `CWEBP_BIN`.
- **Auth, Session & Multi-Tenancy**: Fixed `SessionRegistry::derive_session_id` parity in `user_from_token` and `refresh_token`, added Passkey attested credential data verification, OAuth Login-CSRF state cookie, distributed multi-node `TotpStore::verify_and_record_totp`, `is_production_like()` staging parity across auth/inspector/mTLS/scope/maintenance/subscriber, removed IP-based auth throttling in favor of account/token keys, and added fail-closed `DbRule::*_scoped` + MySQL cross-tenant `IF(...)` upsert guards + M2M pivot constraints.
- **HTTP, Realtime & Services**: Enforced WebSocket RFC 6455 client masking & fragment reassembly (`read_client_message`), strict RFC 9421 signature validation, strong ETag `If-Range`, bounded `BroadcastHub` & `Inspector` fanout semaphores, default `HTTP_REQUEST_TIMEOUT_SECS`, `SafeAlertDnsResolver`, `W3cBaggage` 8 KiB / 180-member cap, `Password::default()` 128-char cap, and `RedisQueue` atomic CAS lease/DLQ + unique lock rollback.

### Fixed & DX
- Fixed `BootOptions::without_auth_routes()` wiring, `ReplicatedDb::primary()` non-sticky reads & multi-replica `DATABASE_REPLICA_URLS` shutdown, `generate_repository_rs` mass-assign sync, `syathir new <path>` parent directory & `0o600` `.env`, `Decimal::abs()` overflow on `i128::MIN`, async `check_storage_directory`, `syathir doctor` base64 key byte-length & IPv6 host parsing, and cleared all `cargo clippy --all-targets --all-features -- -D warnings` lints.

## [3.0.0] - 2026-12-16

### Breaking Changes
- **Lean PostgreSQL-First Default Features**: Slimmed `syathir` `default` features from 32 down to 12 core features (`orm`, `postgres`, `auth`, `database-auth`, `validation`, `module`, `view`, `inertia`, `cache`, `limiter`, `telemetry`, `macros`) — cutting ~101 default crates (no `libsqlite3-sys`, `reqwest`, `clickhouse`, `mail`, `queue`, `storage`, `search`, `redis` unless opted in or using `features = ["full"]`).
- **Native Space-Separated CLI**: Removed all legacy colon-style CLI commands (`key:generate`, `migrate:fresh`, `db:seed`, `db:wipe`, `cache:clear`, `route:list`, `storage:link`, `stub:publish`, `openapi:export`, `env:encrypt`, `search:index`, `deploy:systemd`, etc.) in favor of unified space-separated subcommands (`syathir db ...`, `syathir auth ...`, `syathir env ...`, `syathir cache ...`, `syathir storage ...`, `syathir search ...`, `syathir routes`, `syathir deploy systemd`).
- **Major Dependency Upgrades**: Upgraded `sqlx` to `0.9.1`, `redis` to `1.8.5`, `reqwest` to `0.13.5`, `tower-http` to `0.7.1`, `validator` to `0.21.0`, `cron` to `0.17.0`, and RustCrypto (`aes-gcm 0.11`, `hmac 0.13`, `sha1 0.11`, `sha2 0.11`).
- **Vue 3 & RFC 6648 Defaults**: `syathir new` and interactive wizard now default to Vue 3 + Inertia, `detect_migration_dialect` defaults to `"postgres"`, `GeneratorOptions::default()` defaults to `modular: true`, and all frontend scaffolds (Vue, Svelte, React) use RFC 6648 `csrf-token` with automatic `router.on('before', ...)` CSRF interceptors.

### Added
- **Official PostgreSQL System Migration & Unified Seeding**: Added `syathir db init-system` (exact schema match for all framework stores), `syathir db setup` (`migrate` + `seed`), `DB_AUTO_ENSURE_TABLES` production guard (auto `false` when `APP_ENV=production`), unified `syathir db seed [--force]` backed by `SqlSeeder` (`database/seeders/*.sql`), and `syathir add seeder` emitting `.sql` templates.
- **Built-In Typed `RbacSeeder` & Secure Admin Provisioning**: Added `syathir::auth::RbacSeeder` (fluent, idempotent, zero raw SQL) and `syathir auth create-admin` (Argon2id hashing directly into DB, zero plaintext credentials in repo).
- **Single-Binary Embedded Assets & Migrations**: Added `EmbeddedAssets` + `embed_assets!` (MIME, ETag, `304 Not Modified`, immutable caching) and `Migrator::from_embedded` / `SqlSeeder::from_embedded`.
- **Layered Multi-Env Config**: Added `AppConfig::load_layered(root)` (`config/default.toml` → `config/{APP_ENV}.toml` → `.env`/OS env override) and scaffolded `config/default.toml` in `syathir new`.
- **Runtime Ops / Actuator Dashboard & File Logging**: Added `ops_router(OpsConfig)` (`/ui`, `/info`, `/env` auto-redacted, `/health`, `/routes` guarded by `OPS_TOKEN`), optional daily rotating `LOG_FILE` (`LOG_ROTATE=daily|none`), and `git_hygiene` + `cargo-audit` CVE checks in `syathir doctor`.
- **Auto Admin Panel & Opt-In gRPC Split**: Added `syathir schema admin` (unified Vue 3 + Inertia + RBAC `v-can` Admin Panel) and `syathir split module <name> --grpc` (`proto3` + `tonic` scaffold).

### Refactored
- Split all 14 monolithic production files (`>1,100` lines) across `syathir-auth`, `syathir-cli`, `syathir-http`, `syathir-orm`, `syathir-services`, and `syathir` into focused submodules with 100% public API compatibility (618/618 unit tests passing, 0 CVEs via `cargo-audit`).

## [2.5.0] - 2026-12-13

### Added
- **Migration-Aware Repositories & SQL Drift Auditing**: Added repository scaffolding, typed `Column<M, T>` predicates/updates, fail-closed `ScopedDb` / `ScopedTx` tenant enforcement across writes and queries, and `syathir check` SQL drift + `ValidatedJson`/`ValidatedQuery`/`ValidatedPath` handler audits.
- **Scheduler & Worker Reliability**: Added per-task retry policies, persistent dead-letter queues, run history tables (`DatabaseScheduleStore`), structured alerts (`TracingAlertSink`, `CallbackAlertSink`, `WebhookAlertSink`, `NotifierAlertSink`, `AlertKind::LockReleaseFailed`), and W3C trace propagation from `Schedule` to `Worker`.
- **Reproducible Builds & Testing Ergonomics**: Enforced pinned git `rev`/`tag` + `--locked` Docker/deploy checks in `syathir check`, generated `--locked` Dockerfiles & deploy defaults, scaffolded starter `tests/integration_test.rs` with `syathir = { features = ["testing"] }`, and added `TestClient` cookie jar/CSRF helpers and `get_sse` streaming assertions.

### Security & Reliability
- Propagated expired lock cleanup errors in `DatabaseScheduleLockDriver::acquire` and emitted `AlertKind::LockReleaseFailed` alerts with structured warnings when scheduler lock release fails.
- Made `RecoveryCodeSet::generate` and `RecoveryCodeSet::hash_code` fail-closed on OS CSPRNG failures (`Result<...>`) instead of falling back or ignoring entropy errors.

## [2.3.1] - 2026-12-08

### Security
- **SSRF & DNS Rebinding Protection**: Unified DNS-pinning `syathir_core::proxy::resolve_safe_host` across `HttpClient`, `HttpWebhookChannel`, and `OAuth` with redirect blocking and `%`-encoded host rejection.
- **Auth & RBAC Hardening**: Added OAuth2 PKCE (`S256`) and strict `email_verified` checks (Google, GitHub, custom providers); enforced `validate_app_key()` in `Auth::from_db`/`from_database`; made `RbacPolicy::allows` fail-closed on empty/malformed specs; redaction on `SocialUser` `Debug`.
- **ORM & Services Hardening**: Moved soft-delete filters into `global_scopes` (preventing `OR`-precedence bypass), enforced `#[soft_delete]` in `preload_many_to_many`, made `DatabaseDriver::pull` atomic, fixed MySQL `ESCAPE '!'` in `flush_prefix`, added Lua owner-token verification in `RedisScheduleLockDriver::release`, added 64 MiB cap + SHA-256 + atomic `get_or_acquire` in `IdempotencyStore`, fixed `etag_middleware` >8 MiB streaming passthrough & error propagation, and upgraded `rust-s3` to `0.37.2` (`rustls 0.23.48`, `quick-xml 0.38.4`).
- **Middleware & Rate Limiter**: Fixed `App::boot()` middleware ordering for custom body limits and CORS origins; optimized `MemoryLimiter` eviction above 5k keys (~30x faster) without cross-tier history wipes.

### Added
- **`api-slim` Feature Preset & Opt-In `http-client`**: Apps that do not perform outbound HTTP requests can now skip `reqwest` + TLS (~60 crates).
- **DX & Safety Primitives**: Added `define_module!`, compile-time URL builder `define_routes!`, compile-time policy extractor `Authorized<P>` + `define_policy!`, durable resumable `WorkflowRunner` (`step()` / `wait_for_signal()`), provider-agnostic `WebhookVerifier::verify_sha512_parts`, and concise `RowExt` accessors (`row.s`, `row.i`, `row.f`, `row.b`, `row.f64_or`).

### Removed
- Removed hardcoded vendor-specific `WebhookVerifier::verify_midtrans` in favor of generic constant-time `WebhookVerifier::verify_sha512_parts`.

### Changed
- **Faster Builds & Slimmer Codebase**: Configured `mold` linker on Linux, `debug = 0` for `dev`/`test`, `opt-level = "z"` for `release`, removed `syathir-cli` from `default-members`, deduplicated shared SSRF/auth/ORM helpers, and stripped comments across all crates (~5,000+ lines removed).

## [2.3.0] - 2026-12-07

### Added
- **8-Crate Acyclic Workspace Consolidation**: Consolidated 24 micro-crates into 8 cohesive crates (`syathir-core`, `syathir-macros`, `syathir-orm`, `syathir-http`, `syathir-auth`, `syathir-services`, `syathir-cli`, `syathir`) with zero circular dependencies and one-word feature presets (`minimal`, `api-full`, `fullstack`, `full`).
- **Native Pure `sqlx 0.8` ORM (`syathir-orm`)**: `#[derive(Record)]`, `#[derive(FromRow)]`, `ModelQuery`, `QueryBuilder`, `fields!{}` macro, Postgres binary auto-decode (`UUID`, exact base-10000 `NUMERIC`, timestamps, JSONB), `preload_has_many` / `preload_belongs_to` / `preload_many_to_many`, `where_json_*`, CTEs (`with_cte`, `with_recursive_cte`), `union`/`union_all`, optimistic locking (`#[version]`), `.page()`, `.latest()`, `.oldest()`, `.when()`, `.chunk()`, `.pluck()`, `.value()`.
- **Production Drivers & Channels (`syathir-services`)**:
  - `HttpMailer` supporting Resend, Postmark, Mailgun, and custom HTTP mail APIs.
  - `TelegramChannel` and `WhatsAppChannel` (WABA) for notifications.
  - `RedisFeatureDriver` for multi-node feature flags.
- **Business Export & Real-Time Channel Protocol (`syathir-http`)**:
  - Zero-dependency `XlsxBuilder` (OpenXML `.xlsx` with formula-injection neutralization) and `PrintDocument` (`A4`/`A5`/`Thermal80mm`/`Thermal58mm`) under `export/`.
  - Multi-node Redis Pub/Sub `BroadcastHub::spawn_redis_subscriber` (with `ClusterEnvelope` anti-self-echo) and native WebSocket channel protocol (`RealtimeSession`, `serve_realtime_ws_stream`) under `realtime/`.
- **Localization & Native Ergonomics (`syathir-core`, `syathir-cli`, `syathir`)**:
  - `format_int`, `format_number`, `format_currency` and parameter interpolation (`:param`/`{param}`) in `i18n`.
  - Syathir-native type aliases (`RequestGuard`, `TableBuilder`, `MailTemplate`, `MailDraft`, `Recipient`, `Authorizer`, `AccessPolicy`).
  - Space-separated native CLI subcommand groups (`gen`, `db`, `queue`, `env`, `cache`, `storage`, `search`) and upgraded `syathir dev` (`--with-worker` + auto-Vite monorepo support).
  - 100% offline `syathir docs` server with zero external CDN dependencies.

### Changed
- **Lighter Builds & Dependencies**:
  - Extracted `syathir-cli` into a shared library (`src/lib.rs`) so `syathir` and `cargo-syathir` compile and test once instead of twice; flattened legacy CLI subcommands so `cargo test --workspace` passes on the default 2 MiB stack.
  - Trimmed `tokio` from `full` to explicit production features; removed unused `anyhow` and test-only `tempfile`/`tower` from production `[dependencies]`; feature-gated `reqwest` (`client`) and `aes-gcm`/`tempfile` (`storage`/`queue`).
  - Consolidated overlapping HTTP modules into `limiter/bucket.rs`, `telemetry/prometheus.rs`, `inertia/view.rs`, `module/mod.rs`, `i18n.rs`, `realtime/`, and `export/`, and moved inline Inspector/OpenAPI HTML into `assets/*.html` via `include_str!`.

### Fixed
- Hardened CORS production defaults (fail-closed + wildcard/credentials guard), replaced blocking `std::fs` calls in async handlers with `tokio::fs`, made `EncryptedDisk::size()` O(1) RAM, bounded scheduler cron cache, switched `env_crypto` nonces to `getrandom::fill`, quoted reserved SQL identifiers, and unified RFC 9457 Problem URIs under `PROBLEM_BASE_URI`.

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
