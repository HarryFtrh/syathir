> [!NOTE]
> **Penggunaan Pribadi / Personal-Use Project** — Syathir dikembangkan utamanya untuk kebutuhan produksi pribadi/internal penulis dan dibagikan secara terbuka di bawah lisensi **[MIT](../LICENSE)**.

# Syathir Guide — The Happy Path / Panduan Memulai

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### 1. 30-Second Quickstart
Create and run a new Syathir application:
```bash
cargo run -p syathir-cli -- new myapp
cd myapp && cargo run
```
The bootstrapped application provides pre-wired authentication endpoints:
- `POST /auth/login`
- `GET  /auth/me` with header `Authorization: Bearer <token>`
- `POST /auth/logout` with header `Authorization: Bearer <token>`

Calling `with_auth(auth)` automatically mounts `/auth/login`, `/auth/me`, and `/auth/logout`.

Tokens are opaque secure strings. When `DATABASE_URL` is configured, `syathir::boot()` automatically wires persistent database-backed auth (`Auth::from_database_ready` using `DatabaseUserProvider` + `DatabaseTokenStore`) so users and hashed tokens persist across restarts and share across multiple instances. When running locally without `DATABASE_URL` (or with `AUTH_DRIVER=memory`), `boot()` falls back to an ephemeral dev user (`dev@localhost` / `password`) backed by `MemoryTokenStore`. You can also plug in any custom `UserProvider` or `TokenStore` via `Auth::with_store`.

### 2. Adding a Domain Module
Generate a new bounded context using the CLI:
```bash
syathir add module orders
```
This automatically wires `.module(&modules::orders::OrdersModule)` into `src/main.rs`.

Each module implements structured lifecycle hooks (or use `define_module!` for concise stateless modules):
```rust
use syathir::prelude::*;

define_module!(OrdersModule, "orders", "/orders", routes::router());
```

When you need custom `register` / `boot` lifecycle hooks:
```rust
use syathir::module::Module;
use syathir::prelude::*;

pub struct OrdersModule;

impl Module for OrdersModule {
    fn name(&self) -> &'static str { "orders" }
    fn prefix(&self) -> &'static str { "/orders" }
    fn routes(&self) -> Router { routes::router() }

    fn register(&self, app: &mut App) {
        // Register services and dependencies into the DI container before mounting
        let _ = app;
    }

    fn boot(&self, app: &App) {
        // Executed after routes are mounted (e.g., background schedulers, event listeners)
        let _ = app;
    }
}
```

### 3. Framework Feature Mapping

| What You Write | What the Framework Provides |
|---|---|
| `Auth::from_database_ready(db)` or custom `UserProvider` | Persistent DB auth, bearer tokens, `AuthUser` extractor |
| `Auth::with_store(users, tokens)` | Swappable `TokenStore` (SQL database, Redis, or memory) |
| `.with_auth(auth)` | Automatic bearer authentication middleware + routes |
| `.layer(...)` / `.with_request_log()` | Tower middleware integration, structured request logging |
| `.module(&OrdersModule)` | Module lifecycle: `register` → route mount → `boot` |
| `MemoryQueue` + `Job` | In-process asynchronous task queue (`queue.drain`) |
| `enqueue(queue, || Job)` | Scheduled task trigger dispatching onto worker queue |
| `EventBus` | Typed in-process domain event dispatch and listeners |
| `app.services()` / `.provide(T)` | Type-safe dependency injection registry + HTTP extensions |
| `.with_extension(state)` | Shared application state / database connection pool |
| SQL files in `migrations/` | Automated migration runner with rollback support (`syathir db migrate`) |
| `HttpResult<_>` in handlers | Uniform, consistent JSON response envelope and error handling |

### 4. Canonical `src/main.rs` Layout

#### Option A: Full-Stack Convention Boot (Recommended)
Automatically loads `.env`, configures database connection pool, DB/Redis/memory queues, cache, event bus, storage disks, rate limiters, distributed scheduler locks, full-text search (Search), i18n, and readiness/liveness probes (`/healthz`, `/health/live`, `/readyz`, `/health/ready`):
```rust
use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let app = syathir::boot().await?
        .module(&modules::orders::OrdersModule);

    app.serve().await
}
```

#### Option B: Granular Custom Typed Boot
Inspect and customize typed configuration with fail-fast validation before booting:
```rust
use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let mut config = AppConfig::from_env()?;
    config.server.port = 8080;
    config.search.driver = "database".into();

    let app = syathir::boot_with_config(config).await?
        .route("/", get(home));

    app.serve().await
}

async fn home() -> HttpResult<ApiResponse<serde_json::Value>> {
    Ok(ApiResponse::ok(serde_json::json!({ "message": "Welcome to Syathir" })))
}
```

### 5. Task Scheduling & Background Queue
Syathir provides integrated task scheduling evaluating both interval and cron triggers:
```rust
use std::sync::Arc;
use std::time::Duration;
use syathir::prelude::*;
use syathir::queue::MemoryQueue;
use syathir::schedule::{Schedule, Task};

let q = Arc::new(MemoryQueue::new());
let schedule = Schedule::new().task(Task::every(
    "digest_email",
    Duration::from_secs(3600),
    enqueue(q.clone(), || DigestEmailJob),
));

// Run due tasks and process the background queue:
schedule.run_due().await?;
q.drain(32).await?;
```

### 6. In-Process Domain Events
```rust
let bus = EventBus::new();
bus.listen_fn(|e: &OrderPaid| {
    let order_id = e.id;
    async move {
        tracing::info!(order_id, "Order payment recorded");
        Ok(())
    }
});

bus.dispatch(OrderPaid { id: 101 }).await?;
```

