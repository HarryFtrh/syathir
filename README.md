# Syathir — Modular Web Framework for Rust (Axum)

<p align="center">
  <strong>Precision in motion.</strong><br>
  An opinionated, high-performance modular web application framework for Rust on Axum.<br>
  <em>Framework aplikasi web modular berbasis Rust dan Axum dengan konvensi terstruktur dan presisi tinggi.</em>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/rust-1.75%2B-orange.svg" alt="Rust Version" />
  <img src="https://img.shields.io/badge/engine-axum--0.8-blueviolet.svg" alt="Axum 0.8" />
  <img src="https://img.shields.io/badge/database-PostgreSQL%20%7C%20SQLite-blue.svg" alt="Database Support" />
  <img src="https://img.shields.io/badge/license-MIT-green.svg" alt="License" />
</p>

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### Overview
**Syathir** is a modular **Rust web framework** built on top of **Axum** and **Tokio**. It provides structured conventions for building maintainable, high-concurrency backend applications following a **Modular Monolith First** architecture.

With Syathir, you get a unified developer experience:
- **Built on Axum & Tokio**: Asynchronous HTTP handling with compile-time type safety.
- **Modular Monolith by Default**: Single binary deployment with modular domain contexts and optional service extraction tooling (`syathir split`).
- **Security & Multi-Tenancy**: 100% `#![forbid(unsafe_code)]` across all 24 workspace crates, PostgreSQL Row Level Security (RLS) integration, generic N-scope transactions (`with_scope_transaction`), `syathir::security` primitives (magic-bytes upload validator, sandbox upload headers, HTML XSS escaper, `LoginThrottle`), configurable `RbacPolicy`, Passkey/WebAuthn & TOTP two-factor authentication, audit trails, sliding-window rate limiting, token & session management, presigned S3 upload/download URLs, and constant-time signed URLs.
- **Integrated Tooling, Macros & Runtime REPL**: Ergonomic procedural macros (`#[syathir::main]`, `#[syathir::job]`, `#[derive(ApiResource)]`), runtime feature flags & gradual rollouts (`syathir-feature`), declarative Schema DSL compiler (`.syathir`), auto-reload watcher (`syathir dev`), interactive console (`syathir repl`), reversible SQL migrations (`database/migrations/`), `RowExt` + O(1) `CursorPage` keyset pagination, safe `CsvBuilder`, persistent queues with `JobChain`, batches, unique job deduplication, and full CLI worker lifecycle flags (`--max-jobs`, `--max-time`, `--memory`, `--timeout`, `--drain-timeout`), maintenance mode (`syathir down` / `syathir up`), environment envelope encryption (`syathir env:encrypt`), database fixtures & seeders with `Faker`, FormRequest DTO & `Password` rule validation, server-rendered views (`@extends`, `@if`/`@else`, `@foreach`), and Svelte 5 / Vue 3 / React (TypeScript) Inertia.js adapters.
- **Web APIs & Observability**: Interactive OpenAPI v3.1 documentation (`/docs` Scalar & Swagger UI + programmatic `OpenApiBuilder`), OpenTelemetry OTLP/HTTP JSON trace exporter (`OtlpConfig`), request inspection dashboard (`/__syathir/inspector`), end-to-end W3C `traceparent` & `X-Request-ID` distributed tracing, chunked streaming downloads (`get_stream`), Real-time Broadcast (SSE & WebSocket Hub), Prometheus metrics (`/metrics`), OAuth2 social auth (Google & GitHub), and webhook signature verification (Stripe, GitHub, Midtrans).

### Documentation Map

| Document | Purpose |
|---|---|
| **[GUIDE.md](docs/GUIDE.md)** | Start here — Complete framework walkthrough and standard happy path |
| **[CONVENTIONS.md](docs/CONVENTIONS.md)** | Directory layout, FormRequest validation, and coding standards |
| **[ARCHITECTURE.md](docs/ARCHITECTURE.md)** | Modular monolith paradigms, 24-crate map, bounded contexts, and service extraction |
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

# Minimal build (HTTP only, omitting DB, Mail, and Queue):
# syathir = { path = "../syathir/crates/syathir", default-features = false, features = ["http"] }
```

### Application Code Example (`src/main.rs`)

```rust
use syathir::prelude::*;

