> [!NOTE]
> **Penggunaan Pribadi / Personal-Use Project** — Syathir adalah framework pribadi yang dibangun dan dirawat utamanya untuk kebutuhan proyek produksi pribadi/internal penulis (seperti ERP & aplikasi web). Dibagikan secara terbuka di bawah lisensi **[MIT](LICENSE)** — bebas digunakan, dimodifikasi, atau dipelajari tanpa jaminan SLA dukungan publik.

# Syathir — Modular Web Framework for Rust (Axum)

<p align="center">
  <strong>Precision in motion.</strong><br>
  An opinionated, high-performance modular web application framework for Rust on Axum.<br>
  <em>Framework aplikasi web modular berbasis Rust dan Axum dengan konvensi terstruktur dan presisi tinggi.</em>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/version-2.5.0-blue.svg" alt="Version 2.5.0" />
  <img src="https://img.shields.io/badge/rust-1.75%2B-orange.svg" alt="Rust Version" />
  <img src="https://img.shields.io/badge/engine-axum--0.8%20%7C%20sqlx--0.8-blueviolet.svg" alt="Axum 0.8 + SQLx 0.8" />
  <img src="https://img.shields.io/badge/database-PostgreSQL%20%7C%20SQLite%20%7C%20MySQL-blue.svg" alt="Database Support" />
  <img src="https://img.shields.io/badge/license-MIT-green.svg" alt="License" />
</p>

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### Overview
**Syathir** is a modular **Rust web framework** built on top of **Axum 0.8**, **Tokio**, and **pure `sqlx 0.8`**. It combines expressive, batteries-included developer ergonomics (`#[derive(Record)]`, `RouteGroup`, `#[syathir::controller]`, `Schema::create`, `.auto_crud::<T>()`) with Rust's compile-time type safety and single-binary performance.

> **Personal-First, Open for Everyone (MIT)** — Syathir is primarily built and dogfooded for my own personal/internal production applications (including full ERP & web systems), so every API is shaped by real-world usage. It is shared openly under the **[MIT License](LICENSE)** — anyone is welcome to use, fork, learn from, or build production software with it!