### 7. Zero-Argument Module Pattern

Modules should **not** store `db`, `cache`, or `event_bus` as struct fields.
Instead, resolve them from the App's ServiceContainer inside `register()` — they
are placed there by the corresponding `.with_*()` boot calls:

```rust
// ✅ Correct — zero-field struct, deps resolved at boot time
pub struct OrdersModule;

impl Module for OrdersModule {
    fn name(&self) -> &'static str { "orders" }
    fn prefix(&self) -> &'static str { "/orders" }

    fn register(&self, app: &mut App) {
        // app.require::<T>() panics at boot with a helpful message if not wired.
        // This is intentional — missing deps are programmer errors, caught on startup.
        let db: Db = app.require::<Db>().as_ref().clone();
        let cache: Cache = app.require::<Cache>().as_ref().clone();
        let svc = Arc::new(OrdersService::new(db, cache));
        app.provide(svc);                        // registers in container AND Extension
    }

    fn routes(&self) -> Router {
        Router::new().route("/", get(handle_list_orders).post(handle_create_order))
        // No .layer(Extension(...)) — already wired by provide() in register()
    }
}

// Mount with zero arguments:
App::new()
    .with_database(db)
    .with_cache(cache)
    .module(&OrdersModule)   // ← just this
    .serve().await
```

### 8. Parameterized Queries — No Raw SQL Formatting

**Never build SQL strings with `format!()`.** Use Syathir Native `#[derive(Record)]`, `QueryBuilder`, or parameterized `SqlExt` queries:

```rust
// ❌ WRONG — SQL injection risk even with manual escaping
let sql = format!("INSERT INTO products (name) VALUES ('{}')", req.name.replace('\'', "''"));

// ✅ CORRECT — Syathir Native Record generates parameterized SQL automatically
let product = Product {
    id: 0,
    name: req.name.clone(),
    price: req.price,
};
let id = product.insert(&db).await?;

// ✅ CORRECT — typed query with safe pagination & search, no raw SQL needed
let page = Product::query(&db)
    .search(&["name"], req.q.as_deref())
    .order_asc("id")
    .paginate(1, 20)
    .await?;
```

### 9. Handler Error Pattern — Use `HttpResult<T>`

```rust
// ✅ Correct — use framework HttpResult and ApiError
async fn handle_create_order(
    Extension(svc): Extension<Arc<OrdersService>>,
    Validated(payload): Validated<CreateOrderRequest>,
) -> HttpResult<(StatusCode, Json<serde_json::Value>)> {
    let order = svc.create_order(payload).await
        .map_err(|e| ApiError::internal(e.to_string()))?;

    Ok((StatusCode::CREATED, Json(json!({ "data": order }))))
}

// ❌ Wrong — manual match + duplicate error shape
async fn handle_create_order(...) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    match svc.create_order(payload).await {
        Ok(o) => Ok((StatusCode::CREATED, Json(json!({ "data": o })))),
        Err(e) => Err((StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() })))),
    }
}
```

### 10. Cross-Module Contracts

Other modules **must not** import internal structs from a module.
Expose a `contract.rs` trait and implement it on your service:

```rust
// src/modules/orders/contract.rs
#[async_trait]
pub trait OrdersContract: Send + Sync {
    async fn get_order_total(&self, order_id: i64) -> Option<i64>;
}

// src/modules/orders/mod.rs — register the contract
fn register(&self, app: &mut App) {
    let svc = Arc::new(OrdersService::new(...));
    app.provide(svc.clone());
    app.provide_contract::<dyn OrdersContract>(svc);  // ← expose to other modules
}

// src/modules/billing/routes.rs — consume from another module
async fn handler(Contract(orders): Contract<dyn OrdersContract>) -> impl IntoResponse {
    let total = orders.get_order_total(1).await;
    Json(json!({ "total": total }))
}
```

### 11. Enterprise Capabilities

#### A. Interactive Runtime Console (`syathir repl`)
Introspect schemas, check routes, inspect database tables, and run live SQL queries:
```bash
# Interactive REPL mode
cargo syathir repl

# One-shot command execution (ideal for scripts & CI)
cargo syathir repl -e "schema"
cargo syathir repl -e "routes"
cargo syathir repl -e "tables"
cargo syathir repl -e "SELECT id, name FROM users LIMIT 5"
cargo syathir repl -e "audit 10"
```

#### B. RFC 6238 TOTP Two-Factor Authentication
Zero-dependency, constant-time validation compatible with Google Authenticator and Authy:
```rust
use syathir::auth::totp::Totp;

let secret = Totp::generate_secret();
let totp = Totp::new(secret)?;
let qr_uri = totp.provisioning_uri("Syathir Enterprise", "user@company.com");

// Verify 6-digit code with +/- 1 step drift tolerance
let is_valid = totp.verify("123456");
```

#### C. Compliance & Entity Audit Logging
Trace changes across critical records with `AuditLogger` and `Auditable`:
```rust
use syathir::orm::AuditLogger;

let logger = AuditLogger::new();
logger.ensure_table(&db.conn).await?;

// Record change in audit trail (pass `&tx` to make it atomic with a transaction)
logger.record(
    &db.conn,
    Some("admin-42"),
    Some("192.168.1.50"),
    "update",
    "Product",
    "prod_42",
    Some(&serde_json::json!({ "price": 1200000 })),
    Some(&serde_json::json!({ "price": 990000 })),
).await?;
```

