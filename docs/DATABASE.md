# Database, ORM, Migrations, Seeders & Analytics

[English](#english) | [Bahasa Indonesia](#bahasa-indonesia)

---

## English

### 1. Supported Databases & Feature Flags

Syathir ORM runs on **`sqlx 0.9`** with zero `unsafe` code:

| Database | Cargo Feature | Default? | Connection URL Example |
|---|---|---|---|
| **PostgreSQL** | `postgres` | **Yes** | `postgres://user:pass@127.0.0.1:5432/mydb` |
| **SQLite** | `sqlite` | Opt-in | `sqlite://storage/app.db?mode=rwc` or `sqlite::memory:` |
| **MySQL / MariaDB** | `mysql` | Opt-in | `mysql://user:pass@127.0.0.1:3306/mydb` |
| **ClickHouse** (OLAP) | `clickhouse` | Opt-in | `CLICKHOUSE_URL=http://127.0.0.1:8123` |

### 2. Connection Pool & Read Replica

Configured automatically by `syathir::boot()` from `.env` or `config/default.toml`:

```env
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/myapp
DATABASE_REPLICA_URL=postgres://postgres:postgres@db-replica.example.internal:5432/myapp
DB_MAX_CONNECTIONS=20
DB_MIN_CONNECTIONS=2
DB_CONNECT_TIMEOUT=10
DB_LOGGING=false
DB_AUTO_ENSURE_TABLES=false   # defaults to false in APP_ENV=production
```

Inject `Db` (primary) or `ReplicatedDb` (routes `.read()` to replica and `.write()` to primary) in handlers:

```rust
use syathir::prelude::*;

pub async fn list_orders(Extension(db): Extension<ReplicatedDb>) -> ApiResult<Vec<Order>> {
    let rows = Order::query(db.read()).order_desc("id").get().await?;
    ok(rows)
}
```

### 3. Models, Query Builder & Pagination

```rust
use syathir::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("products")]
pub struct Product {
    pub id: i64,
    pub sku: String,
    pub name: String,
    pub price: f64,
    pub active: bool,
}

// Fluent query builder
let active = Product::query(&db)
    .where_eq("active", true)
    .where_gte("price", 10_000.0)
    .order_desc("id")
    .paginate(1, 20)
    .await?;

// Cursor / keyset pagination for large tables
let page = Product::query(&db)
    .cursor_paginate("id", after_id, 50, |p| p.id)
    .await?;
```

**Built-in ORM capabilities:**
- **Advanced queries**: `WhereGroup` (nested AND/OR), `with_cte` / `with_recursive_cte`, `union` / `union_all`, `with_count`, window functions (`select_window`, `select_row_number`, `select_running_sum`), `join_lateral` / `left_join_lateral`, full-text search (`where_fulltext`), JSONB (`where_json_eq`, `where_json_contains`, `where_json_has_key`), and keyset batching (`chunk_by_id`).
- **Batch & Upsert**: `insert_many`, `insert_many_returning` / `insert_many_returning_rows`, `upsert`, `upsert_many`, and atomic single-query `update_many`.
- **Row locking & concurrency**: `for_update()`, `for_update_skip_locked()`, `for_update_nowait()`, optimistic locking (`update_versioned` returning `409 Conflict`), per-transaction `TxOptions::lock_timeout` / `statement_timeout`, and `is_retryable_tx_error`.
- **Transactional Outbox**: `DatabaseOutbox::from_db(&db)`, `ensure_table()`, `record_in_tx(&tx, topic, &payload)`, `poll_and_dispatch(...)`, and `relay().run_until(...)` (included in `services` [default]).
- **Eager loading (nested & anti N+1)**: dot-nested `Model::query(&db).with("items.product")` via `EagerSchema`, plus `preload_belongs_to`, `preload_has_many`, `preload_many_to_many`, `preload_morph_many`, `QueryProfiler`, and `NPlusOneAlert`.
- **Soft deletes**: `SoftDeletable`, `SoftDeleteQuery`.
- **Global & tenant scopes**: `GlobalScope`, `ScopedDb`, `ScopedTx`.
- **Field-level encryption & blind index**: `encrypt_field`, `decrypt_field`, `blind_index`, `EncryptionKeyring`.
- **PostgreSQL native & DDL**: `pg_copy_csv_in` (bulk COPY), `pg_notify`, `PgEventListener` (`LISTEN`/`NOTIFY`), materialized views (`refresh_materialized_view`), range partitioning (`create_range_partition`, `drop_partition`), and zero-downtime migration linting (`lint_migration_sql`).

### 4. Transactions, Savepoints & Snapshot Isolation

```rust
// Standard OLTP / concurrent transactional write with row lock + nested savepoint
let tx = db.begin().await?;
let product = Product::query(&tx).where_eq("id", id).for_update().first_or_fail().await?;
tx.with_savepoint("sp_item", async {
    Product::query(&tx).where_eq("id", product.id).update(&[("stock", (product.stock - 1).into_param())]).await?;
    Ok(())
}).await?;
tx.commit().await?; // auto-rolls back on drop if not committed

// Consistent point-in-time Snapshot (`REPEATABLE READ READ ONLY`) for End-of-Day (EOD) reporting / financial reports
let snap = db.begin_snapshot().await?;
// All reads inside `snap` see the exact same point-in-time snapshot without blocking live writes
snap.commit().await?;

// Strict `SERIALIZABLE` with automatic retry on SQLSTATE 40001 / deadlock
db.transaction_with_options_retry(TxOptions::serializable(), 3, Duration::from_millis(20), |tx| {
    Box::pin(async move {
        // multi-table invariant checks & writes
        Ok(())
    })
}).await?;
```

### 5. SQL Migrations (Disk & Embedded)

Migrations live in `db/migrations/` (numbered `*.sql`, e.g. `0001_create_users.sql`).

```bash
syathir db init-system        # generates official PostgreSQL system tables migration
syathir add migration create_orders
syathir db migrate
syathir db status
syathir db rollback --steps 1
syathir db fresh --seed
```

For **single-binary deployments**, embed migrations directly at compile time:

```rust
let migrator = Migrator::from_embedded(&[
    ("0001_init.sql", include_str!("../db/migrations/0001_init.sql")),
]);
migrator.up(&db).await?;
```

### 6. Transactional SQL Seeders (`SqlSeeder`)

Seeders live in `db/seeders/*.sql`. Syathir tracks applied seeders in `syathir_seeders`, wraps each run in a transaction, and acquires a PostgreSQL advisory lock so concurrent boots never collide.

```bash
syathir add seeder catalog_defaults
syathir db seed               # runs pending seeders
syathir db seed --force       # re-runs all seeders
syathir db setup              # migrate + seed in one command
```

Embed seeders for single-binary deployments:

```rust
let seeder = SqlSeeder::from_embedded(&[
    ("0001_catalog.sql", include_str!("../db/seeders/0001_catalog.sql")),
]);
seeder.run(&db, false).await?;
```

> **Note:** For RBAC roles/permissions, use the typed `syathir::auth::RbacSeeder` (0 raw SQL) and for admin accounts use `syathir auth create-admin` (Argon2id hashed, zero plaintext passwords in repo). See [AUTH_AND_RBAC.md](AUTH_AND_RBAC.md).

### 7. ClickHouse OLAP (`features = ["clickhouse"]`)

```rust
use syathir::prelude::*;

let ch = ClickHouseClient::from_env()?;
let rows: Vec<DailySales> = ch.query("SELECT day, total FROM daily_sales", &[]).await?;
```

Generate ClickHouse CDC/table DDL via CLI: `syathir clickhouse --database analytics`.

---

## Bahasa Indonesia

### 1. Database yang Didukung & Feature Flag

Syathir ORM berjalan di atas **`sqlx 0.9`** tanpa kode `unsafe`:

| Database | Cargo Feature | Default? | Contoh Connection URL |
|---|---|---|---|
| **PostgreSQL** | `postgres` | **Ya** | `postgres://user:pass@127.0.0.1:5432/mydb` |
| **SQLite** | `sqlite` | Opt-in | `sqlite://storage/app.db?mode=rwc` atau `sqlite::memory:` |
| **MySQL / MariaDB** | `mysql` | Opt-in | `mysql://user:pass@127.0.0.1:3306/mydb` |
| **ClickHouse** (OLAP) | `clickhouse` | Opt-in | `CLICKHOUSE_URL=http://127.0.0.1:8123` |

### 2. Connection Pool & Read Replica

Otomatis dikonfigurasi oleh `syathir::boot()` dari `.env` atau `config/default.toml`:

```env
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/myapp
DATABASE_REPLICA_URL=postgres://postgres:postgres@db-replica.example.internal:5432/myapp
DB_MAX_CONNECTIONS=20
DB_MIN_CONNECTIONS=2
DB_CONNECT_TIMEOUT=10
DB_LOGGING=false
DB_AUTO_ENSURE_TABLES=false   # otomatis false saat APP_ENV=production
```

Inject `Db` (primary) atau `ReplicatedDb` (`.read()` ke replica, `.write()` ke primary) di handler:

```rust
use syathir::prelude::*;

pub async fn list_orders(Extension(db): Extension<ReplicatedDb>) -> ApiResult<Vec<Order>> {
    let rows = Order::query(db.read()).order_desc("id").get().await?;
    ok(rows)
}
```

### 3. Model, Query Builder & Pagination

```rust
use syathir::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("products")]
pub struct Product {
    pub id: i64,
    pub sku: String,
    pub name: String,
    pub price: f64,
    pub active: bool,
}

// Query builder fluent
let active = Product::query(&db)
    .where_eq("active", true)
    .where_gte("price", 10_000.0)
    .order_desc("id")
    .paginate(1, 20)
    .await?;

// Cursor / keyset pagination untuk tabel besar
let page = Product::query(&db)
    .cursor_paginate("id", after_id, 50, |p| p.id)
    .await?;
```

**Kemampuan ORM bawaan:**
- **Query lanjutan**: `WhereGroup` (AND/OR bersarang), typed `QueryBuilder` columns (`where_col_eq`, `where_col_ne`, `where_col_in`, `order_col_asc`, `order_col_desc` memakai `Model::C_*`), `Record::COLUMNS`, `Record::verify_schema(&db)` (deteksi schema drift saat startup/test), `with_cte` / `with_recursive_cte`, `union` / `union_all`, `with_count`, window functions (`select_window`, `select_row_number`, `select_running_sum`), `join_lateral` / `left_join_lateral`, full-text search (`where_fulltext`), JSONB (`where_json_eq`, `where_json_contains`, `where_json_has_key`), dan batching (`chunk_by_id`).
- **Batch & Upsert**: `insert_many`, `insert_many_returning` / `insert_many_returning_rows`, `upsert`, `upsert_many`, dan `update_many` (1 query atomik).
- **Row locking & concurrency**: `for_update()`, `for_update_skip_locked()`, `for_update_nowait()`, optimistic locking (`update_versioned` → `409 Conflict`), `TxOptions::lock_timeout` / `statement_timeout`, dan `is_retryable_tx_error`.
- **Transactional Outbox**: `DatabaseOutbox::from_db(&db)`, `ensure_table()`, `record_in_tx(&tx, topic, &payload)`, `poll_and_dispatch(...)`, dan `relay().run_until(...)` (termasuk dalam feature `services` [default]).
- **Eager loading (nested & anti N+1)**: relasi bersarang `Model::query(&db).with("items.product")` via `EagerSchema`, plus `preload_belongs_to`, `preload_has_many`, `preload_many_to_many`, `preload_morph_many`, `QueryProfiler`, dan `NPlusOneAlert`.
- **Soft delete**: `SoftDeletable`, `SoftDeleteQuery`.
- **Global & tenant scope**: `GlobalScope`, `ScopedDb`, `ScopedTx`.
- **Enkripsi kolom & blind index**: `encrypt_field`, `decrypt_field`, `blind_index`, `EncryptionKeyring`.
- **Fitur native PostgreSQL & DDL**: `pg_copy_csv_in` (bulk COPY), `pg_notify`, `PgEventListener` (`LISTEN`/`NOTIFY`), materialized view (`refresh_materialized_view`), partisi range (`create_range_partition`, `drop_partition`), dan zero-downtime migration linter (`lint_migration_sql`).

### 4. Transaksi, Savepoint & Snapshot Isolation

```rust
// Penulisan transaksional konkuren / OLTP dengan row lock + savepoint bersarang
let tx = db.begin().await?;
let product = Product::query(&tx).where_eq("id", id).for_update().first_or_fail().await?;
tx.with_savepoint("sp_item", async {
    Product::query(&tx).where_eq("id", product.id).update(&[("stock", (product.stock - 1).into_param())]).await?;
    Ok(())
}).await?;
tx.commit().await?; // otomatis rollback jika drop sebelum commit

// Snapshot konsisten (`REPEATABLE READ READ ONLY`) untuk End-of-Day (EOD) reporting / laporan keuangan
let snap = db.begin_snapshot().await?;
// Semua SELECT di dalam `snap` membaca dari 1 titik waktu yang sama persis tanpa memblokir penulisan transaksional konkuren
snap.commit().await?;

// `SERIALIZABLE` ketat dengan auto-retry saat konflik SQLSTATE 40001 / deadlock
db.transaction_with_options_retry(TxOptions::serializable(), 3, Duration::from_millis(20), |tx| {
    Box::pin(async move {
        // cek & tulis aturan bisnis lintas tabel
        Ok(())
    })
}).await?;
```

### 5. Migrasi SQL (File Disk & Embedded)

File migrasi disimpan di `db/migrations/` (bernomor `*.sql`, misal `0001_create_users.sql`).

```bash
syathir db init-system        # generate migrasi resmi tabel sistem PostgreSQL
syathir add migration create_orders
syathir db migrate
syathir db status
syathir db rollback --steps 1
syathir db fresh --seed
```

Untuk **deployment single-binary**, tanam migrasi langsung saat compile:

```rust
let migrator = Migrator::from_embedded(&[
    ("0001_init.sql", include_str!("../db/migrations/0001_init.sql")),
]);
migrator.up(&db).await?;
```

### 6. SQL Seeder Transaksional (`SqlSeeder`)

Seeder disimpan di `db/seeders/*.sql`. Syathir mencatat seeder yang sudah jalan di tabel `syathir_seeders`, membungkusnya dalam transaksi, dan memakai PostgreSQL advisory lock agar aman saat multi-instance boot bersamaan.

```bash
syathir add seeder catalog_defaults
syathir db seed               # jalankan seeder yang belum pernah jalan
syathir db seed --force       # jalankan ulang semua seeder
syathir db setup              # migrate + seed dalam satu perintah
```

Tanam seeder untuk single-binary:

```rust
let seeder = SqlSeeder::from_embedded(&[
    ("0001_catalog.sql", include_str!("../db/seeders/0001_catalog.sql")),
]);
seeder.run(&db, false).await?;
```

> **Catatan:** Untuk role & permission RBAC, gunakan `syathir::auth::RbacSeeder` (typed, tanpa raw SQL), dan untuk membuat akun admin gunakan `syathir auth create-admin` (hash Argon2id, tanpa password plaintext di repo). Lihat [AUTH_AND_RBAC.md](AUTH_AND_RBAC.md).

### 7. ClickHouse OLAP (`features = ["clickhouse"]`)

```rust
use syathir::prelude::*;

let ch = ClickHouseClient::from_env()?;
let rows: Vec<DailySales> = ch.query("SELECT day, total FROM daily_sales", &[]).await?;
```

Generate DDL ClickHouse via CLI: `syathir clickhouse --database analytics`.