With Syathir `v2.5.0`, you get a unified developer experience:
- **Built on Axum 0.8, Tokio & Pure `sqlx 0.8`**: Native ActiveRecord ORM (`#[derive(Record)]`, `ModelQuery`, `QueryBuilder`, `DbExec` unified for `&Db` and `&Tx`, `has_many`/`has_one`/`belongs_to`/`belongs_to_many`, N+1-free `preload_*`, `insert_many`, cross-backend `upsert`, `for_update`, `increment`/`decrement`, `sum`/`avg`/`min`/`max`/`having`, `where_group`, `where_date_range`, `simple_paginate`, O(1) `cursor_paginate` with `MAX_PER_PAGE = 100` hard cap, `.search()`, `.where_starts_with()`, `.where_fulltext()` + `ts_rank`, concise `RowExt` accessors `row.s`/`row.i`/`row.f`/`row.b`, and fluent `Schema::create` / `RustMigrator`).
- **Zero-Boilerplate Routing & Handlers**: `RouteGroup::prefix("/api/v1")`, `define_module!`, compile-time `define_routes!`, `#[syathir::controller("/products")]`, 1-line `.auto_crud::<T>("/tags")` & `.auto_crud_searchable::<T>("/catalog", &["sku", "name"])`, 3-line `syathir::run(routes)`, and direct handler extractors (`db: Db`, `cache: Cache`, `auth: Auth`, `Authorized<P>`, `mail: Mail`, `storage: Storage`, `events: EventBus`, `search: Search`, `notifier: Notifier`, `features: FeatureManager`, `locale: Locale`, `req_id: RequestId`).
- **Modular Monolith by Default**: Single binary deployment with modular domain contexts and optional service extraction tooling (`syathir split`).
- **Security & Multi-Tenancy**: 100% `#![forbid(unsafe_code)]` across all 8 workspace crates, DNS-pinning SSRF protection (`resolve_safe_host`), PostgreSQL Row Level Security (RLS), generic N-scope transactions (`with_scope_transaction`), `syathir::security` primitives (magic-bytes upload validator, sandbox upload headers, HTML XSS escaper, `LoginThrottle`), fail-closed `RbacPolicy`, OAuth2 PKCE (`S256`) & `email_verified` verification, Passkey/WebAuthn & TOTP 2FA, audit trails, sliding-window rate limiting, atomic DB cache `pull`, presigned S3 upload/download URLs, and constant-time signed URLs.
- **Integrated Tooling, Macros & Runtime REPL**: Ergonomic procedural macros (`#[syathir::main]`, `#[syathir::job]`, `#[derive(ApiResource)]`), runtime feature flags & gradual rollouts (`syathir::feature` in `syathir-services`), declarative Schema DSL compiler (`.syathir`), auto-reload watcher (`syathir dev`), interactive console (`syathir repl`), reversible SQL migrations (`database/migrations/`), `RowExt` + O(1) `CursorPage` keyset pagination, safe `CsvBuilder`, persistent queues with `JobChain`, batches, unique job deduplication, and full CLI worker lifecycle flags (`--max-jobs`, `--max-time`, `--memory`, `--timeout`, `--drain-timeout`), maintenance mode (`syathir down` / `syathir up`), environment envelope encryption (`syathir env encrypt`), database fixtures & seeders with `Faker`, FormRequest DTO & `Password` rule validation, server-rendered views (`@extends`, `@if`/`@else`, `@foreach`), and Svelte 5 / Vue 3 / React (TypeScript) Inertia.js adapters.
- **Web APIs & Observability**: Interactive OpenAPI v3.1 documentation (`/docs` Scalar & Swagger UI + programmatic `OpenApiBuilder`), durable resumable workflows (`WorkflowRunner` with `step()` & `wait_for_signal()`), OpenTelemetry OTLP/HTTP JSON trace exporter (`OtlpConfig`), request inspection dashboard (`/__syathir/inspector`), end-to-end W3C `traceparent` & `X-Request-ID` distributed tracing, chunked streaming downloads (`get_stream`), Real-time Broadcast (SSE & WebSocket Hub), Prometheus metrics (`/metrics`), OAuth2 social auth (Google, GitHub & custom PKCE), and provider-agnostic webhook signature verification (Standard Webhooks, Stripe, GitHub, generic HMAC-SHA256 & SHA-512).

### Documentation Map

| Document | Purpose |
|---|---|
| **[GUIDE.md](docs/GUIDE.md)** | Start here — Complete framework walkthrough and standard happy path |
| **[CONVENTIONS.md](docs/CONVENTIONS.md)** | Directory layout, FormRequest validation, and coding standards |
| **[ARCHITECTURE.md](docs/ARCHITECTURE.md)** | Modular monolith paradigms, 8-crate map, bounded contexts, and service extraction |
| **[DATABASE.md](docs/DATABASE.md)** | Database drivers (PostgreSQL, SQLite, MySQL) and connection management |
| **[SCHEMA_SPEC.md](docs/SCHEMA_SPEC.md)** | Schema DSL syntax, compiler pipeline, error codes, and codegen contracts |
| **[ZERO_DOWNTIME.md](docs/ZERO_DOWNTIME.md)** | Zero-downtime deployment: Kiri (`libracoder/kiri`), Docker Compose, Pingora, Caddy, Traefik, HAProxy, and Kubernetes |
| **[SECURITY.md](SECURITY.md)** | Security architecture guarantees and vulnerability disclosure policy |
| **[CONTRIBUTING.md](CONTRIBUTING.md)** | Workspace development guide, coding standards, and release workflow |
| **[CHANGELOG.md](CHANGELOG.md)** | Version history and release notes |

### Quick Start

#### Scenario 1: Using the Syathir CLI Scaffolding
Install the CLI (`syathir` and `cargo-syathir`):
```bash
cargo install --path crates/syathir-cli
cargo syathir new myapp
cd myapp && cargo run
```
Or run directly via Cargo without global installation:
```bash
cargo run -p syathir-cli -- new myapp
cd myapp && cargo run
```

