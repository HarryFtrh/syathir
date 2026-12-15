> [!NOTE]
> **Penggunaan Pribadi / Personal-Use Project** — Syathir dikembangkan utamanya untuk kebutuhan produksi pribadi/internal penulis dan dibagikan secara terbuka di bawah lisensi **[MIT](../LICENSE)**.

# Database Drivers & Persistence / Driver Database & Persistensi

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### Overview
Syathir includes its own **Native ORM (`syathir-orm`)** built directly on **pure `sqlx 0.9`** for fast compilation, lean binaries, and expressive ergonomics (`#[derive(Record)]`, `QueryBuilder`, `Schema::create` `TableBuilder`/`Blueprint`, `SqlExt`, and `DbExec` unified for `&Db` and `&Tx`). Drivers are configured via Cargo features on `syathir-orm`:

| Cargo Feature | Default | Example Connection Strings | Notes |
|---|---|---|---|
| `sqlite` | **Yes** | `sqlite:database/app.sqlite?mode=rwc` · `sqlite::memory:` | Fast local development and testing |
| `postgres` | **Yes** | `postgres://user:pass@localhost:5432/syathir` | Production standard with Fail-Closed RLS support |
| `mysql` | No | `mysql://user:pass@localhost:3306/syathir` | Optional MySQL / MariaDB engine |
| `full` | No | Enables all three drivers simultaneously | Multi-database environments |

### Configuring Drivers in `Cargo.toml`
```toml
# In your application Cargo.toml:
syathir = { path = "../syathir/crates/syathir" }

# Or pin specific database drivers:
syathir-orm = { path = "../syathir/crates/syathir-orm", features = ["sqlite", "postgres"] }
```

### Connection Initialization & Pool Configuration
```rust
use syathir::orm::{Db, DbOptions};
use std::time::Duration;

// 1. Automatic connection from DATABASE_URL in .env:
let db = Db::connect(&std::env::var("DATABASE_URL")?).await?;

// 2. Explicit driver helpers:
let db = Db::sqlite("database/app.sqlite").await?;
let db = Db::postgres("postgres://user:pass@localhost:5432/syathir").await?;

// 3. Fine-tuning connection pool knobs:
let db = Db::connect_with(
    "postgres://user:pass@localhost:5432/syathir",
    DbOptions::default()
        .max_connections(20)
        .min_connections(5)
        .connect_timeout(Duration::from_secs(5))
        .sqlx_logging(false),
).await?;

// Active health check:
db.ping().await?;
```

### Multi-Tenant & Multi-Branch Transaction Isolation
For multi-tenant applications using PostgreSQL Fail-Closed Row Level Security (RLS), Syathir provides atomic transaction-local configuration setters:
```rust
// Executes a PostgreSQL transaction with tenant + location RLS context via parameterized set_config:
db.with_tenant_location_transaction("1001", Some("201"), |_txn| Box::pin(async move {
    // Internally executes:
    // SELECT set_config('app.current_tenant_id', '1001', true);
    // SELECT set_config('app.current_location_id', '201', true);
    Ok(())
})).await?;
```

### Migrations (Rust `Schema` Blueprint, `.syathir` DSL, or SQL)
Syathir supports three flexible migration workflows (all tracked atomically in `_syathir_migrations`):
1. **Rust `Schema` Blueprint (`Schema::create` / `Schema::table` + `RustMigrator`)**:
   ```rust
   Schema::create("products", |t| {
       t.id();
       t.string_len("sku", 64).unique().index();
       t.string("name");
       t.decimal("price", 15, 2).default("0");
       t.foreign_id("category_id").references("categories").cascade_delete();
       t.timestamps();
       t.soft_deletes();
       t.fulltext_index(&["sku", "name"]);
   })
   .run(&db)
   .await?;
   ```
2. **Declarative `.syathir` Schema DSL**: Run `syathir schema diff` to auto-generate SQL migrations.
3. **Deterministic SQL files** (`-- migrate:up` / `-- migrate:down`) in `database/migrations/`, executed via `syathir db migrate` (and `syathir db init-system` for PostgreSQL system tables with `DB_AUTO_ENSURE_TABLES=false` in production, or `Migrator::from_embedded` for single-binary deploys). For RBAC master data without raw SQL, use the built-in typed `syathir::auth::RbacSeeder`.

