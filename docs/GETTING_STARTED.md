# Getting Started with Syathir v3.2.0

[English](#english) | [Bahasa Indonesia](#bahasa-indonesia)

---

## English

### 1. Prerequisites & Installation

- **Rust**: 1.94+ (edition 2021)
- **Database**: PostgreSQL 15+ (default; SQLite & MySQL are opt-in)
- **Node.js**: 20+ (only if using Inertia frontend: Vue 3 / Svelte 5 / React 19)

Install the `syathir` CLI:

```bash
cargo install --path crates/syathir-cli
syathir --version
```

### 2. Create a New Application

```bash
# 1. Inertia lightweight (default: Vue 3 + Inertia + PostgreSQL + modular + auto git init)
syathir new my_app
syathir new my_app --frontend svelte
syathir new my_app --frontend react

# 2. Inertia + selective Vexa UI (pulls Vexa styles/ + 65 V* components + Tailwind v4 into web/)
syathir new my_app --frontend vue --vexa-ui
syathir new my_app --frontend svelte --vexa-ui

# 3. Monorepo: pure API Rust backend + full Vexa SPA in web/ (no Inertia)
syathir new my_app --frontend vexa-vue
syathir new my_app --frontend vexa-svelte

# 4. Headless API only (for separate frontend/mobile repos using Axios, fetch, or vexaClient)
syathir new my_app --api

# Interactive wizard
syathir new --interactive
```

Run your app in development (hot-reload Rust + Vite):

```bash
cd my_app
syathir db setup          # runs migrations + seeders (.env is pre-generated with CSPRNG secrets)
syathir dev               # add --with-worker to also run queue worker
```

Check environment & security hygiene (including `cargo audit` CVE scan & `.env` `.gitignore` check):

```bash
syathir doctor
```

### 3. Project Structure

```text
my_app/
├── Cargo.toml
├── config/
│   └── default.toml          # Layered defaults (overridden by config/{APP_ENV}.toml and .env)
├── .env                      # Local secrets (gitignored)
├── schema.syathir            # Declarative schema for codegen & drift checks
├── db/
│   ├── migrations/           # Rust Blueprint YYYY_MM_DD_HHMMSS_*.rs + mod.rs (or opt-in --sql)
│   └── seeders/              # Laravel-style Rust Seeders (`database_seeder.rs` + `mod.rs`) or opt-in `.sql`
├── web/                      # Inertia pages (`web/pages/`) OR full Vexa SPA (`--frontend vexa-*`)
└── src/
    ├── main.rs               # Boot & serve
    └── modules/              # Modular monolith domain slices (routes, controller, service, model)
```

### 4. Booting an App (`src/main.rs`)

```rust
use syathir::prelude::*;

#[syathir::main]
async fn main() -> syathir::Result<()> {
    // Loads config/default.toml -> config/{APP_ENV}.toml -> .env / OS env (env always wins)
    let config = AppConfig::load_layered(".")?;

    let app = syathir::boot_with_config(config)
        .await?
        .merge(routes());

    app.serve().await
}
```

Or shortest zero-config boot from `.env` / OS environment:

```rust
use syathir::prelude::*;

#[syathir::main]
async fn main() -> syathir::Result<()> {
    syathir::run(routes()).await
}
```

### 5. Layered Configuration (`config/default.toml` + `.env`)

Syathir resolves configuration in strict precedence order (highest wins):
1. **OS environment variables** & **`.env`**
2. **`config/{APP_ENV}.toml`** (e.g. `config/production.toml`)
3. **`config/default.toml`**

```toml
# config/default.toml
[server]
name = "My App"
env = "local"
host = "127.0.0.1"
port = 8000

[database]
max_connections = 10
auto_ensure_tables = true

[security]
csrf_cookie_name = "_syathir_csrf"
csrf_header_name = "csrf-token"
```

> **Production Safety:** When `APP_ENV=production`, `DB_AUTO_ENSURE_TABLES` defaults to `false`. Always run `syathir db init-system` and `syathir db migrate` in production.

### 6. Cargo Feature Flags (Batteries-Included Default + Driver Opt-In)

Syathir v3.2 ships **batteries-included by default** (`syathir = "3.2.0"`): HTTP, Postgres ORM, Auth/RBAC, Services (Cache, Limiter, Queue, Schedule, Event, Storage + `ImageEditor`, Mail, Notify, Search, Feature Flags), Documents (PDF, CSV/XLSX Import, QR/Barcode), Telemetry, Validation, and Macros.

Add only the external drivers or optional heavy subsystems your app actually needs:

| Category | Features |
|---|---|
| **Default** | `default` (`postgres`, `auth`, `services`, `documents`, `http-client`, `validation`, `telemetry`, `macros`) |
| **Database Drivers** | `postgres` (default), `sqlite`, `mysql`, `clickhouse` |
| **External Drivers** | `redis`, `s3`, `smtp`, `meilisearch`, `opensearch`, `elasticsearch` |
| **Frontend & Observability** | `inertia` (includes `view`), `ssr`, `otlp` |
| **Auth Extras** | `oauth`, `passkey` |
| **Testing & Kitchen-Sink** | `testing` (dev-dependencies), `full` (all drivers + testing) |

For a bare microservice without auth/services, use `default-features = false, features = ["postgres"]`.

Example `Cargo.toml`:

```toml
[dependencies]
# API / ERP with Redis, S3/R2, and SMTP:
syathir = { version = "3.2.0", features = ["redis", "s3", "smtp"] }

[dev-dependencies]
syathir = { version = "3.2.0", features = ["testing", "sqlite"] }
```

---

## Bahasa Indonesia

### 1. Prasyarat & Instalasi

- **Rust**: 1.94+ (edition 2021)
- **Database**: PostgreSQL 15+ (default; SQLite & MySQL bersifat opt-in)
- **Node.js**: 20+ (hanya jika pakai frontend Inertia: Vue 3 / Svelte 5 / React 19)

Install CLI `syathir`:

```bash
cargo install --path crates/syathir-cli
syathir --version
```

### 2. Membuat Aplikasi Baru

```bash
# 1. Inertia ringan (default: Vue 3 + Inertia + PostgreSQL + struktur modular + auto git init)
syathir new my_app
syathir new my_app --frontend svelte
syathir new my_app --frontend react

# 2. Inertia + selective pull Vexa UI (styles/ + 65 komponen V* + Tailwind v4 ke web/)
syathir new my_app --frontend vue --vexa-ui
syathir new my_app --frontend svelte --vexa-ui

# 3. Monorepo: backend pure API + Vexa SPA utuh di web/ (tanpa Inertia)
syathir new my_app --frontend vexa-vue
syathir new my_app --frontend vexa-svelte

# 4. Headless API saja (untuk repo frontend/mobile terpisah pakai Axios, fetch, atau vexaClient)
syathir new my_app --api

# Wizard interaktif
syathir new --interactive
```

Jalankan mode development (auto-reload Rust + Vite):

```bash
cd my_app
syathir db setup          # jalankan migrasi + seeder (.env sudah otomatis dibuat dengan secret CSPRNG)
syathir dev               # tambah --with-worker untuk menjalankan queue worker sekaligus
```

Cek kesehatan environment & keamanan (termasuk scan CVE `cargo audit` & cek `.gitignore` `.env`):

```bash
syathir doctor
```

### 3. Struktur Folder Project

```text
my_app/
├── Cargo.toml
├── config/
│   └── default.toml          # Default berlapis (ditimpa config/{APP_ENV}.toml dan .env)
├── .env                      # Secret lokal (wajib di .gitignore)
├── schema.syathir            # Schema deklaratif untuk codegen & cek drift DB
├── db/
│   ├── migrations/           # Rust Blueprint YYYY_MM_DD_HHMMSS_*.rs + mod.rs (atau opt-in --sql)
│   └── seeders/              # Rust Seeder ala Laravel (`database_seeder.rs` + `mod.rs`) atau `.sql` opt-in
├── web/                      # Halaman Inertia (`web/pages/`) ATAU Vexa SPA utuh (`--frontend vexa-*`)
└── src/
    ├── main.rs               # Entrypoint boot & serve
    └── modules/              # Modul domain modular-monolith (routes, controller, service, model)
```

### 4. Menjalankan Aplikasi (`src/main.rs`)

```rust
use syathir::prelude::*;

#[syathir::main]
async fn main() -> syathir::Result<()> {
    // Memuat config/default.toml -> config/{APP_ENV}.toml -> .env / OS env (env selalu menang)
    let config = AppConfig::load_layered(".")?;

    let app = syathir::boot_with_config(config)
        .await?
        .merge(routes());

    app.serve().await
}
```

Atau cara paling singkat langsung dari `.env` / OS environment:

```rust
use syathir::prelude::*;

#[syathir::main]
async fn main() -> syathir::Result<()> {
    syathir::run(routes()).await
}
```

### 5. Konfigurasi Berlapis (`config/default.toml` + `.env`)

Urutan prioritas konfigurasi (paling atas menang):
1. **OS environment variables** & **`.env`**
2. **`config/{APP_ENV}.toml`** (contoh: `config/production.toml`)
3. **`config/default.toml`**

> **Keamanan Production:** Saat `APP_ENV=production`, `DB_AUTO_ENSURE_TABLES` otomatis bernilai `false`. Selalu jalankan `syathir db init-system` dan `syathir db migrate` di production.

### 6. Cargo Feature Flags (Default Siap Pakai + Driver Opt-In)

Syathir v3.2 hadir **siap pakai secara default** (`syathir = "3.2.0"`): HTTP, ORM PostgreSQL, Auth/RBAC, Services (Cache, Limiter, Queue, Schedule, Event, Storage + `ImageEditor`, Mail, Notify, Search, Feature Flags), Documents (PDF, CSV/XLSX Import, QR/Barcode), Telemetry, Validation, dan Macros.

Tambahkan hanya driver eksternal atau subsistem berat yang benar-benar dipakai:

| Kategori | Feature |
|---|---|
| **Default** | `default` (`postgres`, `auth`, `services`, `documents`, `http-client`, `validation`, `telemetry`, `macros`) |
| **Database** | `postgres` (default), `sqlite`, `mysql`, `clickhouse` |
| **Driver Eksternal** | `redis`, `s3`, `smtp`, `meilisearch`, `opensearch`, `elasticsearch` |
| **Frontend & OTLP** | `inertia` (termasuk `view`), `ssr`, `otlp` |
| **Auth Tambahan** | `oauth`, `passkey` |
| **Testing & Lengkap** | `testing` (`[dev-dependencies]`), `full` |

Untuk microservice super tipis tanpa auth/services, gunakan `default-features = false, features = ["postgres"]`.

Contoh `Cargo.toml`:

```toml
[dependencies]
syathir = { version = "3.2.0", features = ["redis", "s3", "smtp"] }

[dev-dependencies]
syathir = { version = "3.2.0", features = ["testing", "sqlite"] }
```