#[syathir::main]
async fn main() -> Result<()> {
    // Auto-wires .env, DB, Cache, Queue, Rate Limiter, Scheduler, and DB-backed Auth
    // (DatabaseUserProvider + DatabaseTokenStore when DATABASE_URL is set).
    syathir::boot()
        .await?
        .route("/api/profile", get(|AuthUser(user): AuthUser| async move {
            Json(serde_json::json!({ "id": user.id, "email": user.email, "name": user.name }))
        }))
        .serve()
        .await
}
```


### License
[MIT](LICENSE)

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### Gambaran Umum
**Syathir** adalah **framework web modular berbasis Rust** yang dibangun di atas **Axum** dan **Tokio**. Syathir menyediakan konvensi terstruktur untuk membangun aplikasi backend dengan performa tinggi menggunakan pendekatan **Modular Monolith First**.

Keunggulan utama Syathir:
- **Dibangun di atas Axum & Tokio**: Penanganan HTTP asynchronous dengan keamanan tipe pada saat kompilasi (*compile-time type safety*).
- **Monolit Modular Default**: Deployment satu file binary dengan batasan domain yang modular dan utilitas ekstraksi service (`syathir split`).
- **Keamanan & Multi-Tenancy**: 100% `#![forbid(unsafe_code)]` di seluruh 24 crate workspace, integrasi PostgreSQL Row Level Security (RLS), transaksi dengan N-scope generik (`with_scope_transaction`), `syathir::security` (validasi upload magic-bytes, sandbox upload headers, `escape_html`, `LoginThrottle`), `RbacPolicy` yang dapat dikonfigurasi, autentikasi Passkey/WebAuthn & 2FA TOTP, jejak audit, rate limiting sliding-window, presigned URL upload/download S3, dan signed URLs constant-time.
- **Tooling Terpadu, Macro & Runtime REPL**: Procedural macro ergonomis (`#[syathir::main]`, `#[syathir::job]`, `#[derive(ApiResource)]`), feature flags & rollout bertahap (`syathir-feature`), kompilator Schema DSL (`.syathir`), auto-reload watcher (`syathir dev`), konsol interaktif (`syathir repl`), migrasi SQL yang dapat di-rollback (`database/migrations/`), `RowExt` + pagination keyset O(1) `CursorPage`, `CsvBuilder` aman, antrean dengan `JobChain`, batch, deduplikasi job unik, serta flag siklus hidup worker penuh (`--max-jobs`, `--max-time`, `--memory`, `--timeout`, `--drain-timeout`), mode pemeliharaan (`syathir down` / `syathir up`), enkripsi amplop env (`syathir env:encrypt`), seeder & fixtures database dengan `Faker`, validasi FormRequest DTO & aturan `Password`, template view (`@extends`, `@if`/`@else`, `@foreach`), serta adapter Inertia.js untuk Svelte 5, Vue 3, dan React (TypeScript).
- **Ekosistem API & Observabilitas**: Dokumentasi interaktif OpenAPI v3.1 (`/docs` Scalar & Swagger UI + `OpenApiBuilder` terprogram), exporter trace OpenTelemetry OTLP/HTTP JSON (`OtlpConfig`), dashboard inspeksi request Inspector (`/__syathir/inspector`), W3C `traceparent` & `X-Request-ID`, download streaming chunked (`get_stream`), Broadcast Real-Time (SSE & WebSocket Hub), metrik Prometheus (`/metrics`), OAuth2 (Google & GitHub), serta verifikasi webhook signature (Stripe, GitHub, Midtrans).

### Peta Dokumentasi

| Dokumen | Tujuan / Deskripsi |
|---|---|
| **[GUIDE.md](docs/GUIDE.md)** | Mulai di sini — Panduan lengkap framework dan alur kerja standar (*happy path*) |
| **[CONVENTIONS.md](docs/CONVENTIONS.md)** | Tata letak direktori, validasi FormRequest, dan standar penulisan kode |
| **[ARCHITECTURE.md](docs/ARCHITECTURE.md)** | Paradigma arsitektur monolit modular, peta 24 crate, batasan domain, dan ekstraksi service |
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

# Build minimalis (hanya HTTP tanpa DB, Mail, dan Queue):
# syathir = { path = "../syathir/crates/syathir", default-features = false, features = ["http"] }
```

### Contoh Kode Aplikasi (`src/main.rs`)

```rust
use syathir::prelude::*;

#[syathir::main]
async fn main() -> Result<()> {
    // Otomatis memasang .env, DB, Cache, Queue, Rate Limiter, Scheduler, dan Auth berbasis DB
    // (DatabaseUserProvider + DatabaseTokenStore saat DATABASE_URL dikonfigurasi).
    syathir::boot()
        .await?
        .route("/api/profile", get(|AuthUser(user): AuthUser| async move {
            Json(serde_json::json!({ "id": user.id, "email": user.email, "name": user.name }))
        }))
        .serve()
        .await
}
```


### Lisensi
[MIT](LICENSE)