#### D. Transactional Outbox Pattern
Stage asynchronous jobs in the exact same database transaction to guarantee zero message loss:
```rust
use syathir::prelude::*;
use syathir::queue::DatabaseQueue;

let queue = DatabaseQueue::from_db(&db);
let tx = db.begin().await?;

// 1. Perform database operations
let user_id = user.insert(&tx).await?;

// 2. Stage background job in same SQL transaction
queue.push_in_tx(&tx.0, Box::new(SendWelcomeEmailJob { user_id })).await?;

// 3. Atomically commit both
tx.commit().await?;
```

#### E. Modular Health Check Subsystem
Register independent subsystem checks with concurrent evaluation and 3s timeouts:
```rust
use syathir::http::{HealthCheckRegistry, HealthStatus};

let registry = HealthCheckRegistry::new();
registry.register("database", || async { Ok(None) }).await;
registry.register("redis_cache", || async {
    Err("Connection refused to redis:6379".to_string())
}).await;

let report = registry.evaluate().await;
assert_eq!(report.status, HealthStatus::Down);
assert_eq!(report.checks["database"].status, HealthStatus::Up);
```

#### F. Real-time WebSocket Multi-Room Hub
Bidirectional RFC 6455 framing and channel subscriptions:
```rust
use syathir::http::ws::{WebSocketHub, WsMessage};
use syathir::prelude::*;

let hub = WebSocketHub::new();

// Join client to room
hub.join("orders_room", "client_42").await;

// Broadcast to room members
hub.broadcast("orders_room", WsMessage::Text(r#"{"event":"order_paid"}"#.into())).await;
```

#### G. Database Seeders & Deterministic Faker
Lock-free, zero-dependency mock data generator for tests and seeders:
```rust
use syathir::seeder::faker::{self, Faker};

// Global helper:
let fake_email = faker::email();
let fake_name = faker::name();
let fake_phone = faker::phone();

// Seeded deterministic instance for reproducible testing:
let faker = Faker::with_seed(42);
assert_eq!(faker.name(), Faker::with_seed(42).name());
```

#### H. Queue Worker Concurrency Pool & Dead-Letter Queue Suite
Run parallel Tokio worker pools and manage dead-letter queues (DLQ) via CLI:
```bash
# Run 16 concurrent workers with lifecycle limits & 30s graceful shutdown drain
syathir queue work --queue emails -c 16 --max-jobs 1000 --max-time 3600 --memory 512 --timeout 60 --drain-timeout 30

# Inspect real-time queue health (pending, in-flight, failed)
syathir queue stats

# List permanently failed jobs in the dead-letter queue
syathir queue failed --limit 50

# Retry a failed job (or 'all' failed jobs) with attempt reset
syathir queue retry job-9876543210
syathir queue retry all

# Purge all failed jobs from dead-letter storage
syathir queue flush
```

#### I. Task Lifecycle Hooks & Worker Timeouts
Protect workers against stalled executions and attach success/failure handlers:
```rust
// Worker-level timeout (e.g. 60 seconds)
let worker = Worker::new(queue.clone()).with_job_timeout(Duration::from_secs(60));

// Task lifecycle callbacks
let task = Task::every("sync", Duration::from_secs(300), job(|| async { Ok(()) }))
    .on_success(|| async { tracing::info!("Sync task succeeded"); })
    .on_failure(|err| async move { tracing::error!(error = %err, "Sync task failed"); });
```

#### J. Prometheus Metrics Exporter
Scrape application throughput and latency histograms via OpenMetrics:
```bash
curl http://localhost:8080/metrics
```
Outputs `http_requests_total`, `http_request_duration_seconds_bucket`, and `http_requests_in_flight`.

#### K. Tiered Dynamic Rate Limiting & Abuse Prevention
Differentiate request quotas dynamically within a single route based on user tiers (e.g. Guest vs Standard vs Premium API):
```rust
use syathir::prelude::*;

let tiered_limiter = TieredLimiter::new(|req: &Request| {
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("guest");

    if auth.starts_with("Bearer premium-") {
        RateLimitTier::per_minute(format!("tier:{auth}"), 1000)
    } else if auth.starts_with("Bearer user-") {
        RateLimitTier::per_minute(format!("tier:{auth}"), 100)
    } else {
        RateLimitTier::per_minute("tier:guest", 10)
    }
});

let app = App::new()
    .with_tiered_limiter(tiered_limiter.clone())
    .route(
        "/api/resource",
        get(resource_handler).layer(from_fn_with_state(tiered_limiter, tiered_rate_limit_middleware)),
    );
```

#### L. HTTP Webhook Notifications (Slack & Discord)
Dispatch notifications to webhook endpoints with built-in formatters and configurable HTTP timeouts:
```rust
use syathir::prelude::*;

// Standard Slack incoming webhook payload
let slack_payload = HttpWebhookChannel::slack("System notification: deployment completed.");

// Standard Discord webhook payload
let discord_payload = HttpWebhookChannel::discord("Alert: High database load detected.");

let webhook = HttpWebhookChannel::new();
webhook.send("https://hooks.slack.com/services/...", slack_payload).await?;
```

#### M. Timezone-Aware Task Scheduling
Evaluate cron schedules and interval tasks against specific timezones or UTC:
```rust
use syathir::prelude::*;

// Run every midnight in Western Indonesia Time (WIB = UTC+7)
let task_jkt = Task::cron("nightly_report", "0 0 * * *", job(|| async { Ok(()) }))
    .with_timezone_offset(7 * 3600);

// Run every hour in strict UTC
let task_utc = Task::cron("hourly_audit", "0 * * * *", job(|| async { Ok(()) }))
    .utc();
```