#### Scenario 2: Adding to an Existing Project
From crates.io:
```bash
cargo new myapp && cd myapp
cargo add syathir
```
From a local repository or monorepo:
```toml
[dependencies]
# Default: Full web stack (Axum, Auth, ORM, Queue, Cache, Storage, Mail, Search, etc.) without heavy external cloud SDKs
syathir = { path = "../syathir/crates/syathir" }

# Opt-in external cloud drivers individually (s3, smtp, redis, meilisearch, oauth, mysql):
# syathir = { path = "../syathir/crates/syathir", features = ["s3", "redis", "smtp"] }

# Or enable all cloud/production drivers at once (add "mysql" if targeting MySQL/MariaDB):
# syathir = { path = "../syathir/crates/syathir", features = ["full"] }

# Slim API preset (no View/Inertia/reqwest/TLS — fastest compile):
# syathir = { path = "../syathir/crates/syathir", default-features = false, features = ["api-slim"] }

# Minimal build (ORM + PostgreSQL/SQLite + Macros + Validation + Module):
# syathir = { path = "../syathir/crates/syathir", default-features = false, features = ["minimal"] }
```

### Application Code Example (`src/main.rs`)

```rust
use syathir::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("products")]
struct Product {
    #[pk]
    #[serde(default)]
    id: i64,
    sku: String,
    name: String,
    price: i64,
}

struct ProductController;

#[syathir::controller("/products")]
impl ProductController {
    #[get("/")]
    async fn index(db: Db, Query(q): Query<PaginationParams>) -> ApiResult<Page<Product>> {
        ok(Product::query(&db).order_desc("id").paginate(q.page, q.per_page).await?)
    }

    #[post("/")]
    async fn store(db: Db, Json(p): Json<Product>) -> CreatedResult {
        created(json!({ "id": p.insert(&db).await? }))
    }
}

#[syathir::main]
async fn main() -> Result<()> {
    let routes = RouteGroup::prefix("/api/v1")
        .merge(ProductController::routes())
        .auto_crud_searchable::<Product>("/catalog", &["sku", "name"]);

    syathir::run(routes).await
}
```

### Usage & License
This framework is maintained primarily for personal/internal production projects and shared openly under the **[MIT License](LICENSE)**. You are free to use, modify, fork, and deploy it in personal or commercial projects.

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### Gambaran Umum
**Syathir** adalah **framework web modular berbasis Rust** yang dibangun di atas **Axum 0.8**, **Tokio**, dan **pure `sqlx 0.8`**. Syathir menggabungkan kemudahan penulisan yang ekspresif dan batteries-included (`#[derive(Record)]`, `RouteGroup`, `#[syathir::controller]`, `Schema::create`, `.auto_crud::<T>()`) dengan keamanan tipe kompilasi dan kecepatan single-binary Rust.

> **Dibuat untuk Pemakaian Pribadi, Terbuka untuk Siapa Saja (MIT)** — Syathir dikembangkan dan dipakai langsung di aplikasi produksi pribadi/internal saya (termasuk sistem ERP & aplikasi web), sehingga desain API-nya fokus pada kebutuhan nyata di lapangan. Proyek ini dibuka penuh dengan lisensi **[MIT](LICENSE)** — siapa pun bebas memakai, belajar, mem-fork, maupun membangun aplikasi produksi dengannya!

