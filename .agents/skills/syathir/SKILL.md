---
name: syathir
description: >-
  Complete reference and engineering runbook for the Syathir v3.2.0 modular-monolith
  Rust web framework (Axum + Tokio + SQLx + Redis + Inertia). Activate whenever
  building, debugging, refactoring, auditing, or generating code in a Syathir project
  or inside the Syathir framework workspace itself.
---

# Syathir Framework v3.2.0 — Complete Agent Skill

Use this skill whenever working with **Syathir** (either in an application built on Syathir or inside the Syathir framework workspace).

## How to Inspect the Entire Framework On-Demand

Do **not** guess Syathir APIs, traits, macros, env vars, or SQL schemas. Always inspect the exact source or documentation:

1. **Start with the Complete Crate & API Map + Full Symbol Inventory**:
   - Read [references/framework-map.md](./references/framework-map.md) for the high-level index of all **9 workspace crates**, **10 embedded docs**, **Cargo feature flags**, **CLI commands**, **v3.2.0 APIs**, and core **environment variables**.
   - Read [references/complete-inventory.md](./references/complete-inventory.md) for the **100% exhaustive auto-generated index** of all **446 `.rs` files** across all 9 crates, their public structs/traits/functions, all **proc/declarative macros**, and all **316 environment variables** (nothing is missed or guessed).
2. **Read Official Framework Docs** (all 10 guides in `docs/`, or run `syathir docs` in any app):
   - `GETTING_STARTED.md` — Bootstrapping, `App::boot()`, layered config, dev loop
   - `ARCHITECTURE.md` — Modular Monolith boundaries, `Module` trait, `Contract<T>`, `syathir check`
   - `CONVENTIONS.md` — Folder layout, naming, `#![forbid(unsafe_code)]`, error & clippy rules
   - `HTTP_AND_INERTIA.md` — Routing, `App::route_layer`, Inertia (Vue 3/Svelte 5/React), Views, SSE/WS, OpenAPI, PDF/XLSX/Barcode, Hyper Slowloris config, `ops_dashboard_router`, opt-in `graphql` (`async-graphql`) & `grpc` (`tonic`)
   - `DATABASE.md` — `Db`, `QueryBuilder` (typed `where_col_*`/`order_col_*`), `#[derive(Record)]` (`COL_*`, `C_*`, `COLUMNS`, `verify_schema`), `Pivot`, `EagerSchema`, `ScopedDb`, PostgreSQL RLS, `Migrator`, `SqlSeeder`, `FixtureLoader`, `ClickHouse`
   - `AUTH_AND_RBAC.md` — `Auth`, `User`, `TokenStore`, `RefreshTokenStore`, `SessionRegistry` (Redis Cluster `{tag}`-safe), RBAC/ABAC (`DatabaseRbacStore`, `RbacSeeder`, `Gate`), Passkey/WebAuthn, TOTP, OAuth/OIDC, CSRF
   - `SERVICES.md` — `Cache` (`TaggedCache`, `SingleFlight`, `Lock`), `Limiter`, `Queue` + `WorkerSupervisor`, `DatabaseOutbox`, `EventBus`, `Schedule`, `Workflow`/Saga, `ServiceCircuitBreaker`, `DistributedLock`, `StateMachine` & `ApprovalChain`, `RetentionRunner`, `EntitlementManager` & `PaymentWebhookVerifier`, `Storage` (`LocalDisk`, `S3Driver`, `EncryptedDisk`), `Mail`, `Notifier`, `Search`, `FeatureFlags`, `AuditFileSink`, `MetricsRegistry`, `OtlpExporterHandle`
   - `MIGRATION_GUIDE.md` — One-module incremental adoption (`Module`, `ScopedDb`, `DistributedLock::with_lease`, `DatabaseOutbox::record_in_tx`, `ApprovalChain`, `syathir check`, `syathir split module --grpc`)
   - Runnable reference app: `examples/inventory_app` (`cargo test -p inventory_app`, `syathir schema check`, `syathir check --path examples/inventory_app`, `syathir split module inventory --grpc`)
   - `CLI_AND_CODEGEN.md` — `syathir` CLI subcommands, generators, `syathir doctor`, `syathir check`, `syathir backup`, `syathir split`
   - `SCHEMA_SPEC.md` — `schema.syathir` DSL specification & codegen
   - `TESTING.md` — `TestClient`, `refresh_database`, adversarial/fuzz/chaos & live E2E patterns
