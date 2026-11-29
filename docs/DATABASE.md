# Database Drivers & Persistence / Driver Database & Persistensi

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### Overview
Syathir integrates **SeaORM** (powered by `sqlx` under the hood) for robust, asynchronous database persistence. Drivers are configured via Cargo features on `syathir-orm` to keep your compiled binaries lean:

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

### SQL Migrations
Migrations in Syathir are managed as deterministic SQL files (`-- migrate:up` and `-- migrate:down`) within the `migrations/` directory:
- Executed via `syathir migrate`.
- Tracked atomically in the internal `syathir_migrations` table.
- If `DATABASE_URL` targets an engine without the corresponding driver compiled in, Syathir returns an actionable configuration error explicitly naming the missing Cargo feature.

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### Gambaran Umum
Syathir mengintegrasikan **SeaORM** (berbasis `sqlx`) untuk persistensi data asynchronous yang tangguh dan bertipe aman. Driver database dikonfigurasi melalui Cargo features pada `syathir-orm` agar ukuran file binary tetap ramping dan efisien:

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

### Migrasi Database SQL
Migrasi pada Syathir dikelola dalam bentuk file SQL deterministik (`-- migrate:up` dan `-- migrate:down`) di dalam direktori `migrations/`:
- Dijalankan menggunakan perintah `syathir migrate`.
- Dicatat secara atomik di dalam tabel penelusuran `syathir_migrations`.
- Jika `DATABASE_URL` mengarah ke engine yang fiturnya belum dikompilasi ke dalam binary, Syathir akan menampilkan error konfigurasi yang jelas dengan menyebutkan nama fitur Cargo yang perlu diaktifkan.