Keunggulan utama Syathir `v2.5.0`:
- **Axum 0.8, Tokio & Pure `sqlx 0.8` Native ORM**: ActiveRecord `#[derive(Record)]`, `ModelQuery`, `QueryBuilder`, `DbExec` menyatu untuk `&Db` & `&Tx`, relasi (`has_many`/`has_one`/`belongs_to`/`belongs_to_many`), `preload_*` anti N+1, `insert_many`, `upsert`, `for_update`, `increment`/`decrement`, `sum`/`avg`/`min`/`max`/`having`, `where_group`, `where_date_range`, `simple_paginate`, `cursor_paginate` O(1) dengan hard-cap `MAX_PER_PAGE = 100`, `.search()`, `.where_starts_with()`, `.where_fulltext()` + `ts_rank`, accessor ringkas `RowExt` (`row.s`/`row.i`/`row.f`/`row.b`), serta migrasi Rust `Schema::create` & `RustMigrator`.
- **Routing & Handler Ringkas**: `RouteGroup::prefix("/api/v1")`, `define_module!`, `define_routes!` compile-time, `#[syathir::controller("/products")]`, 1-baris `.auto_crud::<T>` & `.auto_crud_searchable::<T>`, `syathir::run(routes)` 3 baris, dan extractor langsung di handler (`db: Db`, `cache: Cache`, `auth: Auth`, `Authorized<P>`, `mail: Mail`, `storage: Storage`, `events: EventBus`, `search: Search`, `notifier: Notifier`, `features: FeatureManager`, `locale: Locale`, `req_id: RequestId`).
- **Monolit Modular Default**: Deployment satu file binary dengan batasan domain yang modular dan utilitas ekstraksi service (`syathir split`).
- **Keamanan & Multi-Tenancy**: 100% `#![forbid(unsafe_code)]` di seluruh 8 crate workspace, proteksi SSRF DNS-pinning (`resolve_safe_host`), PostgreSQL Row Level Security (RLS), transaksi dengan N-scope generik (`with_scope_transaction`), `syathir::security` (validasi upload magic-bytes, sandbox upload headers, `escape_html`, `LoginThrottle`), `RbacPolicy` fail-closed, OAuth2 PKCE (`S256`) + verifikasi `email_verified`, Passkey/WebAuthn & 2FA TOTP, jejak audit, rate limiting sliding-window, `pull` cache DB atomik, presigned URL upload/download S3, dan signed URLs constant-time.
- **Tooling Terpadu, Macro & Runtime REPL**: Procedural macro ergonomis (`#[syathir::main]`, `#[syathir::job]`, `#[derive(ApiResource)]`), feature flags & rollout bertahap (`syathir::feature` di `syathir-services`), kompilator Schema DSL (`.syathir`), auto-reload watcher (`syathir dev`), konsol interaktif (`syathir repl`), migrasi SQL yang dapat di-rollback (`database/migrations/`), `RowExt` + pagination keyset O(1) `CursorPage`, `CsvBuilder` aman, antrean dengan `JobChain`, batch, deduplikasi job unik, serta flag siklus hidup worker penuh (`--max-jobs`, `--max-time`, `--memory`, `--timeout`, `--drain-timeout`), mode pemeliharaan (`syathir down` / `syathir up`), enkripsi amplop env (`syathir env encrypt`), seeder & fixtures database dengan `Faker`, validasi FormRequest DTO & aturan `Password`, template view (`@extends`, `@if`/`@else`, `@foreach`), serta adapter Inertia.js untuk Svelte 5, Vue 3, dan React (TypeScript).
- **Ekosistem API & Observabilitas**: Dokumentasi interaktif OpenAPI v3.1 (`/docs` Scalar & Swagger UI + `OpenApiBuilder` terprogram), durable resumable workflows (`WorkflowRunner` dengan `step()` & `wait_for_signal()`), exporter trace OpenTelemetry OTLP/HTTP JSON (`OtlpConfig`), dashboard inspeksi request Inspector (`/__syathir/inspector`), W3C `traceparent` & `X-Request-ID`, download streaming chunked (`get_stream`), Broadcast Real-Time (SSE & WebSocket Hub), metrik Prometheus (`/metrics`), OAuth2 (Google, GitHub & custom PKCE), serta verifikasi webhook signature generik (Standard Webhooks, Stripe, GitHub, HMAC-SHA256 & SHA-512).

### Peta Dokumentasi