3. **Read Exact Rust Source**:
   All 9 crates live under `crates/` in the framework workspace:
   - `syathir` (facade, `boot/`, `prelude.rs`, `benches/hot_paths.rs`)
   - `syathir-core` (`AppConfig`, `AppState`, `BackgroundTasks`, `IsolationScopes`, `SyathirError`, `proxy`, `upload`, `env`)
   - `syathir-redis` (`SharedRedisConn`, retry/reconnect)
   - `syathir-http` (`App`, `server.rs` Hyper Slowloris, `routing`, `module`, `limiter`, `idempotency`, `ops_ui`, opt-in `graphql` & `grpc`, `realtime/{ws,sse,broadcast,presence}`, `telemetry`, `inertia`, `view`, `export/pdf`, `import/{csv,xlsx}`, `barcode`, `sign/webhook`, `http_signatures`, `client`)
   - `syathir-orm` (`Db`, `ReplicatedDb`, `QueryBuilder`, `Record` + `verify_schema`, `Pivot`, `eager`, `cursor`, `migrate`, `seeder`, `profiler`, `audit`, `clickhouse`)
   - `syathir-auth` (`Auth`, `hasher`, `token`, `rbac`, `gate`, `enterprise`, `oauth`, `passkey`, `totp`, `throttle`, `routes`)
   - `syathir-services` (`cache`, `queue`, `event`, `schedule`, `workflow`, `circuit_breaker`, `lock`, `state_machine`, `retention`, `entitlement`, `storage`, `mail`, `notify`, `search`, `feature`, `alerts`, `audit_sink`)
   - `syathir-macros` (`#[derive(Record)]`, `#[derive(FromRow)]`, `#[derive(ApiResource)]`, OpenAPI macros)
   - `syathir-cli` (`syathir` binary, `check`, `schema`, `scaffold`, `backup`, `doctor`, `docs_server`)

## Mandatory Engineering Invariants

1. **Modular Monolith Boundaries**: Place domain code under `src/modules/<domain>/`. Never import another module's internal `models`/`repositories`/`services` directly — communicate via `contracts.rs`, `Contract<T>`, or `EventBus`/`DatabaseOutbox`. Verify with `syathir check`.
2. **Zero Unsafe & Strict Lints**: Preserve `#![forbid(unsafe_code)]`, `cargo fmt --all -- --check`, and zero warnings under `cargo clippy --workspace --all-features -- -D warnings`.
3. **Async Safety**: Never call blocking `hash_password`/`verify_password`, `parse_xlsx`, or `PdfDocument::render` on Tokio request workers — use `hash_password_async`, `verify_password_async`, `parse_xlsx_async`, `PdfDocument::render_async` / `into_response_async`, and `UploadedFile::validate_max_size_async`.
4. **Multi-Tenant Safety**: Propagate `IsolationScopes` and use `ScopedDb` / `#[scope(tenant)]` + PostgreSQL RLS. Use `Record::COL_*` / `Record::C_*` / `Record::COLUMNS` instead of raw column string literals where possible, and `escape_like_prefix()` for prefix `LIKE` queries.
5. **Graceful Shutdown & Observability**: Mount `metrics_middleware` via `App::route_layer` (so `MatchedPath` is populated), mount `AuditFileSink` via `AppAuditExt::with_audit_sink`, and spawn background work via `state.spawn_background(...)` so `App::serve()` drains everything cleanly on `SIGTERM`.
6. **Security Defaults**: CSRF uses RFC 6648 header `csrf-token` and cookie `_syathir_csrf`. Keep `DB_AUTO_ENSURE_TABLES=false` in production (`syathir db init-system && syathir db migrate`). Never disable DNS-pinning SSRF checks on outbound HTTP/webhooks/OIDC.

## 18-Point Production Audit Checklist (Mandatory for Agents & Contributors)

Whenever auditing, reviewing, or building features on Syathir, verify **all 18 classes**:

1. **Race Condition, TOCTOU & Deadlock**: Prevent check-then-act races, ABA/stale-owner resurrection, lost updates, and lock-order inversion using monotonic fencing tokens (`DistributedLock::acquire` / `fencing_token()`, `DatabaseQueue::ack_fenced`), `FOR UPDATE SKIP LOCKED`, optimistic `#[version]`, atomic Redis Lua scripts, and consistent lock ordering.
2. **Big-O Complexity (Time, Space, Query Plan & Lock Contention)**:
   - *Time*: Keep hot paths `O(1)` / `O(log N)`; eliminate `O(N²)` nested loops / `Vec::contains`-in-loop / per-request `O(N)` `retain()` storms, and guard against `O(2^N)` ReDoS / exponential parser backtracking.
   - *Space*: Avoid `O(N)` full-buffer/collection clones per request, repeated string concatenation in loops, or buffering entire streams into RAM — use bounded streaming (`O(1)` memory).
   - *DB Query Plan*: Prevent `O(N)` `Seq Scan` (index all `@scope(...)`, FK, and hot filter columns) and prefer `O(log N)` cursor/keyset pagination over `O(N)` deep `OFFSET` pagination.
   - *Concurrency*: Shard hot maps, keep `Mutex`/`RwLock` critical sections `O(1)`, and never hold locks across `.await`.
