# Database drivers

Syathir uses **SeaORM** (sqlx under the hood). Drivers are **Cargo features** on `syathir-orm` — compile only what you need.

| Feature | Default | URL examples |
|---------|---------|--------------|
| `sqlite` | yes | `sqlite:database/app.sqlite?mode=rwc` · `sqlite::memory:` |
| `postgres` | yes | `postgres://user:pass@localhost:5432/syathir` |
| `mysql` | no | `mysql://user:pass@localhost:3306/syathir` |
| `full` | no | all three |

```toml
# Cargo.toml (app)
syathir = { path = "../syathir/crates/syathir" }
# or pin orm drivers:
syathir-orm = { path = "../syathir/crates/syathir-orm", features = ["sqlite", "mysql"] }
```

```rust
use syathir::orm::{Db, DbOptions};
use std::time::Duration;

// From DATABASE_URL / .env (CLI migrate already does this)
let db = Db::connect(&std::env::var("DATABASE_URL")?).await?;

// Explicit driver helpers
let db = Db::sqlite("database/app.sqlite").await?;
// let db = Db::postgres("user:pass@localhost:5432/syathir").await?;
// let db = Db::mysql("user:pass@localhost:3306/syathir").await?; // needs feature mysql

// Pool knobs
let db = Db::connect_with(
    "postgres://localhost/syathir",
    DbOptions::default()
        .max_connections(20)
        .connect_timeout(Duration::from_secs(5)),
).await?;

db.ping().await?;
```

Migrations stay SQL-file based (`-- migrate:up` / `-- migrate:down`) via `syathir migrate`. Tracking table: `syathir_migrations`.

If you point `DATABASE_URL` at MySQL but the binary was built without `mysql`, Syathir returns a clear config error naming the missing feature.
