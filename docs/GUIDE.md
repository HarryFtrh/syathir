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
- `POST /auth/login` with body `{"email":"dev@localhost","password":"password"}`
- `GET  /auth/me` with header `Authorization: Bearer <token>`
- `POST /auth/logout` with header `Authorization: Bearer <token>`

Calling `with_auth(auth)` automatically mounts `/auth/login`, `/auth/me`, and `/auth/logout`.

Tokens are opaque secure strings. The default `MemoryTokenStore` stores user subjects (identifiers) in-memory for single-instance applications. For multi-node distributed deployments, implement `TokenStore` (e.g., Redis or SQL-backed) and supply it using `Auth::with_store`.

### 2. Adding a Domain Module
Generate a new bounded context using the CLI:
```bash
syathir add module orders
```
This automatically wires `.module(&modules::orders::OrdersModule)` into `src/main.rs`.

Each module implements structured lifecycle hooks:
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
| `Auth::memory_user(...)` or custom `UserProvider` | Bearer token handling, `AuthUser` extractor |
| `Auth::with_store(users, tokens)` | Swappable `TokenStore` (in-memory, Redis, or SQL) |
| `.with_auth(auth)` | Automatic bearer authentication middleware + routes |
| `.layer(...)` / `.with_request_log()` | Tower middleware integration, structured request logging |
| `.module(&OrdersModule)` | Module lifecycle: `register` → route mount → `boot` |
| `MemoryQueue` + `Job` | In-process asynchronous task queue (`queue.drain`) |
| `enqueue(queue, || Job)` | Scheduled task trigger dispatching onto worker queue |
| `EventBus` | Typed in-process domain event dispatch and listeners |
| `app.services()` / `.provide(T)` | Type-safe dependency injection registry + HTTP extensions |
| `.with_extension(state)` | Shared application state / database connection pool |
| SQL files in `migrations/` | Automated migration runner with rollback support (`syathir migrate`) |
| `HttpResult<_>` in handlers | Uniform, consistent JSON response envelope and error handling |

### 4. Canonical `src/main.rs` Layout

#### Option A: Full-Stack Convention Boot (Recommended)
Automatically loads `.env`, configures database connection pool, Redis/memory queues, cache, event bus, storage disks, rate limiters, full-text search (Scout), i18n, and readiness/liveness probes (`/healthz`, `/livez`, `/readyz`):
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
    config.scout.driver = "database".into();

    let app = syathir::boot_with_config(config).await?
        .route("/", get(home));

    app.serve().await
}