3. **OOM & Unbounded Memory / FD / Task Leaks**: Bound every in-memory map/cache/queue (`max_entries`, `max_bytes`), throttle + force-prune expired entries safely at capacity, compact tombstones, cap HTTP request/response bodies, ZIP/XLSX/PDF/image dimensions, and file descriptors, and spawn background tasks exclusively via `state.spawn_background(...)` (`TaskTracker`) with semaphore concurrency caps.
4. **Panic, Integer/Time Overflow & UTF-8 Slice Safety**: Zero `.unwrap()`/`.expect()`/`panic!()` on untrusted or external input; use `checked_*`/`saturating_*`/`clamp` on integer arithmetic, `Instant::checked_add` (never raw `Instant + Duration`), and char-boundary-safe UTF-8 slicing (`char_indices` / `c.len_utf8()`, never raw byte `+ 1` on UTF-8 strings).
5. **Security (Auth, Tenant/RLS, SQLi, SSRF, Crypto, Upload, Fail-Closed Defaults, Command/Arg Injection)**: Enforce fail-closed `IsolationScopes` + `ScopedDb` + PostgreSQL `ENABLE/FORCE ROW LEVEL SECURITY`, parameterized SQL + `validate_sql_ident` + `escape_like_prefix`, DNS-pinning + literal-IP cloud metadata (`169.254.0.0/16`, `fe80::/10`, `fd00:ec2::254`) SSRF checks on all outbound HTTP/sidecar/S3/webhooks/OIDC, Argon2id-only hashing (no implicit dev plaintext fallback), OAuth anti-implicit-email-takeover, 32-byte minimum secret floor with ephemeral CSPRNG dev fallbacks, constant-time SHA-256 secret comparison (with `.trim()`), `Zeroizing` + strict AAD encryption, magic-byte + symlink-safe + base-dir confined uploads (`with_upload_dir`, `write_to_within`), RFC 6648 CSRF, fail-closed/fallback rate limiter `FailurePolicy`, CORS without arbitrary origin reflection + credentials, relative same-origin `Inertia::redirect()`, baseline CSP + HTTPS-gated HSTS + `nosniff` on all status codes, and `--` arg separators / URL validation on subprocess invocations (`git`, `pg_dump`, `sqlite3`).
6. **N+1 SQL / Redis / HTTP Fan-Out**: Eliminate per-item queries/calls inside loops; batch SQL (`IN (...)`, multi-row `INSERT`, `EagerSchema` preloading), pipeline Redis (`redis::pipe()` with Cluster-safe `{tag}` hash-tags), and bound parallel outbound HTTP fan-outs (`JoinSet` / `join_all` + semaphore).
7. **Tokio Async-Blocking & Pool Starvation**: Never run CPU-heavy work or synchronous disk/crypto/compression IO on Tokio worker threads — offload via `spawn_blocking` (`hash_password_async`, `parse_xlsx_async`, `PdfDocument::render_async`, `EncryptedDisk >= 64 KiB`); configure DB `lock_timeout`, `statement_timeout`, and bounded connection pools to prevent pool starvation.
8. **Silent Logic Bugs, Lexer/Parser Edge Cases & Cross-Engine SQL Mismatch**: Account for Postgres (`$1`, `TIMESTAMPTZ`, `UUID`, `::uuid`/`::text`/`::bigint` RLS casts, `ON CONFLICT`), MySQL (`?`, `ON DUPLICATE KEY`, `ESCAPE '\\'`), and SQLite (`YYYY-MM-DD HH:MM:SS` space-formatted timestamps, no native RLS) differences; verify schema drift via `Record::verify_schema(&db)`; trim whitespace before dedup/quorum/token checks; handle generic commas, char literals, and empty/zero-amount edge cases.
9. **Cancel-Safety & Drop-Safety in Async Rust**: Dropping any `Future` mid-`.await` (timeout, client disconnect, `tokio::select!`) must never leak half-open circuit-breaker probes, dangling distributed/schedule/workflow locks, or uncommitted transactions — use RAII drop guards (`LockGuard`, `FlightGuard`, `RunLockCleaner`) and drop mutex guards before `.await`.
10. **Idempotency, Retry Storm & Thundering Herd**: Make mutations & DDL idempotent (`IdempotencyStore`, `DatabaseOutbox`, `DROP POLICY IF EXISTS` before `CREATE POLICY`), protect downstream calls with `ServiceCircuitBreaker` + bounded exponential backoff with jitter, and coalesce hot cache misses with `SingleFlight`.
11. **Graceful Shutdown, Zero-Downtime Rolling Deploy & Schema Compatibility**: Use expand-contract migrations, wrap multi-statement PostgreSQL RLS DDL (`ENABLE/FORCE RLS` + `DROP/CREATE POLICY`) in a single transaction to prevent transient fail-closed lockout windows, keep `listener.accept()` alive during `HTTP_PRE_DRAIN_DELAY_MS` while `/ready` returns `503`, and drain in-flight HTTP + `BackgroundTasks` + `OtlpExporterHandle` + `AuditFileSink`.
12. **Clock Skew, Timezone & Monotonic Time**: Use monotonic `Instant` (with clamped `checked_add`) for all local TTLs/rate limiters/locks, authoritative DB/Redis server clocks (`NOW()`/`TIME`) for distributed leases, and UTC consistently for persisted timestamps.
13. **Observability Hygiene & High-Cardinality Explosion**: Redact secrets, tokens, credentials in URLs, and PII from logs, `Debug` impls, and HTTP 500 responses; mount `metrics_middleware` via `App::route_layer` (`MatchedPath`), and forbid unbounded values (`user_id`, raw URL, client IP, tenant ID) in Prometheus metric labels.
14. **Supply-Chain, Reproducible Builds & Feature-Matrix Compilation**: Pin `Cargo.lock` (`--locked`), audit advisories & licenses (`syathir doctor` / `cargo audit` / `bun audit` / `deny.toml`), forbid `unsafe_code`, keep zero hardcoded third-party templates or personal/local paths (scaffold & split default to immutable GitHub `tag = "vX.Y.Z"`), avoid feature-gated `#[allow(dead_code)]` in favor of strict `#[cfg(...)]`, and verify lean (`--no-default-features --features postgres`), default, opt-in (`graphql,grpc`), and `--all-features` builds pass `clippy -D warnings` + `rustdoc -D warnings`.
15. **Architecture, Circular Dependencies & Feature Overlap (Anti Tumpang Tindih)**: Maintain a single canonical path per concern with zero competing duplicates and **zero circular dependencies** (both across workspace crates and across `src/modules/<domain>/` bounded contexts verified via `syathir check` / `detect_module_cycles`) — single `db/migrations/` + `db/seeders/` (Rust Blueprint `.rs` migrations + Laravel-style Rust Seeders `database_seeder.rs`/`mod.rs`, with `.sql` opt-in), canonical `contracts.rs` module boundary surface, shared ops auth/headers across `ops.rs`/`ops_ui.rs`, canonical `DistributedLock` facade across lock adapters, no duplicate root frontend configs when pulling external templates (`vexa-vue`/`vexa-svelte`), and zero stale version/API drift in docs.
16. **Frontend Security, CSP & Timer/Listener Hygiene**: Never inject runtime inline `<style>` tags (import external CSS compiled by Vite so strict `style-src 'self'` CSP works); use `rel="noopener noreferrer"` on all `target="_blank"` links; verify `response.ok` + `catch` on `fetch` mutations (e.g., `/auth/logout`, `/auth/login`); and clean up every `setInterval`, `setTimeout`, `requestAnimationFrame`, and window event listener on component unmount (`onUnmounted` / `onDestroy` / `useEffect`).
17. **Accessibility & Responsive Viewport Invariants**: Set `inert` + `aria-hidden` on visually hidden/off-state layers so keyboard `Tab` cannot focus invisible controls; provide visible `focus-visible:ring-*` indicators on all interactive controls; prevent Space-key page scrolling on custom keyboard triggers; use `min-h-dvh` / `overflow-x-hidden` + `max-h-[90dvh]` scrollable flex modals + `overflow-x-auto` tables with `whitespace-nowrap` headers so mobile (`375px`) and desktop (`1280×720+`) never suffer unintended scrollbars or clipping.
18. **End-to-End Scaffold, CLI Parity & Codegen Parity**: Keep `syathir new`, `--vexa-ui`, `syathir add seeder|migration|module`, and `syathir schema generate` (Vue 3, Svelte 5, React 19) locked to one modern toolchain (Tailwind CSS v4 `@tailwindcss/vite`, Inertia v3, Vite 8, ESLint 10, TypeScript 6, Knip 6) with zero errors/warnings across `vite build`, `typecheck`, `eslint`, `knip`, `syathir check`, and `cargo clippy --all-targets -- -D warnings`; keep CLI binary vs project framework version checks `--path`-aware and support Kiri/Docker/Podman detection in `syathir doctor`.

