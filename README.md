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
- **Security & Multi-Tenancy**: PostgreSQL Row Level Security (RLS) integration, multi-tenant scoped transactions, TOTP two-factor authentication, audit trails, sliding-window rate limiting, token & session management, and signed URLs.
- **Integrated Tooling & Runtime REPL**: Declarative Schema DSL compiler (`.syathir`), interactive console (`syathir tinker`), reversible SQL migrations, persistent queues with unique job deduplication, worker lifecycle limits (`max-jobs`, `max-time`, `memory`), backlog monitoring and pruning (`syathir work`, `syathir queue:restart`, `syathir queue:pause`, `syathir queue:resume`, `syathir queue:monitor`, `syathir queue:prune`, `syathir queue:retry`), maintenance mode (`syathir down` / `syathir up`), environment envelope encryption (`syathir env:encrypt`), database fixtures & seeders with `Faker`, FormRequest DTO validation, and Svelte 5 / Vue 3 / React (TypeScript) Inertia.js adapters.
- **Web APIs & Observability**: Interactive OpenAPI documentation (`/docs`), request inspection dashboard (`/telescope`), end-to-end `X-Request-ID` distributed tracing middleware, chunked streaming downloads (`get_stream`), Real-time Broadcast (SSE & WebSocket Hub), Prometheus metrics (`/metrics`), Socialite OAuth2, and webhook signature verification (Stripe, GitHub, Midtrans).

### Documentation Map

| Document | Purpose |
|---|---|
| **[GUIDE.md](docs/GUIDE.md)** | Start here — Complete framework walkthrough and standard happy path |
| **[CONVENTIONS.md](docs/CONVENTIONS.md)** | Directory layout, FormRequest validation, and coding standards |
| **[ARCHITECTURE.md](docs/ARCHITECTURE.md)** | Modular monolith paradigms, bounded contexts, and service extraction |
| **[DATABASE.md](docs/DATABASE.md)** | Database drivers (PostgreSQL, SQLite, MySQL) and connection management |
| **[SCHEMA_SPEC.md](docs/SCHEMA_SPEC.md)** | Schema DSL syntax, compiler pipeline, error codes, and codegen contracts |
| **[ZERO_DOWNTIME.md](docs/ZERO_DOWNTIME.md)** | Zero-downtime deployment: Docker Compose, Pingora, Caddy, Traefik, HAProxy, and Kubernetes |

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
# Default: Full web stack (Axum, Auth, ORM, Queue, Cache, Storage, Mail, Scout, etc.) without heavy external cloud SDKs
syathir = { path = "../syathir/crates/syathir" }

# Opt-in external cloud drivers individually (s3, smtp, redis, meilisearch, socialite, mysql):
# syathir = { path = "../syathir/crates/syathir", features = ["s3", "redis", "smtp"] }

# Or enable all external drivers at once:
# syathir = { path = "../syathir/crates/syathir", features = ["full"] }

# Minimal build (HTTP only, omitting DB, Mail, and Queue):
# syathir = { path = "../syathir/crates/syathir", default-features = false, features = ["http"] }
```

### Application Code Example (`src/main.rs`)

```rust
use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let auth = Auth::memory_user("dev@localhost", "Dev", "password");

    App::new()
        .route("/", get(|| async { Json(serde_json::json!({ "status": "ok" })) }))
        .with_auth(auth)   // Mounts POST /auth/login · GET /auth/me · POST /auth/logout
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
- **Keamanan & Multi-Tenancy**: Integrasi PostgreSQL Row Level Security (RLS), transaksi dengan scope tenant, autentikasi 2FA TOTP, pencatatan jejak audit, rate limiting sliding-window, manajemen sesi & token, dan signed URLs.
- **Tooling Terpadu & Runtime REPL**: Kompilator deklaratif Schema DSL (`.syathir`), konsol interaktif (`syathir tinker`), migrasi SQL yang dapat di-rollback, antrean dengan sinyal operasional & Dead-Letter Queue (`syathir work`, `syathir queue:restart`, `syathir queue:pause`, `syathir queue:resume`, `syathir queue:retry`), mode pemeliharaan (`syathir down` / `syathir up`), enkripsi amplop env (`syathir env:encrypt`), seeder & fixtures database dengan `Faker`, validasi FormRequest DTO, serta adapter protokol Inertia.js untuk Svelte 5, Vue 3, dan React (TypeScript).
- **Ekosistem API & Observabilitas**: Dokumentasi interaktif bawaan (`/docs`), dashboard inspeksi request Telescope (`/telescope`), download streaming chunked (`get_stream`), Broadcast Real-Time (SSE & WebSocket Hub), metrik Prometheus (`/metrics`), Socialite OAuth2, serta verifikasi webhook signature (Stripe, GitHub, Midtrans).

### Peta Dokumentasi

| Dokumen | Tujuan / Deskripsi |
|---|---|
| **[GUIDE.md](docs/GUIDE.md)** | Mulai di sini — Panduan lengkap framework dan alur kerja standar (*happy path*) |
| **[CONVENTIONS.md](docs/CONVENTIONS.md)** | Tata letak direktori, validasi FormRequest, dan standar penulisan kode |
| **[ARCHITECTURE.md](docs/ARCHITECTURE.md)** | Paradigma arsitektur monolit modular, batasan domain, dan ekstraksi service |
| **[DATABASE.md](docs/DATABASE.md)** | Driver database (PostgreSQL, SQLite, MySQL) dan manajemen koneksi pool |
| **[SCHEMA_SPEC.md](docs/SCHEMA_SPEC.md)** | Sintaks Schema DSL, pipeline kompilator, kode error, dan kontrak codegen |
| **[ZERO_DOWNTIME.md](docs/ZERO_DOWNTIME.md)** | Panduan deployment tanpa downtime: Docker Compose, Pingora, Caddy, Traefik, HAProxy, dan Kubernetes |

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
# Default: Full web stack (Axum, Auth, ORM, Queue, Cache, Storage, Mail, Scout, dll.) tanpa SDK cloud eksternal berat
syathir = { path = "../syathir/crates/syathir" }

# Aktifkan driver cloud eksternal sesuai kebutuhan (s3, smtp, redis, meilisearch, socialite, mysql):
# syathir = { path = "../syathir/crates/syathir", features = ["s3", "redis", "smtp"] }

# Atau aktifkan seluruh driver eksternal sekaligus:
# syathir = { path = "../syathir/crates/syathir", features = ["full"] }

# Build minimalis (hanya HTTP tanpa DB, Mail, dan Queue):
# syathir = { path = "../syathir/crates/syathir", default-features = false, features = ["http"] }
```

### Contoh Kode Aplikasi (`src/main.rs`)

```rust
use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let auth = Auth::memory_user("dev@localhost", "Dev", "password");

    App::new()
        .route("/", get(|| async { Json(serde_json::json!({ "status": "ok" })) }))
        .with_auth(auth)   // Memasang POST /auth/login · GET /auth/me · POST /auth/logout
        .serve()
        .await
}
```


### Lisensi
[MIT](LICENSE)
