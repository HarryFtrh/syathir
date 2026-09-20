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

```rust
use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let auth = Auth::memory_user("dev@localhost", "Dev", "password");

    App::new()
        .route("/", get(home))
        .module(&modules::orders::OrdersModule)
        .with_request_log()
        .with_auth(auth)
        .serve()
        .await
}

async fn home() -> HttpResult<serde_json::Value> {
    ApiResponse::ok(serde_json::json!({ "message": "Welcome to Syathir" }))
}
```

With a database connection:
```rust
let db = boot_sqlite(env!("CARGO_MANIFEST_DIR")).await?;
App::new()
    .with_extension(db)
    .with_auth(auth)
    .serve()
    .await?;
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

### 7. Golden Rules
1. **Module Boundaries**: Cross-module communication must only pass through `crate::modules::<name>::api`. Never import internal `domain` or `routes` across modules.
2. **Lean Architecture**: Build features in your application modules rather than creating ad-hoc framework crates prematurely.
3. **Reference Example**: Check `examples/shop` for a complete production-grade implementation.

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

```rust
use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let auth = Auth::memory_user("dev@localhost", "Dev", "password");

    App::new()
        .route("/", get(home))
        .module(&modules::orders::OrdersModule)
        .with_request_log()
        .with_auth(auth)
        .serve()
        .await
}

async fn home() -> HttpResult<serde_json::Value> {
    ApiResponse::ok(serde_json::json!({ "message": "Selamat datang di Syathir" }))
}
```

Dengan koneksi database:
```rust
let db = boot_sqlite(env!("CARGO_MANIFEST_DIR")).await?;
App::new()
    .with_extension(db)
    .with_auth(auth)
    .serve()
    .await?;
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

### 7. Aturan Emas Arsitektur
1. **Batasan Modul**: Komunikasi antar modul hanya boleh melalui `crate::modules::<name>::api`. Jangan pernah mengimpor `domain` atau `routes` privat lintas modul.
2. **Arsitektur Ramping**: Bangun fitur di dalam modul aplikasi Anda sebelum terburu-buru memecahnya menjadi crate framework baru.
3. **Aplikasi Referensi**: Pelajari `examples/shop` untuk contoh implementasi produksi berskala penuh.