async fn home() -> HttpResult<serde_json::Value> {
    ApiResponse::ok(serde_json::json!({ "message": "Welcome to Syathir" }))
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
bus.listen(|e: Arc<OrderPaid>| async move {
    tracing::info!(order_id = e.id, "Order payment recorded");
    Ok(())
}).await;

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

**Never build SQL strings with `format!()`.** Use SeaORM ActiveModel or typed queries:

```rust
// ❌ WRONG — SQL injection risk even with manual escaping
let sql = format!("INSERT INTO products (name) VALUES ('{}')", req.name.replace('\'', "''"));

// ✅ CORRECT — SeaORM generates parameterized SQL automatically
use sea_orm::ActiveValue::Set;

let active = product::ActiveModel {
    id: NotSet,
    name: Set(req.name.clone()),
    price: Set(req.price),
};
let result = product::Entity::insert(active).exec(&db.conn).await?;

// ✅ CORRECT — typed find query, no raw SQL needed
let products = product::Entity::find()
    .order_by_asc(product::Column::Id)
    .all(&db.conn)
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

#### A. Interactive Runtime Console (`syathir tinker`)
Introspect schemas, check routes, inspect database tables, and run live SQL queries:
```bash
# Interactive REPL mode
cargo syathir tinker

# One-shot command execution (ideal for scripts & CI)
cargo syathir tinker -e "schema"
cargo syathir tinker -e "routes"
cargo syathir tinker -e "tables"
cargo syathir tinker -e "SELECT id, name FROM users LIMIT 5"
cargo syathir tinker -e "audit 10"
```

#### B. RFC 6238 TOTP Two-Factor Authentication
Zero-dependency, constant-time validation compatible with Google Authenticator and Authy:
```rust
use syathir_auth::totp::TotpService;

let totp = TotpService::default();
let secret = totp.generate_secret();
let qr_uri = totp.generate_qr_code_uri(&secret, "Syathir Enterprise", "user@company.com");

// Verify 6-digit code with +/- 1 drift window
let is_valid = totp.verify_code(&secret, "123456");
```

#### C. Compliance & Entity Audit Logging
Trace changes across critical records with `AuditLogger` and `Auditable`:
```rust
use syathir_orm::{AuditLogger, Auditable, AuditAction};

let logger = AuditLogger::new(db.clone());
logger.ensure_table().await?;

// Record change in audit trail
logger.log_change(
    Some("admin-42"),
    Some("192.168.1.50"),
    AuditAction::Update,
    &product_entity,
    Some(&old_product_state),
).await?;
```

#### D. Transactional Outbox Pattern
Stage asynchronous jobs in the exact same database transaction to guarantee zero message loss:
```rust
use syathir_queue::push_in_tx;

let mut tx = db.conn.begin().await?;

// 1. Perform database operations
user::Entity::insert(user_active_model).exec(&mut tx).await?;

// 2. Stage background job in same SQL transaction
push_in_tx(&mut tx, "default", &SendWelcomeEmailJob { user_id }).await?;

// 3. Atomically commit both
tx.commit().await?;
```

#### E. Modular Health Check Subsystem
Register independent subsystem checks with structured statuses:
```rust
use syathir_http::health::{HealthCheckRegistry, HealthStatus};

let mut registry = HealthCheckRegistry::new();
registry.register("database", || Box::pin(async {
    HealthStatus::Healthy
}));
registry.register("redis_cache", || Box::pin(async {
    HealthStatus::Degraded("High latency (45ms)".into())
}));

let report = registry.check().await;
assert_eq!(report.status, HealthStatus::Degraded("High latency (45ms)".into()));
```

### 12. Golden Rules

1. **Module Boundary**: Cross-module communication must only go through `contract.rs` traits — never import internal structs across modules.
2. **Zero-Field Modules**: Never store `db`/`cache`/`event_bus` in Module struct fields — use `app.require::<T>()` in `register()`.
3. **Single Service Instance**: Call `app.provide(service)` once in `register()` — the same `Arc<Service>` is automatically available to HTTP handlers via Axum `Extension`.
4. **Parameterized Queries Always**: Use SeaORM typed queries or `Statement::from_sql_and_values`. Never format SQL strings with user input.
5. **`HttpResult<T>` for Handlers**: Use the framework's `HttpResult<T>` and `ApiError` — never hand-roll `Result<T, (StatusCode, Json<Value>)>` error shapes.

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
- `POST /auth/login` dengan data `{"email":"dev@localhost","password":"password"}`
- `GET  /auth/me` dengan header `Authorization: Bearer <token>`
- `POST /auth/logout` dengan header `Authorization: Bearer <token>`

Memanggil `with_auth(auth)` secara otomatis memasang rute `/auth/login`, `/auth/me`, dan `/auth/logout`.

Token bersifat string opaq yang aman. Secara default, `MemoryTokenStore` menyimpan subject (identitas user) di memori lokal untuk aplikasi instance tunggal. Untuk deployment multi-instance terdistribusi, implementasikan `TokenStore` (misal berbasis Redis atau database SQL) dan gunakan `Auth::with_store`.

### 2. Menambahkan Modul Domain
Buat bounded context domain baru menggunakan CLI:
```bash
syathir add module orders
```
Perintah ini secara otomatis mendaftarkan `.module(&modules::orders::OrdersModule)` ke dalam `src/main.rs`.

Setiap modul mengimplementasikan siklus hidup (*lifecycle hooks*):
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
| `Auth::memory_user(...)` atau custom `UserProvider` | Manajemen token bearer, extractor `AuthUser` |
| `Auth::with_store(users, tokens)` | Fleksibilitas `TokenStore` (memory, Redis, atau SQL) |
| `.with_auth(auth)` | Middleware bearer auth otomatis + rute autentikasi |
| `.layer(...)` / `.with_request_log()` | Integrasi middleware Tower, logging request terstruktur |
| `.module(&OrdersModule)` | Siklus hidup modul: `register` → pasang rute → `boot` |
| `MemoryQueue` + `Job` | Antrean tugas latar belakang in-process (`queue.drain`) |
| `enqueue(queue, || Job)` | Pemicu scheduler untuk mendorong pekerjaan ke queue |
| `EventBus` | Pengiriman dan pendengar domain event in-process bertipe aman |
| `app.services()` / `.provide(T)` | Service registry DI bertipe aman + ekstensi HTTP |
| `.with_extension(state)` | Berbagi state aplikasi / pool koneksi database |
| File SQL di `migrations/` | Runner migrasi otomatis dengan dukungan rollback (`syathir migrate`) |
| `HttpResult<_>` pada handler | Format respons JSON dan penanganan error yang seragam |

### 4. Struktur Standar `src/main.rs`

#### Opsi A: Boot Otomatis Full-Stack Konvensional (Direkomendasikan)
Secara otomatis memuat `.env`, mengonfigurasi pool koneksi database, antrean Redis/memory, cache, event bus, disk penyimpanan, rate limiter, pencarian teks lengkap (Scout), i18n, serta probe kesiapan/kesehatan (`/healthz`, `/livez`, `/readyz`):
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
    config.scout.driver = "database".into();

    let app = syathir::boot_with_config(config).await?
        .route("/", get(home));

    app.serve().await
}

async fn home() -> HttpResult<serde_json::Value> {
    ApiResponse::ok(serde_json::json!({ "message": "Selamat datang di Syathir" }))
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
bus.listen(|e: Arc<OrderPaid>| async move {
    tracing::info!(order_id = e.id, "Pembayaran order berhasil dicatat");
    Ok(())
}).await;

bus.dispatch(OrderPaid { id: 101 }).await?;
```

### 7. Fitur Enterprise Lanjutan

#### A. Interactive Runtime Console (`syathir tinker`)
Inspeksi skema, rute, tabel basis data, dan eksekusi SQL secara interaktif:
```bash
# Mode interaktif REPL
cargo syathir tinker

# Eksekusi langsung tanpa REPL (cocok untuk skrip CI/CD)
cargo syathir tinker -e "schema"
cargo syathir tinker -e "routes"
cargo syathir tinker -e "tables"
cargo syathir tinker -e "SELECT id, name FROM users LIMIT 5"
cargo syathir tinker -e "audit 10"
```

#### B. Autentikasi Dua Faktor (2FA) TOTP RFC 6238
Validasi konstan waktu tanpa dependensi berat, kompatibel penuh dengan Google Authenticator dan Authy:
```rust
use syathir_auth::totp::TotpService;

let totp = TotpService::default();
let secret = totp.generate_secret();
let qr_uri = totp.generate_qr_code_uri(&secret, "Syathir Enterprise", "user@company.com");

// Verifikasi kode 6-digit dengan toleransi drift waktu
let is_valid = totp.verify_code(&secret, "123456");
```

#### C. Audit Logging & Kepatuhan Regulasi
Mencatat riwayat modifikasi entitas dengan `AuditLogger` dan trait `Auditable`:
```rust
use syathir_orm::{AuditLogger, Auditable, AuditAction};

let logger = AuditLogger::new(db.clone());
logger.ensure_table().await?;

logger.log_change(
    Some("admin-42"),
    Some("192.168.1.50"),
    AuditAction::Update,
    &product_entity,
    Some(&old_product_state),
).await?;
```

#### D. Pola Transactional Outbox
Memastikan nol kehilangan pesan background queue dengan mencatat job ke dalam transaksi SQL yang sama:
```rust
use syathir_queue::push_in_tx;

let mut tx = db.conn.begin().await?;
user::Entity::insert(user_active_model).exec(&mut tx).await?;
push_in_tx(&mut tx, "default", &SendWelcomeEmailJob { user_id }).await?;
tx.commit().await?;
```

#### E. Subkomponen Health Check
Mendaftarkan health check terpisah untuk basis data, redis, atau custom probe:
```rust
use syathir_http::health::{HealthCheckRegistry, HealthStatus};

let mut registry = HealthCheckRegistry::new();
registry.register("database", || Box::pin(async { HealthStatus::Healthy }));
let report = registry.check().await;
```

### 8. Aturan Emas Arsitektur
1. **Batasan Modul**: Komunikasi antar modul hanya boleh melalui `crate::modules::<name>::api`. Jangan pernah mengimpor `domain` atau `routes` privat lintas modul.
2. **Arsitektur Ramping**: Bangun fitur di dalam modul aplikasi Anda sebelum terburu-buru memecahnya menjadi crate framework baru.
3. **Aplikasi Referensi**: Pelajari `examples/shop` untuk contoh implementasi produksi berskala penuh.
