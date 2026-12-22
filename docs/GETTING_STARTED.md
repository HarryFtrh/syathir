# Getting Started with Syathir v3.0.1

[English](#english) | [Bahasa Indonesia](#bahasa-indonesia)

---

## English

### 1. Prerequisites & Installation

- **Rust**: 1.85+ (edition 2021)
- **Database**: PostgreSQL 15+ (default; SQLite & MySQL are opt-in)
- **Node.js**: 20+ (only if using Inertia frontend: Vue 3 / Svelte 5 / React 18)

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
syathir db setup          # runs SQL migrations + SQL seeders (.env is pre-generated with CSPRNG secrets)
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
│   ├── migrations/           # Numbered *.sql migrations
│   └── seeders/              # Transactional *.sql seeders (tracked in syathir_seeders)
├── web/                      # Vue 3 / Svelte 5 / React 18 + Inertia pages (fullstack mode)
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

### 6. Cargo Feature Flags (Lean Default vs Opt-In)

Syathir v3.0 ships with a **lean PostgreSQL-first default** (14 core features) for fast compiles. Enable extra subsystems only when your app needs them:

| Bundle / Feature | Included Capabilities |
|---|---|
| `default` | `orm`, `postgres`, `column-encryption`, `auth`, `database-auth`, `validation`, `module`, `rfc-extras`, `view`, `inertia`, `cache`, `limiter`, `telemetry`, `macros` |
| `minimal` | `orm`, `postgres`, `macros`, `validation`, `module` |
| `api-slim` | `minimal` + `auth`, `database-auth`, `storage`, `cache`, `database-cache`, `queue`, `database-queue`, `schedule`, `database-schedule`, `event`, `search`, `seeder`, `audit-sink` |
| `api-full` | `api-slim` + `column-encryption`, `rfc-extras`, `http-client`, `clickhouse`, `redis-cache`, `limiter`, `database-limiter`, `mail`, `notify`, `database-notification`, `feature`, `database-feature`, `i18n`, `telemetry`, `otlp` |
| `fullstack` | `api-full` + `view`, `inertia`, `ssr` |
| `full` | Everything (including `production-drivers`, `oauth`, `passkey`, `ssr`, `otlp`, `testing`, `redis-*`, `sqlite`, `clickhouse`; `mysql` remains opt-in) |

**Individual opt-in features:**
- **DB:** `postgres` (default), `sqlite`, `mysql`, `clickhouse`, `seeder`
- **HTTP/UI:** `http-client`, `ssr`, `otlp`, `i18n`
- **Auth:** `oauth`, `passkey`, `redis-auth`
- **Services:** `queue`, `database-queue`, `redis-queue`, `schedule`, `database-schedule`, `redis-schedule`, `event`, `mail`, `smtp`, `notify`, `database-notification`, `storage`, `s3`, `search`, `meilisearch`, `opensearch`, `elasticsearch`, `feature`, `database-feature`, `redis-feature`, `audit-sink`, `redis` (all Redis drivers), `production-drivers`
- **Testing:** `testing` (typically in `[dev-dependencies]`)

Example `Cargo.toml`:

```toml
[dependencies]
syathir = { version = "3.0.1", features = ["queue", "database-queue", "mail", "smtp", "storage", "s3"] }

[dev-dependencies]
syathir = { version = "3.0.1", features = ["testing"] }
```

---

## Bahasa Indonesia

### 1. Prasyarat & Instalasi

- **Rust**: 1.85+ (edition 2021)
- **Database**: PostgreSQL 15+ (default; SQLite & MySQL bersifat opt-in)
- **Node.js**: 20+ (hanya jika pakai frontend Inertia: Vue 3 / Svelte 5 / React 18)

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
syathir db setup          # jalankan migrasi SQL + SQL seeder (.env sudah otomatis dibuat dengan secret CSPRNG)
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
│   ├── migrations/           # File migrasi *.sql bernomor
│   └── seeders/              # File seeder *.sql transaksional (tercatat di syathir_seeders)
├── web/                      # Halaman Vue 3 / Svelte 5 / React 18 + Inertia (mode fullstack)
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

Syathir v3.0 memakai **default ramping berbasis PostgreSQL** (14 fitur inti) agar compile cepat. Aktifkan subsistem tambahan hanya saat aplikasi membutuhkannya:

| Preset / Feature | Fitur yang Termasuk |
|---|---|
| `default` | `orm`, `postgres`, `column-encryption`, `auth`, `database-auth`, `validation`, `module`, `rfc-extras`, `view`, `inertia`, `cache`, `limiter`, `telemetry`, `macros` |
| `minimal` | `orm`, `postgres`, `macros`, `validation`, `module` |
| `api-slim` | `minimal` + `auth`, `database-auth`, `storage`, `cache`, `database-cache`, `queue`, `database-queue`, `schedule`, `database-schedule`, `event`, `search`, `seeder`, `audit-sink` |
| `api-full` | `api-slim` + `column-encryption`, `rfc-extras`, `http-client`, `clickhouse`, `redis-cache`, `limiter`, `database-limiter`, `mail`, `notify`, `database-notification`, `feature`, `database-feature`, `i18n`, `telemetry`, `otlp` |
| `fullstack` | `api-full` + `view`, `inertia`, `ssr` |
| `full` | Semua fitur (termasuk `production-drivers`, `oauth`, `passkey`, `ssr`, `otlp`, `testing`, `redis-*`, `sqlite`, `clickhouse`; `mysql` tetap opt-in) |

Contoh aktifkan fitur tambahan di `Cargo.toml`:

```toml
[dependencies]
syathir = { version = "3.0.1", features = ["queue", "database-queue", "mail", "smtp", "storage", "s3"] }

[dev-dependencies]
syathir = { version = "3.0.1", features = ["testing"] }
```