| Dokumen | Tujuan / Deskripsi |
|---|---|
| **[GUIDE.md](docs/GUIDE.md)** | Mulai di sini — Panduan lengkap framework dan alur kerja standar (*happy path*) |
| **[CONVENTIONS.md](docs/CONVENTIONS.md)** | Tata letak direktori, validasi FormRequest, dan standar penulisan kode |
| **[ARCHITECTURE.md](docs/ARCHITECTURE.md)** | Paradigma arsitektur monolit modular, peta 8 crate, batasan domain, dan ekstraksi service |
| **[DATABASE.md](docs/DATABASE.md)** | Driver database (PostgreSQL, SQLite, MySQL) dan manajemen koneksi pool |
| **[SCHEMA_SPEC.md](docs/SCHEMA_SPEC.md)** | Sintaks Schema DSL, pipeline kompilator, kode error, dan kontrak codegen |
| **[ZERO_DOWNTIME.md](docs/ZERO_DOWNTIME.md)** | Panduan deployment tanpa downtime: Kiri (`libracoder/kiri`), Docker Compose, Pingora, Caddy, Traefik, HAProxy, dan Kubernetes |
| **[SECURITY.md](SECURITY.md)** | Jaminan arsitektur keamanan dan kebijakan pelaporan celah keamanan |
| **[CONTRIBUTING.md](CONTRIBUTING.md)** | Panduan pengembangan workspace, standar kode, dan alur rilis |
| **[CHANGELOG.md](CHANGELOG.md)** | Riwayat versi dan catatan rilis |

### Panduan Cepat

#### Skenario 1: Menggunakan CLI Scaffolding
Pasang CLI (`syathir` dan `cargo-syathir`):
```bash
cargo install --path crates/syathir-cli
cargo syathir new myapp
cd myapp && cargo run
```
Atau jalankan langsung melalui Cargo tanpa instalasi global:
```bash
cargo run -p syathir-cli -- new myapp
cd myapp && cargo run
```

#### Skenario 2: Menambahkan ke Proyek yang Sudah Ada
Dari crates.io:
```bash
cargo new myapp && cd myapp
cargo add syathir
```
Dari repositori lokal atau monorepo:
```toml
[dependencies]
# Default: Full web stack (Axum, Auth, ORM, Queue, Cache, Storage, Mail, Search, dll.) tanpa SDK cloud eksternal berat
syathir = { path = "../syathir/crates/syathir" }

# Aktifkan driver cloud eksternal sesuai kebutuhan (s3, smtp, redis, meilisearch, oauth, mysql):
# syathir = { path = "../syathir/crates/syathir", features = ["s3", "redis", "smtp"] }

# Atau aktifkan seluruh driver cloud/produksi sekaligus (tambahkan "mysql" jika pakai MySQL/MariaDB):
# syathir = { path = "../syathir/crates/syathir", features = ["full"] }

# Preset API ramping (tanpa View/Inertia/reqwest/TLS — compile paling cepat):
# syathir = { path = "../syathir/crates/syathir", default-features = false, features = ["api-slim"] }

# Build minimalis (ORM + PostgreSQL/SQLite + Macros + Validation + Module):
# syathir = { path = "../syathir/crates/syathir", default-features = false, features = ["minimal"] }
```

### Contoh Kode Aplikasi (`src/main.rs`)

```rust
use syathir::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("products")]
struct Product {
    #[pk]
    #[serde(default)]
    id: i64,
    sku: String,
    name: String,
    price: i64,
}

struct ProductController;

#[syathir::controller("/products")]
impl ProductController {
    #[get("/")]
    async fn index(db: Db, Query(q): Query<PaginationParams>) -> ApiResult<Page<Product>> {
        ok(Product::query(&db).order_desc("id").paginate(q.page, q.per_page).await?)
    }

    #[post("/")]
    async fn store(db: Db, Json(p): Json<Product>) -> CreatedResult {
        created(json!({ "id": p.insert(&db).await? }))
    }
}

#[syathir::main]
async fn main() -> Result<()> {
    let routes = RouteGroup::prefix("/api/v1")
        .merge(ProductController::routes())
        .auto_crud_searchable::<Product>("/catalog", &["sku", "name"]);

    syathir::run(routes).await
}
```

### Pemakaian & Lisensi
Framework ini dirawat utamanya untuk kebutuhan proyek produksi pribadi/internal, namun dibuka bebas di bawah lisensi **[MIT](LICENSE)**. Siapa pun boleh memakai, memodifikasi, mem-fork, maupun menggunakannya untuk proyek pribadi maupun komersial.
