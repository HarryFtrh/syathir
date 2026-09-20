# Syathir

**Precision in motion.** Opinionated modular web application framework for Rust on Axum.

**[docs/GUIDE.md](docs/GUIDE.md)** — panduan lengkap dan happy path.

---

## Quick Start

### Skenario 1: Menggunakan CLI Scaffolding
Install CLI (`syathir` & `cargo-syathir`):
```bash
cargo install --path crates/syathir-cli
cargo syathir new myapp
cd myapp && cargo run
```
Atau langsung via binary tanpa install:
```bash
cargo run -p syathir-cli -- new myapp
cd myapp && cargo run
```

### Skenario 2: Menambahkan ke Proyek yang Sudah Ada
Jika dari crates.io:
```bash
cargo new myapp && cd myapp
cargo add syathir
```
Jika dari repository lokal / monorepo:
```toml
[dependencies]
syathir = { path = "../syathir/crates/syathir" }
# Atau minimalis (HTTP only tanpa DB/Mail/Queue):
# syathir = { path = "../syathir/crates/syathir", default-features = false, features = ["http"] }
```

---

## Contoh Kode Aplikasi (`src/main.rs`)

```rust
use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let auth = Auth::memory_user("dev@localhost", "Dev", "password");

    App::new()
        .route("/", get(|| async { Json(serde_json::json!({ "status": "ok" })) }))
        .with_auth(auth)   // Mounts POST /auth/login · GET /auth/me · POST /auth/logout
        .serve()
        .await
}
```

---

## Contoh Aplikasi Nyata (Modular Monolith)

```bash
cargo run -p syathir-shop   # Toko online: Users · Orders · Payments dengan database SQLite/PostgreSQL
```

## License

[MIT](LICENSE)