### Mandatory Post-Feature Review Rule (Never Skip for Newly Added Code)

A prior codebase audit **never** covers newly written modules. Whenever adding new files, features, or refactors:
1. Run an **independent line-by-line review** (separate auditor pass / sub-agent) on every newly added or rewritten file against all 18 classes above before committing or claiming completion.
2. Explicitly test **cross-engine & boundary edge cases** — not just the happy path: PostgreSQL native `UUID` & `TIMESTAMPTZ` vs SQLite/MySQL `YYYY-MM-DD HH:MM:SS`, `HTTP_PRE_DRAIN_DELAY_MS > 0` accept-loop behavior, whitespace-padded tokens/IDs (`trim()` before dedup/compare), zero-amount/empty-input map exhaustion, and `--all-targets --all-features` + `--no-default-features` compilation.

## Known Framework Boundaries (What Is NOT Built-In — Plan Explicitly)

Do not pretend Syathir ships everything out-of-the-box. When an application requires any of the following, plan and integrate external infrastructure or app-level adapters explicitly:
- **Native TLS & HTTP/2 on `App::serve()`**: `App::serve()` runs hardened Hyper HTTP/1.1 (+ WebSocket upgrades). Terminate TLS & HTTP/2/3 at a reverse proxy (Caddy, Nginx, Cloudflare, ALB) in front of Syathir, or use `--features grpc` (`tonic`) for HTTP/2 gRPC.
- **High-Throughput Event Streaming Brokers**: Built-in queues/events target Postgres/MySQL/SQLite and Redis. For multi-million msg/sec streaming, add an app-level Kafka / NATS JetStream / Pulsar client.
- **Live DB Compile-Time SQL Macro**: `#[derive(Record)]` provides compile-time `COL_*`/`C_*`/`COLUMNS` + typed `QueryBuilder::where_col_*` + runtime `Record::verify_schema(&db)`, not offline `sqlx::query!` live-DB macro checking.
- **Vendor-Specific Payment & Local Integrations**: Syathir provides `PaymentWebhookVerifier` + `PaymentEvent` traits, not bundled Midtrans/Xendit/Stripe SDKs — implement thin provider adapters in your billing module.
- **Multi-Region / Ultra-Scale Data Architecture**: Horizontal scaling beyond a single DB node still requires standard infrastructure (PgBouncer, DB sharding, Redis Cluster, CDN, K8s autoscaling).

## Exact API & DX Signatures (Never Guess)