#### N. Ergonomic Procedural Macros (`syathir-macros`)
Eliminate boilerplate for async entrypoints, background jobs, and API resources:
```rust
use serde::{Deserialize, Serialize};
use syathir::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendInvoiceEmail {
    pub invoice_id: String,
}

#[syathir::job(queue = "emails", retries = 5, backoff_ms = 500, timeout = 60, serde = true)]
impl SendInvoiceEmail {
    async fn handle(&self) -> Result<()> {
        tracing::info!(invoice_id = %self.invoice_id, "Sending invoice email");
        Ok(())
    }
}

#[derive(Debug, Clone, ApiResource)]
pub struct UserAccount {
    pub id: u64,
    #[resource(rename = "displayName")]
    pub display_name: String,
    #[resource(skip)]
    pub password_hash: String,
    #[resource(skip_if_none)]
    pub avatar_url: Option<String>,
}
```

#### O. Programmatic OpenAPI v3.1 Builder (`OpenApiBuilder`)
Document custom routes programmatically, merge `.syathir` generated specs, and mount Scalar + Swagger UI in one line:
```rust
use syathir::{OpenApiBuilder, OpenApiOperation};

let docs_router = OpenApiBuilder::new("Commerce API", "1.0.0")
    .bearer_auth()
    .post(
        "/api/orders/{id}/checkout",
        OpenApiOperation::new("Checkout an order")
            .tag("Orders")
            .bearer_secured()
            .path_param("id", "string", "Order UUID")
            .response(200, "Order checked out", None),
    )
    .into_router("/docs", "/openapi.json");
```

#### P. OpenTelemetry (OTLP/HTTP JSON) Trace Exporting
Export distributed W3C spans directly to Jaeger, Grafana Tempo, OpenTelemetry Collector, Honeycomb, or Datadog (auto-configured when `OTEL_EXPORTER_OTLP_ENDPOINT` is set):
```rust
use syathir::prelude::*;

init_subscriber(
    TelemetryConfig::production().with_otlp(
        OtlpConfig::new("http://127.0.0.1:4318", "commerce-api")
            .with_environment("production"),
    ),
);
```

#### Q. Feature Flags & Gradual Rollouts (`syathir::feature` / `syathir-services`)
Evaluate global, tenant/user-scoped, or deterministic percentage rollouts (`Feature` / `FeatureManager`):
```rust
use syathir::prelude::*;

let features = FeatureManager::new();
features.define_percentage("new_checkout", 25).await; // 25% deterministic hash rollout

if features.active_for("new_checkout", "user:42").await {
    // Serve new checkout flow
}
```

#### R. Server-Side HTML View Control Flow (`@if`, `@unless`, `@foreach`)
`ViewEngine` supports layout inheritance (`@extends`, `@section`, `@yield`, `@include`) alongside SSTI-safe conditional & loop directives:
```html
@if(user.role == 'admin')
  <span class="badge">Admin: {{ user.name }}</span>
@else
  <span>Member: {{ user.name }}</span>
@endif

<ul>
  @foreach(orders as order)
    <li>#{{ loop.iteration }} — {{ order.code }}</li>
  @empty
    <li>No orders yet.</li>
  @endforeach
</ul>
```

#### S. Compile-Time Policy Extractor (`Authorized<P>`), Typed Routes (`define_routes!`) & Durable Workflows (`WorkflowRunner`)
Enforce authorization at compile-time, generate type-safe URLs, and run multi-step resumable workflows:
```rust
use syathir::prelude::*;

define_policy!(CanApproveOrder, |u| u.role == "admin");

define_routes! {
    pub mod app_routes {
        ORDER_SHOW / order_show => "/api/v1/orders/{id}" (id: i64);
    }
}

async fn approve_order(auth: Authorized<CanApproveOrder>) -> ApiResult {
    ok(json!({ "approved_by": auth.user().email }))
}

let runner = WorkflowRunner::memory();
let outcome = runner
    .run("po-101", "purchase_approval", |ctx| async move {
        let draft: String = ctx.step("draft", || async { Ok("DRAFT-101".into()) }).await?;
        let Some(sig) = ctx.wait_for_signal::<serde_json::Value>("approved").await? else {
            return Ok(ctx.suspended("approved").await);
        };
        Ok(WorkflowOutcome::Completed(format!("{draft}:{sig}")))
    })
    .await?;
```

### 12. Golden Rules

1. **Module Boundary**: Cross-module communication must only go through public module boundaries (`api.rs` / `contract.rs`) — never import internal domain structs across modules.
2. **Zero-Field Modules**: Never store `db`/`cache`/`event_bus` in Module struct fields — use `app.require::<T>()` in `register()`.
3. **Single Service Instance**: Call `app.provide(service)` once in `register()` — the same `Arc<Service>` is automatically available to HTTP handlers via Axum `Extension`.
4. **Parameterized Queries Always**: Use Syathir `#[derive(Record)]`, `QueryBuilder`, or parameterized `SqlExt` (`db.exec`/`db.query_all`). Never format SQL strings with user input.
5. **`HttpResult<T>` for Handlers**: Use the framework's `HttpResult<T>` and `ApiError` — never hand-roll `Result<T, (StatusCode, Json<Value>)>` error shapes.

