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
DATABASE_REPLICA_URL=postgres://postgres:postgres@10.0.0.2:5432/myapp
DB_MAX_CONNECTIONS=20
DB_MIN_CONNECTIONS=2
DB_CONNECT_TIMEOUT=10
DB_LOGGING=false
DB_AUTO_ENSURE_TABLES=false   # defaults to false in APP_ENV=production
```

Inject `Db` (primary) or `ReplicatedDb` (routes `.read()` to replica and `.write()` to primary) in handlers:

```rust
use syathir::prelude::*;

pub async fn list_orders(Extension(db): Extension<ReplicatedDb>) -> ApiResult<Json<Vec<Order>>> {
    let rows = Order::query().order_desc("id").all(db.read()).await?;
    Ok(ok(rows))
}
```

### 3. Models, Query Builder & Pagination

```rust
use syathir::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow, Record)]
#[syathir(table = "products")]
pub struct Product {
    pub id: i64,
    pub sku: String,
    pub name: String,
    pub price: f64,
    pub active: bool,
}

// Fluent query builder
let active = Product::query()
    .where_eq("active", true)
    .where_gte("price", 10_000.0)
    .order_desc("id")
    .paginate(1, 20, &db)
    .await?;

// Cursor / keyset pagination for large tables
let page = Product::query().cursor_paginate(cursor, 50, &db).await?;
```

**Built-in ORM capabilities:**
- **Eager loading** (anti N+1): `preload_belongs_to`, `preload_has_many`, `preload_many_to_many`, `preload_morph_many`, plus `QueryProfiler` & `NPlusOneAlert`.
- **Soft deletes**: `SoftDeletable`, `SoftDeleteQuery`.
- **Global & tenant scopes**: `GlobalScope`, `ScopedDb`, `ScopedTx`.
- **Field-level encryption & blind index**: `encrypt_field`, `decrypt_field`, `blind_index`, `EncryptionKeyring`.
- **PostgreSQL native**: `pg_copy_csv_in` (bulk COPY), `pg_notify`, `PgEventListener` (`LISTEN`/`NOTIFY`).

### 4. Transactions

```rust
let tx = db.begin().await?;
// execute queries against &tx
tx.commit().await?; // auto-rolls back on drop if not committed
```

### 5. SQL Migrations (Disk & Embedded)

Migrations live in `database/migrations/` (numbered `*.sql`, e.g. `0001_create_users.sql`).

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
let migrator = Migrator::from_embedded([
    ("0001_init.sql", include_str!("../database/migrations/0001_init.sql")),
]);
migrator.run(&db).await?;
```

### 6. Transactional SQL Seeders (`SqlSeeder`)

Seeders live in `database/seeders/*.sql`. Syathir tracks applied seeders in `syathir_seeders`, wraps each run in a transaction, and acquires a PostgreSQL advisory lock so concurrent boots never collide.

```bash
syathir add seeder catalog_defaults
syathir db seed               # runs pending seeders
syathir db seed --force       # re-runs all seeders
syathir db setup              # migrate + seed in one command
```

Embed seeders for single-binary deployments:

```rust
let seeder = SqlSeeder::from_embedded([
    ("0001_catalog.sql", include_str!("../database/seeders/0001_catalog.sql")),
]);
seeder.run(&db).await?;
```

> **Note:** For RBAC roles/permissions, use the typed `syathir::auth::RbacSeeder` (0 raw SQL) and for admin accounts use `syathir auth create-admin` (Argon2id hashed, zero plaintext passwords in repo). See [AUTH_AND_RBAC.md](AUTH_AND_RBAC.md).

### 7. ClickHouse OLAP (`features = ["clickhouse"]`)

```rust
use syathir::prelude::*;

let ch = ClickHouseClient::new(ClickHouseConfig::from_env()?);
let rows: Vec<DailySales> = ch.query("SELECT day, total FROM daily_sales").fetch_all().await?;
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
DATABASE_REPLICA_URL=postgres://postgres:postgres@10.0.0.2:5432/myapp
DB_MAX_CONNECTIONS=20
DB_MIN_CONNECTIONS=2
DB_CONNECT_TIMEOUT=10
DB_LOGGING=false
DB_AUTO_ENSURE_TABLES=false   # otomatis false saat APP_ENV=production
```

