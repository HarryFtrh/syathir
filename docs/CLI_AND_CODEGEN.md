# CLI Reference & Code Generation

[English](#english) | [Bahasa Indonesia](#bahasa-indonesia)

---

## English

All Syathir v3.2 CLI commands use clean, **space-separated subcommands** (legacy colon syntax has been removed).

### 1. Project & Development Commands

| Command | Description |
|---|---|
| `syathir new <name> [--frontend vue\|svelte\|react\|vexa-vue\|vexa-svelte\|api] [--vexa-ui] [--api] [--interactive]` | Scaffold a new app: Inertia lightweight (`vue\|svelte\|react`), Inertia + selective Vexa UI (`--frontend vue\|svelte --vexa-ui`), monorepo API + Vexa SPA (`vexa-vue\|vexa-svelte`), or headless API (`--api`) |
| `syathir dev [--with-worker] [--no-frontend]` | Hot-reload Rust backend + Vite frontend (and optional queue worker) |
| `syathir serve` | Run the application server |
| `syathir routes` | Print all scanned HTTP routes |
| `syathir repl [-e "<expr>"] [--allow-write]` | Interactive database/app REPL (read-only by default) |
| `syathir doctor [--json]` | Run environment, DB, Redis, search, `.gitignore`/`.env`, and `cargo-audit` CVE checks |
| `syathir check [--schema schema.syathir]` | Run preflight validation against project & schema |
| `syathir docs [--port 3333]` | Serve local Markdown documentation preview |
| `syathir lsp` | Start Syathir Language Server for `schema.syathir` |
| `syathir down [--secret <s>] [--retry 60]` / `syathir up` | Toggle maintenance mode |

### 2. Generators (`syathir add` / alias `syathir gen`)

```bash
syathir add <kind> <name> [-m <module>] [--sql] [--dialect postgres|sqlite|mysql]
```

> `syathir add migration` and `syathir schema generate` default to Laravel-style Rust Blueprint migrations (`db/migrations/YYYY_MM_DD_HHMMSS_*.rs` + `db/migrations/mod.rs`); pass `--sql` for raw `.sql` migrations.

Supported `<kind>` values:
`controller`, `service`, `repository`, `model`, `migration`, `seeder`, `job`, `event`, `listener`, `mail`, `notification`, `middleware`, `request`, `policy`, `resource`, `factory`, `module`, `command`, `contract`, `channel`.

Customize templates with `syathir stub-publish [--force]`.

### 3. Schema & Codegen (`syathir schema ...`)

See [SCHEMA_SPEC.md](SCHEMA_SPEC.md) for the full `schema.syathir` syntax.

| Command | Description |
|---|---|
| `syathir schema check` | Validate `schema.syathir` syntax & relations |
| `syathir schema generate [--dialect postgres] [--inertia\|--api] [--modular\|--flat] [--flutter]` | Generate Rust models, migrations, services, controllers, routes, factories, and optional UI/Flutter client (default: `postgres` + `modular`) |
| `syathir schema admin` | Generate a unified **Vue 3 + Inertia + RBAC (`useAbility()` / `v-if="can(...)"`, with optional `v-can` directive) Admin Panel** for all models in `schema.syathir` |
| `syathir schema diff [-n <name>] [--dialect postgres]` | Generate incremental SQL migration diff from schema changes |
| `syathir schema drift [--database-url <url>]` | Compare `schema.syathir` against a live database to detect drift |
| `syathir schema export-openapi [-o openapi.json]` | Export OpenAPI 3.1 JSON specification |
| `syathir schema ts [-o web/api/client.ts]` | Generate typed TypeScript API client |
| `syathir e2e [-o tests/e2e/smoke.spec.ts]` | Generate Playwright E2E smoke & RBAC test skeleton from scanned routes |

### 4. Extracting a Module to a Microservice (`syathir split`)

```bash
# HTTP microservice crate
syathir split module billing

# HTTP + opt-in gRPC (tonic + .proto contract)
syathir split module billing --grpc
```

### 5. Database & Auth Commands

| Command | Description |
|---|---|
| `syathir db init-system` | Generate official PostgreSQL migration for all Syathir system tables |
| `syathir db migrate` | Run pending SQL migrations |
| `syathir db rollback [--steps 1]` | Rollback migrations |
| `syathir db status` | Show applied & pending migrations |
| `syathir db seed [--force]` | Run Rust seeders (`db/seeders/database_seeder.rs` + `mod.rs`) and any `.sql` seeders |
| `syathir db setup` | Run migrations + seeders in one step |
| `syathir db fresh [--seed] [--force]` | Rollback migrations, re-migrate, and optionally seed (`--force` required in production) |
| `syathir db wipe [--force]` | Drop all tables in the target database |
| `syathir auth create-admin --email <e> --password <p> [--role super_admin]` | Create/update an admin user directly in DB with Argon2id hash |
| `syathir backup run [--keep 7] [--key <k>]` / `syathir backup restore <file> -o <out>` | Encrypted database backup & restore |
| `syathir clickhouse --database analytics` | Emit ClickHouse analytics DDL |

### 6. Queue, Schedule, Cache, Storage, Search & Env

- **Queue**: `syathir queue work [--concurrency 4]`, `stats`, `failed`, `retry <id>`, `flush`, `restart`, `pause`, `resume`, `monitor`, `prune --days 7`
- **Schedule**: `syathir schedule list`, `run [--force]`, `work`, `history`, `failed`, `retry <id>`, `prune --days 30`
- **Env**: `syathir env key`, `syathir env encrypt`, `syathir env decrypt`
- **Cache**: `syathir cache clear`, `syathir cache clear-all`
- **Storage**: `syathir storage link`
- **Search**: `syathir search index <name>`, `syathir search flush <name>`

---

## Bahasa Indonesia

Semua perintah CLI Syathir v3.2 menggunakan **subcommand dipisah spasi** (format lama pakai titik dua sudah dihapus).

### 1. Project & Development

| Perintah | Fungsi |
|---|---|
| `syathir new <nama> [--frontend vue\|svelte\|react\|vexa-vue\|vexa-svelte\|api] [--vexa-ui] [--api] [--interactive]` | Buat project baru: Inertia ringan (`vue\|svelte\|react`), Inertia + Vexa UI (`--frontend vue\|svelte --vexa-ui`), monorepo API + Vexa SPA (`vexa-vue\|vexa-svelte`), atau pure API (`--api`) |
| `syathir dev [--with-worker] [--no-frontend]` | Jalankan backend Rust auto-reload + Vite frontend (opsional queue worker) |
| `syathir serve` | Jalankan server aplikasi |
| `syathir routes` | Tampilkan semua route HTTP yang terdaftar |
| `syathir repl [-e "<expr>"] [--allow-write]` | REPL interaktif untuk cek DB/app (default read-only) |
| `syathir doctor [--json]` | Cek environment, DB, Redis, search, `.gitignore`/`.env`, dan audit CVE `cargo-audit` |
| `syathir check [--schema schema.syathir]` | Validasi preflight project & schema |
| `syathir docs [--port 3333]` | Preview dokumentasi Markdown lokal |
| `syathir lsp` | Jalankan Language Server untuk `schema.syathir` |
| `syathir down [--secret <s>]` / `syathir up` | Aktifkan / matikan mode maintenance |

### 2. Generator Kode (`syathir add` / alias `syathir gen`)

```bash
syathir add <jenis> <nama> [-m <modul>] [--sql] [--dialect postgres|sqlite|mysql]
```

> `syathir add migration` dan `syathir schema generate` default-nya menghasilkan Rust Blueprint migration bergaya Laravel (`db/migrations/YYYY_MM_DD_HHMMSS_*.rs` + `db/migrations/mod.rs`); tambahkan `--sql` jika ingin migrasi `.sql` mentah.

Pilihan `<jenis>`:
`controller`, `service`, `repository`, `model`, `migration`, `seeder`, `job`, `event`, `listener`, `mail`, `notification`, `middleware`, `request`, `policy`, `resource`, `factory`, `module`, `command`, `contract`, `channel`.

Kustomisasi template generator dengan `syathir stub-publish [--force]`.

### 3. Schema & Codegen (`syathir schema ...`)

Lihat [SCHEMA_SPEC.md](SCHEMA_SPEC.md) untuk sintaks lengkap `schema.syathir`.

| Perintah | Fungsi |
|---|---|
| `syathir schema check` | Validasi sintaks & relasi `schema.syathir` |
| `syathir schema generate [--dialect postgres] [--inertia\|--api] [--modular\|--flat] [--flutter]` | Generate model, migrasi, service, controller, route, factory, dan opsional UI/Flutter (default: `postgres` + `modular`) |
| `syathir schema admin` | Generate **Admin Panel Vue 3 + Inertia + RBAC (`useAbility()` / `v-if="can(...)"`, dengan directive `v-can` opsional)** otomatis untuk semua model di `schema.syathir` |
| `syathir schema diff [-n <nama>] [--dialect postgres]` | Generate migrasi SQL inkremental dari perubahan schema |
| `syathir schema drift [--database-url <url>]` | Bandingkan `schema.syathir` dengan database live untuk deteksi drift |
| `syathir schema export-openapi [-o openapi.json]` | Export spesifikasi OpenAPI 3.1 JSON |
| `syathir schema ts [-o web/api/client.ts]` | Generate TypeScript API client bertipe |
| `syathir e2e [-o tests/e2e/smoke.spec.ts]` | Generate kerangka test Playwright E2E & matriks RBAC |

### 4. Memecah Modul ke Microservice (`syathir split`)

```bash
# Microservice HTTP
syathir split module billing

# HTTP + opt-in gRPC (tonic + kontrak .proto)
syathir split module billing --grpc
```

### 5. Database & Auth

| Perintah | Fungsi |
|---|---|
| `syathir db init-system` | Generate migrasi resmi PostgreSQL untuk seluruh tabel sistem Syathir |
| `syathir db migrate` | Jalankan migrasi SQL yang belum diterapkan |
| `syathir db rollback [--steps 1]` | Rollback migrasi |
| `syathir db status` | Lihat status migrasi |
| `syathir db seed [--force]` | Jalankan Rust seeder (`db/seeders/database_seeder.rs` + `mod.rs`) dan seeder `.sql` |
| `syathir db setup` | Jalankan migrasi + seeder sekaligus |
| `syathir db fresh [--seed] [--force]` | Rollback migrasi, migrasi ulang, dan opsional seed (`--force` wajib di production) |
| `syathir db wipe [--force]` | Kosongkan semua tabel di database |
| `syathir auth create-admin --email <e> --password <p> [--role super_admin]` | Buat/update user admin langsung di DB dengan hash Argon2id |
| `syathir backup run [--keep 7]` / `syathir backup restore <file> -o <out>` | Backup & restore database terenkripsi |
| `syathir clickhouse --database analytics` | Generate DDL ClickHouse |

### 6. Queue, Schedule, Cache, Storage, Search & Env

- **Queue**: `syathir queue work [--concurrency 4]`, `stats`, `failed`, `retry <id>`, `flush`, `restart`, `pause`, `resume`, `monitor`, `prune --days 7`
- **Schedule**: `syathir schedule list`, `run [--force]`, `work`, `history`, `failed`, `retry <id>`, `prune --days 30`
- **Env**: `syathir env key`, `syathir env encrypt`, `syathir env decrypt`
- **Cache**: `syathir cache clear`, `syathir cache clear-all`
- **Storage**: `syathir storage link`
- **Search**: `syathir search index <nama>`, `syathir search flush <nama>`
