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
**Syathir** is an enterprise-ready, opinionated **Rust web framework** built on top of **Axum** and **Tokio**. It enables engineering teams to build maintainable, high-concurrency backend services following the **Modular Monolith First** architecture.

With Syathir, you get a unified developer experience:
- **Rust Web Framework on Axum**: Native asynchronous performance with zero-cost abstractions.
- **Modular Monolith by Default**: Single binary deployment, strict in-memory domain boundaries, and painless extraction to microservices (`syathir split`).
- **Enterprise Security & Compliance**: PostgreSQL Fail-Closed Row Level Security (RLS), multi-tenant isolation, RFC 6238 TOTP 2FA, immutable `AuditLogger` compliance trails, sliding-window rate limiting, distributed `DatabaseTokenStore` session management, and tamper-resistant signed URLs.
- **Integrated Tooling & Runtime REPL**: Declarative Schema DSL compiler (`.syathir`), interactive console (`syathir tinker`), reversible SQL migrations, Transactional Outbox queues, multi-worker concurrency pool (`syathir work -c N`), Dead-Letter Queue operational suite (`syathir queue:stats/failed/retry/flush`), deterministic lock-free `Faker` database seeder, split FormRequest DTOs, and full-stack Svelte 5 (default), Vue 3, & React (TypeScript TSX) Inertia.js protocol adapters.
- **Modern Web APIs & Observability**: Built-in interactive **Scalar** & **Swagger UI** (`/docs`), Telescope request inspection dashboard (`/telescope`), zero-copy streaming downloads (`get_stream`), multi-channel Real-time Broadcast (SSE & WebSocket Hub), Prometheus OpenMetrics (`/metrics`), Cloudflare Pingora Edge Gateway profile, Socialite OAuth2 (Google & GitHub), and anti-replay Webhook Verifier (Stripe, GitHub, Midtrans).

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
**Syathir** adalah **framework web modular berbasis Rust** siap produksi yang dibangun di atas **Axum** dan **Tokio**. Syathir dirancang untuk tim rekayasa perangkat lunak yang ingin membangun layanan backend berskala enterprise dengan performa tinggi menggunakan arsitektur **Modular Monolith First**.

Keunggulan utama Syathir:
- **Rust Web Framework di atas Axum**: Kecepatan asynchronous native dengan *zero-cost abstractions*.
- **Monolit Modular Default**: Satu file binary deployment, batasan domain in-process yang terisolasi ketat, serta kemudahan ekstraksi microservice saat dibutuhkan (`syathir split`).
- **Keamanan & Kepatuhan Enterprise**: PostgreSQL Fail-Closed Row Level Security (RLS), isolasi multi-tenant/multi-branch, TOTP 2FA (RFC 6238), jejak audit kepatuhan `AuditLogger`, rate limiting anti-IP spoofing, manajemen sesi terdistribusi `DatabaseTokenStore`, dan URL bertanda tangan (signed URLs).
- **Tooling Terpadu & Runtime REPL**: Kompilator deklaratif Schema DSL (`.syathir`), konsol interaktif (`syathir tinker`), migrasi SQL yang dapat di-rollback, antrean Transactional Outbox, concurrency pool worker (`syathir work -c N`), suite manajemen Dead-Letter Queue (`syathir queue:stats/failed/retry/flush`), database seeder dengan mock data generator lock-free `Faker`, DTO FormRequest terpisah (Create & Update), dan adapter protokol full-stack Svelte 5 (default), Vue 3, & React (TypeScript TSX) Inertia.js.
- **Ekosistem API Modern & Observabilitas**: Dokumentasi interaktif bawaan **Scalar** & **Swagger UI** (`/docs`), dashboard inspeksi request Telescope (`/telescope`), download streaming zero-copy (`get_stream`), Real-Time Multi-Channel Broadcast (SSE & WebSocket Hub), metrik OpenMetrics Prometheus (`/metrics`), Cloudflare Pingora Edge Gateway (100% Rust), Socialite OAuth2 (Google & GitHub), serta verifikasi Webhook anti-replay (Stripe, GitHub, Midtrans).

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