### 13. Cargo Feature Tiering (`api-slim`, `default`, `full`)
By default (`syathir = "2.3"`), all core framework features are enabled with local/in-memory drivers and SQLite/PostgreSQL without heavy external cloud SDKs (`rust-s3`, `lettre`, `redis`). For the fastest compile without `reqwest`/TLS, use the `api-slim` preset (`default-features = false, features = ["api-slim"]`). Enable external drivers individually as needed:
- `features = ["http-client"]` — Outbound HTTP client (`HttpClient`, `HttpMailer`, `HttpWebhookChannel`, `TelegramChannel`, `WhatsAppChannel`)
- `features = ["s3"]` — Amazon S3 / MinIO / R2 driver (`syathir-services`)
- `features = ["smtp"]` — SMTP mail transport (`syathir-services`)
- `features = ["redis"]` — Redis driver for Queue, Cache, and Rate Limiter (`syathir-services`)
- `features = ["meilisearch"]` — Meilisearch search engine (`syathir-services`)
- `features = ["oauth"]` — OAuth2 Google, GitHub & Custom PKCE client (`syathir-auth`)
- `features = ["mysql"]` — MySQL / MariaDB database driver (`syathir-orm`, separate opt-in)
- `features = ["full"]` — Enables all features and cloud/production drivers (`s3`, `smtp`, `redis`, `meilisearch`, `oauth`, `redis-schedule`). Add `"mysql"` if targeting MySQL/MariaDB.

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### 1. Memulai Cepat dalam 30 Detik
Buat dan jalankan aplikasi Syathir baru:
```bash
cargo run -p syathir-cli -- new myapp
cd myapp && cargo run
```
Aplikasi yang di-scaffold langsung menyediakan endpoint autentikasi siap pakai:
- `POST /auth/login`
- `GET  /auth/me` dengan header `Authorization: Bearer <token>`
- `POST /auth/logout` dengan header `Authorization: Bearer <token>`

Memanggil `with_auth(auth)` secara otomatis memasang rute `/auth/login`, `/auth/me`, dan `/auth/logout`.

Token bersifat string opaq yang aman. Ketika `DATABASE_URL` dikonfigurasi, `syathir::boot()` secara otomatis memasang auth persisten berbasis database (`Auth::from_database_ready` dengan `DatabaseUserProvider` + `DatabaseTokenStore`) sehingga user dan token ter-hash tetap tersimpan setelah restart dan bisa dibagi antar-instance. Saat berjalan lokal tanpa `DATABASE_URL` (atau `AUTH_DRIVER=memory`), `boot()` memakai user dev sementara (`dev@localhost` / `password`) dengan `MemoryTokenStore`. Anda juga dapat memasang `UserProvider` atau `TokenStore` kustom melalui `Auth::with_store`.

### 2. Menambahkan Modul Domain
Buat bounded context domain baru menggunakan CLI:
```bash
syathir add module orders
```
Perintah ini secara otomatis mendaftarkan `.module(&modules::orders::OrdersModule)` ke dalam `src/main.rs`.

Setiap modul mengimplementasikan siklus hidup (*lifecycle hooks*), atau gunakan `define_module!` untuk modul ringkas:
```rust
use syathir::prelude::*;

define_module!(OrdersModule, "orders", "/orders", routes::router());
```

Bila membutuhkan hook `register` / `boot` kustom:
```rust
use syathir::module::Module;
use syathir::prelude::*;

pub struct OrdersModule;

impl Module for OrdersModule {
    fn name(&self) -> &'static str { "orders" }
    fn prefix(&self) -> &'static str { "/orders" }
    fn routes(&self) -> Router { routes::router() }

    fn register(&self, app: &mut App) {
        // Mendaftarkan service & dependensi ke DI container sebelum rute dipasang
        let _ = app;
    }

    fn boot(&self, app: &App) {
        // Dijalankan setelah semua rute terpasang (misal pendaftaran scheduler / event listener)
        let _ = app;
    }
}
```

### 3. Pemetaan Fitur Framework

| Kode yang Anda Tulis | Yang Disediakan oleh Framework |
|---|---|
| `Auth::from_database_ready(db)` atau custom `UserProvider` | Auth persisten DB, token bearer, extractor `AuthUser` |
| `Auth::with_store(users, tokens)` | Fleksibilitas `TokenStore` (database SQL, Redis, atau memory) |
| `.with_auth(auth)` | Middleware bearer auth otomatis + rute autentikasi |
| `.layer(...)` / `.with_request_log()` | Integrasi middleware Tower, logging request terstruktur |
| `.module(&OrdersModule)` | Siklus hidup modul: `register` → pasang rute → `boot` |
| `MemoryQueue` + `Job` | Antrean tugas latar belakang in-process (`queue.drain`) |
| `enqueue(queue, || Job)` | Pemicu scheduler untuk mendorong pekerjaan ke queue |
| `EventBus` | Pengiriman dan pendengar domain event in-process bertipe aman |
| `app.services()` / `.provide(T)` | Service registry DI bertipe aman + ekstensi HTTP |
| `.with_extension(state)` | Berbagi state aplikasi / pool koneksi database |
| File SQL di `migrations/` | Runner migrasi otomatis dengan dukungan rollback (`syathir db migrate`) |
| `HttpResult<_>` pada handler | Format respons JSON dan penanganan error yang seragam |

### 4. Struktur Standar `src/main.rs`

#### Opsi A: Boot Otomatis Full-Stack Konvensional (Direkomendasikan)
Secara otomatis memuat `.env`, mengonfigurasi pool koneksi database, antrean DB/Redis/memory, cache, event bus, disk penyimpanan, rate limiter, lock scheduler terdistribusi, pencarian teks lengkap (Search), i18n, serta probe kesiapan/kesehatan (`/healthz`, `/health/live`, `/readyz`, `/health/ready`):
```rust
use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let app = syathir::boot().await?
        .module(&modules::orders::OrdersModule);

    app.serve().await
}
```

