# Testing Guide

[English](#english) | [Bahasa Indonesia](#bahasa-indonesia)

---

## English

### 1. Enable the `testing` Feature

Add `testing` in `[dev-dependencies]` so test helpers never bloat your release binary:

```toml
[dev-dependencies]
syathir = { version = "3.2.0", features = ["testing"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

### 2. HTTP Integration Testing (`TestClient` & `TestResponse`)

`TestClient` executes requests directly against your Axum `Router` in-process (no TCP port binding required):

```rust
use syathir::prelude::*;
use syathir::testing::TestClient;

#[tokio::test]
async fn creates_and_lists_products() {
    let client = TestClient::new(my_app_router())
        .acting_as(User::new(1, "admin@example.com", "Admin").with_role("admin"))
        .with_csrf("test-csrf-token");

    let res = client
        .post_json("/api/v1/products", &json!({ "name": "Coffee", "price": 25000.0 }))
        .await;

    res.assert_created()
        .assert_json_path("data.name", &json!("Coffee"));
}
```

**`TestClient` helpers:**
- Auth & headers: `.acting_as(user)`, `.guest()`, `.with_token(jwt)`, `.with_header(k, v)`, `.with_cookie(k, v)`, `.with_cookies_from(&resp)`, `.with_csrf(token)`
- Requests: `.get(path)`, `.post(path)`, `.post_json(path, &body)`, `.put_json(path, &body)`, `.patch_json(path, &body)`, `.delete(path)`, `.get_sse(path, max_bytes, timeout)`

**`TestResponse` assertions:**
- Status: `.assert_ok()`, `.assert_created()`, `.assert_no_content()`, `.assert_bad_request()`, `.assert_unauthorized()`, `.assert_forbidden()`, `.assert_not_found()`, `.assert_unprocessable()`, `.assert_status(code)`, `.assert_redirect(location)`
- Body & headers: `.assert_json(val)`, `.assert_json_path("a.b.0", &val)`, `.assert_json_missing("secret")`, `.assert_header(k, v)`, `.assert_see("text")`

### 3. Database Test Helpers (`refresh_database`)

Create a fresh, migrated test database in one line:

```rust
use syathir::testing::{refresh_database, refresh_database_embedded, refresh_database_url};

// In-memory SQLite + disk migrations (requires `features = ["testing", "sqlite"]`)
let db = refresh_database("db/migrations").await?;

// In-memory SQLite + embedded migrations
let db = refresh_database_embedded(&[("0001_init.sql", include_str!("../db/migrations/0001_init.sql"))]).await?;

// PostgreSQL / SQLite / MySQL test URL
let db = refresh_database_url(&std::env::var("TEST_DATABASE_URL")?, "db/migrations").await?;
```

### 4. Built-In Service Fakes (Zero External Dependencies)

| Subsystem | Fake / In-Memory Driver |
|---|---|
| Cache | `CacheFake` / `MemoryDriver` |
| Events | `EventFake` |
| Search | `SearchFake` / `MemoryEngine` |
| Feature Flags | `FeatureFake` / `MemoryFeatureDriver` |
| HTTP Client | `HttpFake` |
| Queue | `MemoryQueue` |
| Storage | `MemoryDisk` |
| Auth / RBAC | `MemoryUserProvider`, `MemoryTokenStore`, `MemoryTotpStore`, `MemoryPasskeyStore` |

### 5. Running Tests & Security Audit

```bash
cargo test --workspace
syathir doctor   # includes cargo-audit CVE check
```

---

## Bahasa Indonesia

### 1. Aktifkan Feature `testing`

Tambahkan `testing` di `[dev-dependencies]` agar helper test tidak ikut masuk ke binary production:

```toml
[dev-dependencies]
syathir = { version = "3.2.0", features = ["testing"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

### 2. Integration Test HTTP (`TestClient` & `TestResponse`)

`TestClient` menjalankan request langsung ke `Router` Axum di memori (tanpa perlu membuka port TCP):

```rust
use syathir::prelude::*;
use syathir::testing::TestClient;

#[tokio::test]
async fn creates_and_lists_products() {
    let client = TestClient::new(my_app_router())
        .acting_as(User::new(1, "admin@example.com", "Admin").with_role("admin"))
        .with_csrf("test-csrf-token");

    let res = client
        .post_json("/api/v1/products", &json!({ "name": "Kopi", "price": 25000.0 }))
        .await;

    res.assert_created()
        .assert_json_path("data.name", &json!("Kopi"));
}
```

**Helper `TestClient`:**
- Auth & header: `.acting_as(user)`, `.guest()`, `.with_token(jwt)`, `.with_header(k, v)`, `.with_cookie(k, v)`, `.with_cookies_from(&resp)`, `.with_csrf(token)`
- Request: `.get(path)`, `.post(path)`, `.post_json(path, &body)`, `.put_json(path, &body)`, `.patch_json(path, &body)`, `.delete(path)`, `.get_sse(path, max_bytes, timeout)`

**Assertion `TestResponse`:**
- Status: `.assert_ok()`, `.assert_created()`, `.assert_no_content()`, `.assert_bad_request()`, `.assert_unauthorized()`, `.assert_forbidden()`, `.assert_not_found()`, `.assert_unprocessable()`, `.assert_status(code)`, `.assert_redirect(location)`
- Body & header: `.assert_json(val)`, `.assert_json_path("a.b.0", &val)`, `.assert_json_missing("secret")`, `.assert_header(k, v)`, `.assert_see("teks")`

### 3. Helper Database Test (`refresh_database`)

Buat database test fresh yang sudah termigrasi dalam 1 baris:

```rust
use syathir::testing::{refresh_database, refresh_database_embedded, refresh_database_url};

// SQLite in-memory + migrasi dari disk (butuh `features = ["testing", "sqlite"]`)
let db = refresh_database("db/migrations").await?;

// SQLite in-memory + migrasi embedded
let db = refresh_database_embedded(&[("0001_init.sql", include_str!("../db/migrations/0001_init.sql"))]).await?;

// URL database test (PostgreSQL / SQLite / MySQL)
let db = refresh_database_url(&std::env::var("TEST_DATABASE_URL")?, "db/migrations").await?;
```

### 4. Service Fake Bawaan (Tanpa Redis/Postgres/Internet)

| Subsistem | Fake / In-Memory Driver |
|---|---|
| Cache | `CacheFake` / `MemoryDriver` |
| Events | `EventFake` |
| Search | `SearchFake` / `MemoryEngine` |
| Feature Flags | `FeatureFake` / `MemoryFeatureDriver` |
| HTTP Client | `HttpFake` |
| Queue | `MemoryQueue` |
| Storage | `MemoryDisk` |
| Auth / RBAC | `MemoryUserProvider`, `MemoryTokenStore`, `MemoryTotpStore`, `MemoryPasskeyStore` |

### 5. Menjalankan Test, Benchmark & Production Soak

```bash
cargo test --workspace
cargo bench -p syathir --features "full,testing" --bench hot_paths
SOAK_DURATION_SECS=30 cargo test --release -p syathir --features "full,testing" --test prod_soak_sustain -- --test-threads=1 --nocapture
syathir doctor   # sekaligus menjalankan cek CVE cargo-audit
```
