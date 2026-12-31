# Syathir v3.2.0 — Complete Framework & Crate Map

Workspace layout: 9 crates, 403 production `.rs` files, `#![forbid(unsafe_code)]`, Rust `1.94+`.

---

## 1. Workspace Crates & Entry Points

| Crate | Path | Core Responsibilities |
|---|---|---|
| `syathir` | `crates/syathir/` | Facade crate, `App::boot()` / `boot_with_options()`, `App*Ext` traits (`boot/ext.rs`), `prelude` & `prelude::minimal`, `benches/hot_paths.rs` |
| `syathir-core` | `crates/syathir-core/` | `AppConfig::load_layered`, `AppState`, `BackgroundTasks` (`TaskTracker` + `CancellationToken`), `ServiceContainer`, `IsolationScopes`, `SyathirError`, `proxy` (SSRF safe DNS/IP), `upload/images` (PNG/JPEG validation), `W3cTraceContext`/`W3cBaggage`, `UuidV7` |
| `syathir-redis` | `crates/syathir-redis/` | `SharedRedisConn` multiplexed auto-reconnect + retry helper |
| `syathir-http` | `crates/syathir-http/` | `App` builder (`layer`, `route_layer`, `with_compression`, `with_body_limit`, `with_openapi_spec`, `serve`), Hyper HTTP/1 Slowloris server (`app/server.rs`), `Module` trait, `ConnectionDrainState`, `HealthCheckRegistry`, `Limiter` (64-shard `MemoryLimiter` + `RedisLimiter`), `IdempotencyStore`, `ops_dashboard_router` (`ops_ui`), opt-in `graphql` (`async-graphql`, fail-closed depth/complexity/introspection) & `grpc` (`tonic`, HTTP/2 keepalive + `BackgroundTasks` drain), `WebSocketHub` (`O(k)` reverse-index), `BroadcastHub`, `SseReplayBuffer`, `PresenceTracker`, `MetricsRegistry` + `OtlpExporter` + `Inspector`, `Inertia` + `ViewEngine`, `PdfDocument`, `parse_xlsx`/`parse_xlsx_async`, `parse_csv`, `barcode`, `webhook` signing, RFC 9421 `http_signatures`, `HttpClient` (DNS-pinning SSRF) |
| `syathir-orm` | `crates/syathir-orm/` | `Db`, `ReplicatedDb`, `Tx`, `TxOptions` (`lock_timeout`), `ScopedDb`/`ScopedTx`, `QueryBuilder` (typed `where_col_*`/`order_col_*`), `Record` trait (`COLUMNS` + `verify_schema(&db)`), `Pivot` (batched `attach`/`detach`/`sync`/`toggle`), `EagerSchema`, `cursor` (`escape_like_prefix`), `Migrator`, `SqlSeeder`, `FixtureLoader` (chunked multi-row), `Factory`, `QueryProfiler` (`VecDeque`), `audit` logs, `ClickHouseClient` |
| `syathir-auth` | `crates/syathir-auth/` | `Auth`, `auth_router`, `User`, `Argon2Hasher` (`hash_password_async`/`verify_password_async` with semaphore), `TokenStore` (`Memory`/`Database`/`Redis`), `RefreshTokenStore` (family rotation + replay session revocation), `SessionRegistry` (multi-device, Redis Cluster `{tag}`-safe), `PurposeTokenStore`, `DatabaseRbacStore` (multi-scope batched), `RbacSeeder`, `Gate` (`Arc<[BeforeHook]>`), `AbacRule`, `OAuth` + `OAuthStateStore`, `Passkey` (WebAuthn), `Totp`, `LoginThrottler` (Redis Cluster `{tag}`-safe) |
| `syathir-services` | `crates/syathir-services/` | `Cache` + `TaggedCache` (`get_many`/`set_many`) + `SingleFlight` + `Lock` (`MemoryDriver` min-heap, `DatabaseDriver`, `RedisDriver`), `DatabaseLimiter`, `Queue` (`MemoryQueue`, `DatabaseQueue`, `RedisQueue`) + `Worker` + `WorkerSupervisor`, `EventBus` + `DatabaseOutbox` (batched claim + heartbeat lease-loss abort), `Schedule` + `DatabaseScheduleLockDriver` (DB server clock) + pure-Rust `cron_expr`, `Workflow`/Saga, `ServiceCircuitBreaker` & `CircuitBreakerRegistry`, generic `DistributedLock` (`with_lease` + lease-loss abort), `StateMachine` & `ApprovalChain`, `RetentionRunner` (chunked prune + S3 NDJSON archival), `EntitlementManager` & `PaymentWebhookVerifier`, `Storage` (`LocalDisk`, `MemoryDisk`, `S3Driver`, `EncryptedDisk` SYENC2), `Mail`, `Notifier` (concurrent `join_all`), `Search` (`MemoryEngine`, `Database`, `Meilisearch`, `OpenSearch`, `Elasticsearch`), `FeatureFlags`, `AuditFileSink`, `alerts` (`dispatch_alerts`) |
| `syathir-macros` | `crates/syathir-macros/` | `#[derive(Record)]` (generates `COL_*`, `C_*`, `COLUMNS`, `FromRow`, `Record`, `eager_schema()`), `#[derive(FromRow)]`, `#[derive(ApiResource)]`, OpenAPI schema derive |
| `syathir-cli` | `crates/syathir-cli/` | `syathir` CLI: `new`, `dev`, `check` (AST boundary + SQL ownership), `db` (`init-system`/`setup`/`migrate`/`rollback`/`seed`), `auth create-admin`, `add`, `schema` (`generate`/`admin`/`diff`/`drift`), `split module`, `backup`, `doctor`, `docs` |