#### Opsi B: Boot Kustom dengan Typed Config
Inspeksi dan kustomisasi konfigurasi bertipe dengan validasi fail-fast sebelum proses boot:
```rust
use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let mut config = AppConfig::from_env()?;
    config.server.port = 8080;
    config.search.driver = "database".into();

    let app = syathir::boot_with_config(config).await?
        .route("/", get(home));

    app.serve().await
}

async fn home() -> HttpResult<ApiResponse<serde_json::Value>> {
    Ok(ApiResponse::ok(serde_json::json!({ "message": "Selamat datang di Syathir" })))
}
```

### 5. Penjadwalan Tugas (Scheduler) & Antrean Background
Syathir menyediakan scheduler terintegrasi yang mendukung evaluasi interval maupun cron:
```rust
use std::sync::Arc;
use std::time::Duration;
use syathir::prelude::*;
use syathir::queue::MemoryQueue;
use syathir::schedule::{Schedule, Task};

let q = Arc::new(MemoryQueue::new());
let schedule = Schedule::new().task(Task::every(
    "digest_email",
    Duration::from_secs(3600),
    enqueue(q.clone(), || DigestEmailJob),
));

// Eksekusi tugas yang telah jatuh tempo dan proses antrean:
schedule.run_due().await?;
q.drain(32).await?;
```

### 6. Domain Event In-Process
```rust
let bus = EventBus::new();
bus.listen_fn(|e: &OrderPaid| {
    let order_id = e.id;
    async move {
        tracing::info!(order_id, "Pembayaran order berhasil dicatat");
        Ok(())
    }
});

bus.dispatch(OrderPaid { id: 101 }).await?;
```

### 7. Fitur Enterprise Lanjutan

#### A. Interactive Runtime Console (`syathir repl`)
Inspeksi skema, rute, tabel basis data, dan eksekusi SQL secara interaktif:
```bash
# Mode interaktif REPL
cargo syathir repl

# Eksekusi langsung tanpa REPL (cocok untuk skrip CI/CD)
cargo syathir repl -e "schema"
cargo syathir repl -e "routes"
cargo syathir repl -e "tables"
cargo syathir repl -e "SELECT id, name FROM users LIMIT 5"
cargo syathir repl -e "audit 10"
```

#### B. Autentikasi Dua Faktor (2FA) TOTP RFC 6238
Validasi konstan waktu tanpa dependensi berat, kompatibel penuh dengan Google Authenticator dan Authy:
```rust
use syathir::auth::totp::Totp;

let secret = Totp::generate_secret();
let totp = Totp::new(secret)?;
let qr_uri = totp.provisioning_uri("Syathir Enterprise", "user@company.com");

// Verifikasi kode 6-digit dengan toleransi drift +/- 1 step
let is_valid = totp.verify("123456");
```

#### C. Audit Logging & Kepatuhan Regulasi
Mencatat riwayat modifikasi entitas dengan `AuditLogger` dan trait `Auditable`:
```rust
use syathir::orm::AuditLogger;

let logger = AuditLogger::new();
logger.ensure_table(&db.conn).await?;

logger.record(
    &db.conn,
    Some("admin-42"),
    Some("192.168.1.50"),
    "update",
    "Product",
    "prod_42",
    Some(&serde_json::json!({ "price": 1200000 })),
    Some(&serde_json::json!({ "price": 990000 })),
).await?;
```

#### D. Pola Transactional Outbox
Memastikan nol kehilangan pesan background queue dengan mencatat job ke dalam transaksi SQL yang sama:
```rust
use syathir::prelude::*;
use syathir::queue::DatabaseQueue;

let queue = DatabaseQueue::from_db(&db);
let tx = db.begin().await?;
let user_id = user.insert(&tx).await?;
queue.push_in_tx(&tx.0, Box::new(SendWelcomeEmailJob { user_id })).await?;
tx.commit().await?;
```

#### E. Subkomponen Health Check
Mendaftarkan health check terpisah dengan evaluasi paralel dan batas waktu 3 detik:
```rust
use syathir::http::{HealthCheckRegistry, HealthStatus};

let registry = HealthCheckRegistry::new();
registry.register("database", || async { Ok(None) }).await;
let report = registry.evaluate().await;
assert_eq!(report.status, HealthStatus::Up);
```

#### F. Real-time WebSocket Hub Multi-Room
Komunikasi dua arah berbasis RFC 6455 dengan manajemen channel/room:
```rust
use syathir::http::ws::{WebSocketHub, WsMessage};
use syathir::prelude::*;

let hub = WebSocketHub::new();

// Client bergabung ke room
hub.join("chat_room", "client_1").await;

// Broadcast pesan ke seluruh anggota room
hub.broadcast("chat_room", WsMessage::Text(r#"{"msg":"Halo semua!"}"#.into())).await;
```

#### G. Database Seeder & Generator Data Mock (Faker)
Generator dummy data lock-free tanpa dependensi eksternal untuk seeder dan testing:
```rust
use syathir::seeder::faker::{self, Faker};

// Helper global instan:
let nama = faker::name();
let email = faker::email();
let no_hp = faker::phone();

// Instance ber-seed untuk hasil deterministik dan reprodusibel:
let faker = Faker::with_seed(12345);
let user_email = faker.email();
```

#### H. Concurrency Pool Worker & Suite Dead-Letter Queue (DLQ)
Menjalankan pool worker Tokio paralel dan mengelola job yang gagal secara tuntas:
```bash
# Menjalankan 16 worker bersamaan dengan batas siklus hidup & graceful drain 30 detik
syathir queue work --queue emails -c 16 --max-jobs 1000 --max-time 3600 --memory 512 --timeout 60 --drain-timeout 30

# Memeriksa statistik antrean real-time (pending, in-flight, failed)
syathir queue stats

# Melihat daftar job yang gagal di dead-letter queue
syathir queue failed --limit 50

# Menjadwalkan ulang job yang gagal (atau seluruhnya dengan 'all')
syathir queue retry job-9876543210
syathir queue retry all

# Membersihkan seluruh riwayat job gagal dari DLQ
syathir queue flush
```