Inject `Db` (primary) atau `ReplicatedDb` (`.read()` ke replica, `.write()` ke primary) di handler:

```rust
use syathir::prelude::*;

pub async fn list_orders(Extension(db): Extension<ReplicatedDb>) -> ApiResult<Json<Vec<Order>>> {
    let rows = Order::query().order_desc("id").all(db.read()).await?;
    Ok(ok(rows))
}
```

### 3. Model, Query Builder & Pagination

```rust
use syathir::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow, Record)]
#[syathir(table = "products")]
pub struct Product {
    pub id: i64,
    pub sku: String,
    pub name: String,
    pub price: f64,
    pub active: bool,
}

// Query builder fluent
let active = Product::query()
    .where_eq("active", true)
    .where_gte("price", 10_000.0)
    .order_desc("id")
    .paginate(1, 20, &db)
    .await?;

// Cursor / keyset pagination untuk tabel besar
let page = Product::query().cursor_paginate(cursor, 50, &db).await?;
```

**Kemampuan ORM bawaan:**
- **Eager loading** (anti N+1): `preload_belongs_to`, `preload_has_many`, `preload_many_to_many`, `preload_morph_many`, plus `QueryProfiler` & `NPlusOneAlert`.
- **Soft delete**: `SoftDeletable`, `SoftDeleteQuery`.
- **Global & tenant scope**: `GlobalScope`, `ScopedDb`, `ScopedTx`.
- **Enkripsi kolom & blind index**: `encrypt_field`, `decrypt_field`, `blind_index`, `EncryptionKeyring`.
- **Fitur native PostgreSQL**: `pg_copy_csv_in` (bulk COPY), `pg_notify`, `PgEventListener` (`LISTEN`/`NOTIFY`).

### 4. Transaksi Database

```rust
let tx = db.begin().await?;
// jalankan query terhadap &tx
tx.commit().await?; // otomatis rollback jika drop sebelum commit
```

### 5. Migrasi SQL (File Disk & Embedded)

File migrasi disimpan di `database/migrations/` (bernomor `*.sql`, misal `0001_create_users.sql`).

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
let migrator = Migrator::from_embedded([
    ("0001_init.sql", include_str!("../database/migrations/0001_init.sql")),
]);
migrator.run(&db).await?;
```

### 6. SQL Seeder Transaksional (`SqlSeeder`)

Seeder disimpan di `database/seeders/*.sql`. Syathir mencatat seeder yang sudah jalan di tabel `syathir_seeders`, membungkusnya dalam transaksi, dan memakai PostgreSQL advisory lock agar aman saat multi-instance boot bersamaan.

```bash
syathir add seeder catalog_defaults
syathir db seed               # jalankan seeder yang belum pernah jalan
syathir db seed --force       # jalankan ulang semua seeder
syathir db setup              # migrate + seed dalam satu perintah
```

Tanam seeder untuk single-binary:

```rust
let seeder = SqlSeeder::from_embedded([
    ("0001_catalog.sql", include_str!("../database/seeders/0001_catalog.sql")),
]);
seeder.run(&db).await?;
```

> **Catatan:** Untuk role & permission RBAC, gunakan `syathir::auth::RbacSeeder` (typed, tanpa raw SQL), dan untuk membuat akun admin gunakan `syathir auth create-admin` (hash Argon2id, tanpa password plaintext di repo). Lihat [AUTH_AND_RBAC.md](AUTH_AND_RBAC.md).

### 7. ClickHouse OLAP (`features = ["clickhouse"]`)

```rust
use syathir::prelude::*;

let ch = ClickHouseClient::new(ClickHouseConfig::from_env()?);
let rows: Vec<DailySales> = ch.query("SELECT day, total FROM daily_sales").fetch_all().await?;
```

Generate DDL ClickHouse via CLI: `syathir clickhouse --database analytics`.