- **Always CLI-First & Schema-First (Never Hand-Write Boilerplate or Raw SQL Migrations)**:
  - Scaffold new apps with `syathir new <name>` across **4 clean, non-overlapping modes**:
    1. **Inertia lightweight (default, offline-ready)**: `--frontend vue|svelte|react` (`features = ["inertia"]`, single canonical `web/pages/`).
    2. **Inertia + Vexa UI (`--vexa-ui`)**: `--frontend vue --vexa-ui` or `--frontend svelte --vexa-ui` (selectively pulls Vexa `styles/`, 65 `V*` components, `Icon`, `utils/`, plus Svelte rune `stores/` & Inertia `paths.ts` shim, and Tailwind CSS v4 `@tailwindcss/vite` — removes starter `VDataTable`/`VModal`/`Modal`/`DataTable` duplicates, preserves Inertia `web/composables/useAbility.js`, zero SPA router/SvelteKit routes, zero hardcoded Vexa files).
    3. **Monorepo API + Vexa SPA (`web/`)**: `--frontend vexa-vue|vexa-svelte` (pure API Rust backend without `inertia`, full Vexa `starter` cloned into `web/` with `web/.git` stripped; `syathir add module` never emits stray `@inertiajs/*` files into `web/pages/`).
    4. **Headless API (`--api`)**: pure Rust API without `web/` (for external SPA/mobile repos using Axios, `fetch`, or `vexaClient` — configure `withCredentials: true`, `xsrfCookieName: '_syathir_csrf'`, `xsrfHeaderName: 'csrf-token'`, and `CORS_ALLOWED_ORIGINS`).
  - **Migrations & Seeders**: `syathir schema generate [--inertia] [--modular]` and `syathir add migration <name>` default to Laravel-style Rust Blueprint migrations (`db/migrations/YYYY_MM_DD_HHMMSS_*.rs` + `db/migrations/mod.rs` with `migrator()` & `all()`, auto-mounted in `src/lib.rs`, UTC timestamps, auto-deduped, `.default_str("")` on sensitive `NOT NULL` fields); pass `--sql` (or `--dialect`) only when raw `.sql` is explicitly needed. Seeders default to Laravel-style Rust Seeders (`db/seeders/database_seeder.rs` + `db/seeders/mod.rs`, auto-mounted in `src/lib.rs`; add sub-seeders with `syathir add seeder <Name>`). Both `.sql` and Blueprint `.rs` migrations are audited by `syathir check`.
  - For zero-raw-SQL cross-engine migrations in Rust, use `Schema::create("table", |t| { t.id(); t.big_integer("tenant_id").index(); t.string_len("sku", 64); }).run(db).await` with `Migration` + `RustMigrator::new().add(...).up(&db).await` (works across Postgres, SQLite, and MySQL).
  - For SQL migration tests, use `syathir::testing::refresh_database("db/migrations").await?` (or `Migrator::new(dir).up(&db).await`).
- **Booting `App`**: `App::new()` and `App::with_config(cfg)` are **synchronous**; `syathir::boot().await?` and `App::boot().await?` are **async**. Resolve registered services via `app.require::<Db>()` / `app.resolve::<T>()` (not `app.state().db()`).
- **HTTP Handler Return Types**: `syathir::prelude::Result<T>` shadows `std::result::Result<T, E>`. Use:
  - `ApiResult<T>` for `ok(data)` (`200 OK`)
  - `CreatedResult<T>` for `created(data)` (`201 Created`)
  - `HttpResult<T>` for `no_content()` / custom `IntoResponse`
- **Errors**: `SyathirError::Forbidden` is a **unit variant** (no payload). For custom HTTP 403 messages in handlers, use `forbidden("...")` or `ApiError::forbidden_with("...")`.
- **Validation & `syathir check` Rules**:
  - Use `#[derive(Validate)]` + `ValidatedJson<T>` / `FormReq<T>` (raw `Json<T>` fails `syathir check` unless annotated `// syathir:allow-raw-json`). Apps using `#[derive(Validate)]` need `validator = { version = "0.21", features = ["derive"] }` in `Cargo.toml` (auto-added by `syathir new`).
  - Keep `mod models;` private inside `src/modules/<domain>/mod.rs`; expose cross-module contracts only through `pub mod contracts;`.
  - Include a valid `schema.syathir` at the app root (`scope tenant` declared at top, `@primary` on every model).
- **Common Field & Constructor Names**:
  - `Page<T>.items` & `KeysetPage<T>.items` (not `.data`); `QueryBuilder::get_as::<Model>()` for `Serialize`-able structs (`rows()` returns `Vec<QueryResult>`).
  - `DatabaseOutbox::from_db(&db)` (not `::new`), `RetentionRunner::new(db.conn.clone()).add_rule(...)` returning `Vec<RetentionReport>` with `.deleted_rows`.
  - `TestClient::new(router).with_header("k", "v").post_json("/path", &body).await` (headers go on `TestClient`, not on the returned future).
  - Top-level enterprise re-exports: `use syathir::{DistributedLock, ApprovalChain, ApprovalStep, ApprovalDecision, ApprovalStatus, ServiceCircuitBreaker, StateMachine, RetentionRunner, EntitlementManager, Plan};`.
  - `syathir split module <name> --grpc` parses `src/modules/<name>/contracts.rs` via `syn` AST and automatically skips injected infra params (`Db`, `Tx`, `ScopedDb`, `DistributedLock`, `DatabaseOutbox`, `Cache`, `Queue`, `EventBus`, etc.) when generating `proto/<name>.proto`.

## Verification Checklist

When modifying a Syathir app or the framework itself:
```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-features -- -D warnings
cargo test --workspace --lib
# Inside framework repo, also verify benchmarks & release soak when touching core infra:
cargo bench -p syathir --features "full,testing" --bench hot_paths
```