#### I. Hook Siklus Hidup Task & Timeout Worker
Melindungi antrean dari job yang menggantung (hanging) dan memasang callback sukses/gagal:
```rust
// Timeout di level worker (misal: 60 detik)
let worker = Worker::new(queue.clone()).with_job_timeout(Duration::from_secs(60));

// Callback hook pada task scheduler
let task = Task::every("sinkronisasi", Duration::from_secs(300), job(|| async { Ok(()) }))
    .on_success(|| async { tracing::info!("Tugas sinkronisasi berhasil!"); })
    .on_failure(|err| async move { tracing::error!(error = %err, "Tugas sinkronisasi gagal!"); });
```

#### J. Eksportir Metrik Prometheus
Scraping metrik throughput, gauge in-flight, dan histogram latensi via endpoint OpenMetrics:
```bash
curl http://localhost:8080/metrics
```
Menghasilkan metrik `http_requests_total`, `http_request_duration_seconds_bucket`, dan `http_requests_in_flight`.

#### K. Pembatasan Laju Bertingkat (Tiered Rate Limiting)
Menerapkan batas kuota permintaan yang berbeda secara dinamis pada route yang sama (misal: Tamu vs Pengguna Terotentikasi vs Akun Premium):
```rust
use syathir::prelude::*;

let tiered_limiter = TieredLimiter::new(|req: &Request| {
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("guest");

    if auth.starts_with("Bearer premium-") {
        RateLimitTier::per_minute(format!("tier:{auth}"), 1000)
    } else if auth.starts_with("Bearer user-") {
        RateLimitTier::per_minute(format!("tier:{auth}"), 100)
    } else {
        RateLimitTier::per_minute("tier:guest", 10)
    }
});
```

#### L. Notifikasi HTTP Webhook (Slack & Discord)
Mengirimkan notifikasi ke webhook eksternal menggunakan `HttpWebhookChannel` dengan payload standar dan batas timeout:
```rust
use syathir::prelude::*;

let slack_payload = HttpWebhookChannel::slack("Notifikasi: Proses backup database selesai.");
let discord_payload = HttpWebhookChannel::discord("Peringatan: Penggunaan memori melebihi 85%.");

let webhook = HttpWebhookChannel::new();
webhook.send("https://hooks.slack.com/services/...", slack_payload).await?;
```

#### M. Penjadwalan Tugas Berbasis Zona Waktu & UTC
Mengevaluasi ekspresi cron sesuai dengan zona waktu spesifik atau standar UTC:
```rust
use syathir::prelude::*;

// Berjalan setiap tengah malam WIB (UTC+7)
let task_wib = Task::cron("laporan_malam", "0 0 * * *", job(|| async { Ok(()) }))
    .with_timezone_offset(7 * 3600);

// Berjalan setiap jam dalam UTC
let task_utc = Task::cron("audit_per_jam", "0 * * * *", job(|| async { Ok(()) }))
    .utc();
```

#### N. Procedural Macro Ergonomis (`syathir-macros`)
Menghilangkan boilerplate pada entrypoint async, job antrean, dan transformasi API resource:
```rust
use serde::{Deserialize, Serialize};
use syathir::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KirimEmailInvoice {
    pub invoice_id: String,
}

#[syathir::job(queue = "emails", retries = 5, backoff_ms = 500, timeout = 60, serde = true)]
impl KirimEmailInvoice {
    async fn handle(&self) -> Result<()> {
        tracing::info!(invoice_id = %self.invoice_id, "Mengirim email invoice");
        Ok(())
    }
}

#[derive(Debug, Clone, ApiResource)]
pub struct AkunPengguna {
    pub id: u64,
    #[resource(rename = "namaLengkap")]
    pub nama_lengkap: String,
    #[resource(skip)]
    pub password_hash: String,
    #[resource(skip_if_none)]
    pub avatar_url: Option<String>,
}
```

#### O. Programmatic OpenAPI v3.1 Builder (`OpenApiBuilder`)
Mendokumentasikan custom route manual, menggabungkan spec `.syathir`, dan memasang Scalar (`/docs`) + Swagger UI (`/docs/swagger`) dalam satu baris:
```rust
use syathir::{OpenApiBuilder, OpenApiOperation};

let docs_router = OpenApiBuilder::new("Commerce API", "1.0.0")
    .bearer_auth()
    .post(
        "/api/orders/{id}/checkout",
        OpenApiOperation::new("Checkout pesanan")
            .tag("Orders")
            .bearer_secured()
            .path_param("id", "string", "UUID Pesanan")
            .response(200, "Berhasil checkout", None),
    )
    .into_router("/docs", "/openapi.json");
```

#### P. OpenTelemetry (OTLP/HTTP JSON) Trace Exporter
Mengekspor span terdistribusi W3C langsung ke Jaeger, Grafana Tempo, OpenTelemetry Collector, Honeycomb, atau Datadog (otomatis aktif jika env `OTEL_EXPORTER_OTLP_ENDPOINT` disetel):
```rust
use syathir::prelude::*;

init_subscriber(
    TelemetryConfig::production().with_otlp(
        OtlpConfig::new("http://127.0.0.1:4318", "commerce-api")
            .with_environment("production"),
    ),
);
```

