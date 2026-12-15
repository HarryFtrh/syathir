# Getting Started with Syathir v3.0.0

[English](#english) | [Bahasa Indonesia](#bahasa-indonesia)

---

## English

### 1. Prerequisites & Installation

- **Rust**: 1.85+ (edition 2021)
- **Database**: PostgreSQL 15+ (default; SQLite & MySQL are opt-in)
- **Node.js**: 20+ (only if using Inertia frontend: Vue 3 / Svelte 5 / React 19)

Install the `syathir` CLI:

```bash
cargo install --path crates/syathir-cli
syathir --version
```

### 2. Create a New Application

```bash
# Default: Vue 3 + Inertia + PostgreSQL + modular structure + auto git init
syathir new my_app

# Other frontend / API presets
syathir new my_app --frontend svelte
syathir new my_app --frontend react
syathir new my_app --api

# Interactive wizard
syathir new --interactive
```

Run your app in development (hot-reload Rust + Vite):

```bash
cd my_app
cp .env.example .env
syathir env key
syathir db setup          # runs SQL migrations + SQL seeders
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
├── database/
│   ├── migrations/           # Numbered *.sql migrations
│   └── seeders/              # Transactional *.sql seeders (tracked in syathir_seeders)
├── resources/js/             # Vue 3 / Svelte 5 / React 19 + Inertia pages (fullstack mode)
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
[app]
name = "My App"
env = "local"
host = "127.0.0.1"
port = 8000

[database]
max_connections = 10
auto_ensure_tables = true

[security]
csrf_cookie_name = "csrf_token"
csrf_header_name = "csrf-token"
```

> **Production Safety:** When `APP_ENV=production`, `DB_AUTO_ENSURE_TABLES` defaults to `false`. Always run `syathir db init-system` and `syathir db migrate` in production.

### 6. Cargo Feature Flags (Lean Default vs Opt-In)

Syathir v3.0 ships with a **lean PostgreSQL-first default** (12 core features) for fast compiles. Enable extra subsystems only when your app needs them:

| Bundle / Feature | Included Capabilities |
|---|---|
| `default` | `orm`, `postgres`, `auth`, `database-auth`, `validation`, `module`, `view`, `inertia`, `cache`, `limiter`, `telemetry`, `macros` |
| `minimal` | `orm`, `sqlite`, `postgres`, `macros`, `validation`, `module` |
| `api-slim` | `minimal` + `auth`, `database-auth`, `storage`, `cache`, `database-cache`, `queue`, `database-queue`, `schedule`, `database-schedule`, `event`, `search`, `seeder`, `audit-sink` |
| `api-full` | `api-slim` + `http-client`, `clickhouse`, `redis-cache`, `limiter`, `database-limiter`, `mail`, `notify`, `database-notification`, `feature`, `database-feature`, `i18n`, `telemetry`, `otlp` |
| `fullstack` | `api-full` + `view`, `inertia`, `ssr` |
| `full` | Everything (including `production-drivers`, `oauth`, `testing`, `redis-*`, `sqlite`, `clickhouse`) |

**Individual opt-in features:**
- **DB:** `postgres` (default), `sqlite`, `mysql`, `clickhouse`, `seeder`
- **HTTP/UI:** `http-client`, `ssr`, `otlp`, `i18n`
- **Auth:** `oauth`, `redis-auth`
- **Services:** `queue`, `database-queue`, `redis-queue`, `schedule`, `database-schedule`, `redis-schedule`, `event`, `mail`, `smtp`, `notify`, `database-notification`, `storage`, `s3`, `search`, `meilisearch`, `opensearch`, `elasticsearch`, `feature`, `database-feature`, `redis-feature`, `audit-sink`, `redis` (all Redis drivers), `production-drivers`
- **Testing:** `testing` (typically in `[dev-dependencies]`)

Example `Cargo.toml`:

```toml
[dependencies]
syathir = { version = "3.0.0", features = ["queue", "database-queue", "mail", "smtp", "storage", "s3"] }

[dev-dependencies]
syathir = { version = "3.0.0", features = ["testing"] }
```

---

## Bahasa Indonesia

### 1. Prasyarat & Instalasi

- **Rust**: 1.85+ (edition 2021)
- **Database**: PostgreSQL 15+ (default; SQLite & MySQL bersifat opt-in)
- **Node.js**: 20+ (hanya jika pakai frontend Inertia: Vue 3 / Svelte 5 / React 19)

Install CLI `syathir`:

```bash
cargo install --path crates/syathir-cli
syathir --version
```

### 2. Membuat Aplikasi Baru

```bash
# Default: Vue 3 + Inertia + PostgreSQL + struktur modular + auto git init
syathir new my_app

# Pilihan frontend / API lain
syathir new my_app --frontend svelte
syathir new my_app --frontend react
syathir new my_app --api

# Wizard interaktif
syathir new --interactive
```

Jalankan mode development (auto-reload Rust + Vite):

```bash
cd my_app
cp .env.example .env
syathir env key
syathir db setup          # jalankan migrasi SQL + SQL seeder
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
├── database/
│   ├── migrations/           # File migrasi *.sql bernomor
│   └── seeders/              # File seeder *.sql transaksional (tercatat di syathir_seeders)
├── resources/js/             # Halaman Vue 3 / Svelte 5 / React 19 + Inertia (mode fullstack)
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

### 6. Cargo Feature Flags (Default Ramping vs Opt-In)

Syathir v3.0 memakai **default ramping berbasis PostgreSQL** (12 fitur inti) agar compile cepat. Aktifkan subsistem tambahan hanya saat aplikasi membutuhkannya:

| Preset / Feature | Fitur yang Termasuk |
|---|---|
| `default` | `orm`, `postgres`, `auth`, `database-auth`, `validation`, `module`, `view`, `inertia`, `cache`, `limiter`, `telemetry`, `macros` |
| `minimal` | `orm`, `sqlite`, `postgres`, `macros`, `validation`, `module` |
| `api-slim` | `minimal` + `auth`, `database-auth`, `storage`, `cache`, `database-cache`, `queue`, `database-queue`, `schedule`, `database-schedule`, `event`, `search`, `seeder`, `audit-sink` |
| `api-full` | `api-slim` + `http-client`, `clickhouse`, `redis-cache`, `limiter`, `database-limiter`, `mail`, `notify`, `database-notification`, `feature`, `database-feature`, `i18n`, `telemetry`, `otlp` |
| `fullstack` | `api-full` + `view`, `inertia`, `ssr` |
| `full` | Semua fitur (termasuk `production-drivers`, `oauth`, `testing`, `redis-*`, `sqlite`, `clickhouse`) |

Contoh aktifkan fitur tambahan di `Cargo.toml`:

```toml
[dependencies]
syathir = { version = "3.0.0", features = ["queue", "database-queue", "mail", "smtp", "storage", "s3"] }

[dev-dependencies]
syathir = { version = "3.0.0", features = ["testing"] }
```