### ActiveRecord, Scalable Pagination & Safe Search
```rust
// Keyset / Infinite Scroll (O(1), zero OFFSET, zero COUNT(*)) + Full-Text Search + Time Range
let page = Product::query(&db)
    .where_eq("tenant_id", tid)
    .where_fulltext(&["sku", "name"], q.search.as_deref())
    .where_date_range("created_at", q.from, q.to)
    .cursor_paginate("id", q.after, 20, |p| p.id)
    .await?;
```

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### Gambaran Umum
Syathir memiliki **Native ORM sendiri (`syathir-orm`)** yang dibangun langsung di atas **pure `sqlx 0.9`** untuk kompilasi cepat, binary ringan, dan penulisan yang ringkas dan ekspresif (`#[derive(Record)]`, `QueryBuilder`, `Schema::create` `TableBuilder`/`Blueprint`, `SqlExt`, serta `DbExec` menyatu untuk `&Db` & `&Tx`). Driver database dikonfigurasi melalui Cargo features pada `syathir-orm`:

| Feature Cargo | Default | Contoh Format URL Koneksi | Keterangan |
|---|---|---|---|
| `sqlite` | **Ya** | `sqlite:database/app.sqlite?mode=rwc` · `sqlite::memory:` | Pengembangan lokal cepat & pengujian |
| `postgres` | **Ya** | `postgres://user:pass@localhost:5432/syathir` | Standar produksi dengan dukungan Fail-Closed RLS |
| `mysql` | Tidak | `mysql://user:pass@localhost:3306/syathir` | Engine MySQL / MariaDB opsional |
| `full` | Tidak | Mengaktifkan ketiga driver sekaligus | Kebutuhan multi-database |

### Konfigurasi Driver pada `Cargo.toml`
```toml
# Pada Cargo.toml aplikasi Anda:
syathir = { path = "../syathir/crates/syathir" }

# Atau tentukan driver database secara spesifik:
syathir-orm = { path = "../syathir/crates/syathir-orm", features = ["sqlite", "postgres"] }
```

### Inisialisasi Koneksi & Konfigurasi Pool
```rust
use syathir::orm::{Db, DbOptions};
use std::time::Duration;

// 1. Koneksi otomatis dari DATABASE_URL di .env:
let db = Db::connect(&std::env::var("DATABASE_URL")?).await?;

// 2. Helper inisialisasi driver eksplisit:
let db = Db::sqlite("database/app.sqlite").await?;
let db = Db::postgres("postgres://user:pass@localhost:5432/syathir").await?;

// 3. Konfigurasi mendalam connection pool:
let db = Db::connect_with(
    "postgres://user:pass@localhost:5432/syathir",
    DbOptions::default()
        .max_connections(20)
        .min_connections(5)
        .connect_timeout(Duration::from_secs(5))
        .sqlx_logging(false),
).await?;

// Pemeriksaan kesehatan koneksi aktif:
db.ping().await?;
```

### Isolasi Transaksi Multi-Tenant & Multi-Branch
Untuk aplikasi multi-tenant yang menggunakan PostgreSQL Fail-Closed Row Level Security (RLS), Syathir menyediakan eksekusi transaksi dengan konteks RLS lokal yang aman:
```rust
// Menjalankan transaksi PostgreSQL dengan konteks RLS tenant + lokasi menggunakan parameterized set_config:
db.with_tenant_location_transaction("1001", Some("201"), |_txn| Box::pin(async move {
    // Secara internal mengeksekusi:
    // SELECT set_config('app.current_tenant_id', '1001', true);
    // SELECT set_config('app.current_location_id', '201', true);
    Ok(())
})).await?;
```

### Migrasi Database (Rust `Schema` Blueprint, `.syathir` DSL, atau SQL)
Syathir mendukung 3 cara migrasi yang fleksibel (semua tercatat atomik di `_syathir_migrations`):
1. **Rust `Schema` Blueprint (`Schema::create` / `Schema::table` + `RustMigrator`)** — pendek & otomatis adaptasi PostgreSQL, SQLite, dan MySQL.
2. **Deklaratif `.syathir` Schema DSL** — jalankan `syathir schema diff` untuk generate SQL migrasi otomatis.
3. **File SQL deterministik** (`-- migrate:up` dan `-- migrate:down`) di direktori `database/migrations/`, dijalankan dengan `syathir db migrate` (gunakan `syathir db init-system` untuk tabel sistem PostgreSQL dengan `DB_AUTO_ENSURE_TABLES=false` di production, atau `Migrator::from_embedded` untuk single-binary). Untuk seeding RBAC tanpa raw SQL, gunakan builder bawaan `syathir::auth::RbacSeeder`.