#### Q. Feature Flags & Gradual Rollouts (`syathir::feature` / `syathir-services`)
Mengelola fitur bertahap global, per-user/tenant, maupun persentase deterministik (`FeatureManager`):
```rust
use syathir::prelude::*;

let features = FeatureManager::new();
features.define_percentage("checkout_baru", 25).await; // Rollout ke 25% user secara konsisten

if features.active_for("checkout_baru", "user:42").await {
    // Tampilkan alur checkout baru
}
```

#### R. Kontrol Alur Template View (`@if`, `@unless`, `@foreach`)
`ViewEngine` mendukung pewarisan layout (`@extends`, `@section`, `@yield`, `@include`) serta direktif kondisional dan loop yang kebal terhadap XSS & SSTI:
```html
@if(user.role == 'admin')
  <span class="badge">Admin: {{ user.name }}</span>
@else
  <span>Member: {{ user.name }}</span>
@endif

<ul>
  @foreach(orders as order)
    <li>#{{ loop.iteration }} — {{ order.code }}</li>
  @empty
    <li>Belum ada pesanan.</li>
  @endforeach
</ul>
```

#### S. Policy Extractor Compile-Time (`Authorized<P>`), Typed Routes (`define_routes!`) & Durable Workflows (`WorkflowRunner`)
Tegakkan otorisasi saat kompilasi, buat URL bertipe aman, dan jalankan workflow multi-langkah yang dapat di-*resume*:
```rust
use syathir::prelude::*;

define_policy!(CanApproveOrder, |u| u.role == "admin");

define_routes! {
    pub mod app_routes {
        ORDER_SHOW / order_show => "/api/v1/orders/{id}" (id: i64);
    }
}

async fn approve_order(auth: Authorized<CanApproveOrder>) -> ApiResult {
    ok(json!({ "approved_by": auth.user().email }))
}

let runner = WorkflowRunner::memory();
let outcome = runner
    .run("po-101", "purchase_approval", |ctx| async move {
        let draft: String = ctx.step("draft", || async { Ok("DRAFT-101".into()) }).await?;
        let Some(sig) = ctx.wait_for_signal::<serde_json::Value>("approved").await? else {
            return Ok(ctx.suspended("approved").await);
        };
        Ok(WorkflowOutcome::Completed(format!("{draft}:{sig}")))
    })
    .await?;
```

### 8. Standar Struktur Modular Monolith (Vertical Slice)
Syathir menerapkan standar resmi **vertical-slice modular monolith** untuk semua modul di `src/modules/<modul>/` (otomatis dibuat oleh `syathir add module <Nama>` dan diverifikasi oleh `syathir check`):

```text
src/modules/
  mod.rs              # Daftar bounded context (`pub mod <modul>;`)
  <modul>/
    mod.rs            # Tipis: `pub mod api;`, private `mod model;` / `mod handlers;`, + `define_module!`
    api.rs            # Satu-satunya pintu publik lintas modul (`crate::modules::<lain>::api::*`)
    model.rs          # Struct Row (`FromQueryResult`), Payload (`Validate`), & DTO internal (private)
    handlers.rs       # HTTP handlers & logika domain (boleh dipecah per sub-fitur: `orders.rs`, `invoices.rs`, dll.)
    pages/            # Khusus app Inertia (Vue/Svelte/React): view co-located, otomatis di-resolve Vite sebelum `resources/js/Pages/`
```

**Aturan Emas Arsitektur (`syathir check`):**
1. **Batasan Modul (`::api::`)**: Komunikasi antar modul wajib melalui `crate::modules::<target>::api::*` — import langsung ke internal modul ditolak otomatis oleh `syathir check`.
2. **Enkapsulasi Internal**: `model.rs` dan file handler harus tetap private (`mod model;`, bukan `pub mod model;`).
3. **0 Circular Dependency**: Dependency graph antar modul wajib asiklik (DAG), dicek otomatis oleh `syathir check`.
4. **Modul Tanpa Field State**: Jangan menyimpan `db`/`cache`/`event_bus` di dalam struct Module — gunakan `app.require::<T>()` di dalam `register()`.
5. **Aplikasi Referensi**: Pelajari `examples/sample_app` untuk contoh implementasi produksi berskala penuh.

### 9. Tiering Cargo Features (`api-slim`, `default`, `full`)
Secara default (`syathir = "2.3"`), seluruh fitur inti framework sudah aktif dengan driver lokal/in-memory dan SQLite/PostgreSQL tanpa menarik SDK cloud eksternal yang berat (`rust-s3`, `lettre`, `redis`). Untuk compile paling ringan dan bebas `reqwest`/TLS, gunakan preset `api-slim` (`default-features = false, features = ["api-slim"]`). Anda dapat mengaktifkan driver eksternal sesuai kebutuhan:
- `features = ["http-client"]` — Klien HTTP keluar (`HttpClient`, `HttpMailer`, `HttpWebhookChannel`, `TelegramChannel`, `WhatsAppChannel`)
- `features = ["s3"]` — Driver Amazon S3 / MinIO / R2 (`syathir-services`)
- `features = ["smtp"]` — Transport email SMTP (`syathir-services`)
- `features = ["redis"]` — Driver Redis untuk Queue, Cache, dan Rate Limiter (`syathir-services`)
- `features = ["meilisearch"]` — Engine pencarian Meilisearch (`syathir-services`)
- `features = ["oauth"]` — Klien OAuth2 Google, GitHub & Custom PKCE (`syathir-auth`)
- `features = ["mysql"]` — Driver database MySQL (`syathir-orm`, opt-in terpisah)
- `features = ["full"]` — Mengaktifkan seluruh fitur dan driver cloud/produksi (`s3`, `smtp`, `redis`, `meilisearch`, `oauth`, `redis-schedule`). Tambahkan `"mysql"` bila menargetkan MySQL/MariaDB.