---

## 2. Cargo Feature Flags (`crates/syathir/Cargo.toml`)

- **`default`**: `postgres`, `auth`, `services`, `documents`, `http-client`, `validation`, `telemetry`, `macros`
- **`full`**: enables `default` + `sqlite`, `clickhouse`, `inertia`, `ssr`, `oauth`, `passkey`, `otlp`, `redis`, `s3`, `smtp`, `meilisearch`, `opensearch`, `elasticsearch`, `testing`
- **Standalone optional features**: `view` (decoupled from `inertia`), `graphql` (`async-graphql 7`), `grpc` (`tonic 0.13`), `mysql`, `sqlite`, `redis`, `s3`, `smtp`, `oauth`, `passkey`, `otlp`, `inertia`, `ssr`

---

## 3. Key v3.2.0 Environment Variables

| Env Var | Default | Purpose |
|---|---|---|
| `HTTP_HEADER_READ_TIMEOUT_SECS` | `10` | Hyper HTTP/1 header read timeout (Slowloris defense) |
| `HTTP_REQUEST_TIMEOUT_SECS` | `60` | End-to-end request handler timeout (`408`) |
| `HTTP_MAX_CONNECTIONS` | `4096` | Active TCP connection semaphore cap (`0` = unlimited) |
| `HTTP_MAX_CONCURRENT_REQUESTS` | `0` | Optional in-flight request load shedding (`503` when exceeded) |
| `HTTP_PRE_DRAIN_DELAY_MS` | `0` | Delay after `/ready` flips `503` before closing listener (set `2000–5000` in K8s) |
| `HTTP_DRAIN_TIMEOUT_SECS` | `15` | Graceful drain timeout for in-flight HTTP & `AppState::tasks` |
| `AUTH_HASH_MAX_CONCURRENCY` | `cpus.clamp(1,8)` | Semaphore cap on concurrent Argon2id `spawn_blocking` tasks |
| `DB_AUTO_ENSURE_TABLES` | `false` in prod | Auto-create internal framework tables on boot |
| `DB_IDLE_TIMEOUT_SECS` / `DB_MAX_LIFETIME_SECS` | `300` / `1800` | Pool timeouts (`0` cleanly disables instead of `Duration::ZERO`) |
| `TRUST_PROXY_HEADERS` | `false` | Trust `X-Forwarded-For` only from `AppConfig.server.trusted_proxies` |
| `WS_REDIS_PREFIX` | `syathir:ws` | Isolated Redis pubsub namespace for `WebSocketHub` |

---

## 4. Essential v3.2.0 Patterns & Helpers

- **Compile-time column constants & schema probe**: `User::COL_EMAIL`, `User::C_EMAIL`, `User::COLUMNS`, `QueryBuilder::where_col_eq(User::C_EMAIL, ...)`, `User::verify_schema(&db)`
- **Enterprise service primitives**: `ServiceCircuitBreaker`, `DistributedLock::with_lease`, `StateMachine`, `ApprovalChain`, `RetentionRunner`, `EntitlementManager`, `ops_dashboard_router`
- **Opt-in transports**: `graphql_router` + `apply_graphql_limits` (`--features graphql`), `GrpcServerConfig` + `serve_grpc_with_tasks` (`--features grpc`)
- **Safe prefix `LIKE`**: `syathir::orm::cursor::escape_like_prefix(term)` with `build_prefix_ids_sql_for_backend`
- **Non-blocking CPU/IO**: `hash_password_async`, `verify_password_async`, `parse_xlsx_async`, `PdfDocument::render_async`, `PdfDocument::into_response_async`, `UploadedFile::validate_max_size_async`
- **Graceful background tasks**: `state.spawn_background(async move { ... })`, `state.shutdown_token()`, `app.with_audit_sink(sink)`
- **Matched-route middleware**: `app.route_layer(...)` (used by `App::with_metrics` so `MatchedPath` is present)
- **CLI docs server**: `syathir docs` serves all 10 embedded `docs/*.md` guides locally.