---

## PostgreSQL Native, Read Replica, ClickHouse & OpenSearch/Elasticsearch (v3.0.0)

### 1. Fitur Native PostgreSQL
- **Exact Money / Finance (`Decimal`)**: `Decimal::from_str_exact("150000.50")`, `row.decimal("total")`, `row.dec("price")` — presisi penuh tanpa float drift.
- **Advisory Locks**: `pg_lock_key("payroll:2026-12")`, `pg_advisory_lock`, `pg_try_advisory_lock`, `pg_advisory_xact_lock`, `pg_try_advisory_xact_lock`, `pg_advisory_unlock`.
- **Bulk Export CSV**: `pg_copy_csv_out(&db, "invoices", &["id", "total"])` via `COPY ... TO STDOUT (FORMAT CSV, HEADER)`.
- **QueryBuilder PG**: `where_ilike`, `where_fulltext_lang`, `where_jsonb_contains`, `where_jsonb_has_key`, `where_jsonb_path_eq` (semua fail-closed `1 = 0` jika identifier tidak valid).
- **Schema DDL PG**: `Blueprint::check`, `gin_index`, `partial_index`, `unique_partial_index`.

### 2. Zero-Boilerplate Read/Write Replication (`ReplicatedDb`)
Cukup isi `DATABASE_URL` (primary) dan opsional `DATABASE_REPLICA_URL` (atau `DATABASE_READ_URL`) di `.env`. `App::boot()` otomatis menyambungkan keduanya dan menyediakan extractor `ReplicatedDb` yang auto-scoped per-request:
```rust
async fn handler(db: ReplicatedDb) -> ApiResult<Invoice> {
    let list = db.fetch_all_as::<Invoice>("SELECT * FROM invoices", vec![]).await?; // -> Replica
    db.exec("UPDATE invoices SET viewed = true WHERE id = $1", (1i64,)).await?;     // -> Primary + sticky
    let fresh = db.fetch_one_as::<Invoice>("SELECT * FROM invoices WHERE id = $1", (1i64,)).await?; // -> Primary (anti lag)
    Ok(Api::ok(fresh))
}
```

### 3. ClickHouse OLAP Suite
Set `CLICKHOUSE_URL`, `CLICKHOUSE_DB`, `CLICKHOUSE_USER`, `CLICKHOUSE_PASSWORD` di `.env`. `App::boot()` otomatis register `ClickHouseClient` (HTTPS/TLS pooled, parameterized query `param_*`, auto-flush saat graceful shutdown):
- Query & Exec: `ch.query::<T>(sql, params)`, `ch.query_one`, `ch.query_scalar`, `ch.execute`, `ch.ping`.
- Insert: `ch.insert_rows("events", &rows)`, `ch.enqueue_typed`, `ch.flush`, `async_insert`.
- DDL & Migrator: `ClickHouseDdl::table(...)` (`MergeTree`, `ReplacingMergeTree`, `SummingMergeTree`, `AggregatingMergeTree`, `CollapsingMergeTree`, `ReplicatedMergeTree`, `TTL`, skip index), `ClickHouseDdl::create_materialized_view(...)`, `ClickHouseMigrator`.

### 4. Elasticsearch / OpenSearch
Aktifkan feature `elasticsearch` (atau `production-drivers`/`full`) dan set `SEARCH_DRIVER=elasticsearch` (atau `opensearch`) di `.env`. Mendukung `_bulk`, `_search`, `ApiKey`/`Basic`/`Bearer` auth, HTTPS/TLS, tenant-scoped delete, dan raw DSL `search_raw`.

### 5. Infra 1-Command (Password CSPRNG Otomatis)
```bash
syathir docker --replica --clickhouse --elasticsearch
docker compose up -d
```
Semua password (`POSTGRES_PASSWORD`, `REDIS_PASSWORD`, `CLICKHOUSE_PASSWORD`, `ELASTICSEARCH_PASSWORD`) otomatis di-generate acak ke `.env` dan port database/service hanya dibind ke `127.0.0.1`.
