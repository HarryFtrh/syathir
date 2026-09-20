# Syathir

<p align="center">
  <strong>Precision in motion.</strong><br>
  Opinionated modular web application framework for Rust on Axum.<br>
  <em>Framework aplikasi web modular berbasis Rust dan Axum dengan konvensi ketat dan presisi tinggi.</em>
</p>

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### Overview
Syathir is an opinionated, high-performance web framework designed for teams who want clear conventions on top of **Axum**. It prioritizes a **Modular Monolith First** architecture: a single deployment unit, clean bounded contexts, compile-time type safety, and painless future microservice extraction.

- **[Documentation Index](docs/README.md)** — Complete framework documentation.
- **[Getting Started Guide](docs/GUIDE.md)** — The official happy path guide.
- **[Architecture & Spec](docs/ARCHITECTURE.md)** — Core paradigms and design principles.

### Quick Start

#### Scenario 1: Using the Syathir CLI Scaffolding
Install the CLI (`syathir` and `cargo-syathir`):
```bash
cargo install --path crates/syathir-cli
cargo syathir new myapp
cd myapp && cargo run
```
Or run directly via Cargo without global installation:
```bash
cargo run -p syathir-cli -- new myapp
cd myapp && cargo run
```

#### Scenario 2: Adding to an Existing Project
From crates.io:
```bash
cargo new myapp && cd myapp
cargo add syathir
```
From a local repository or monorepo:
```toml
[dependencies]
syathir = { path = "../syathir/crates/syathir" }
# Minimal build (HTTP only, omitting DB, Mail, and Queue):
# syathir = { path = "../syathir/crates/syathir", default-features = false, features = ["http"] }
```

### Application Code Example (`src/main.rs`)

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

### Reference Application (Modular Monolith)

```bash
cargo run -p syathir-shop   # E-commerce store: Users · Orders · Payments with SQLite/PostgreSQL
```

### License
[MIT](LICENSE)

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### Gambaran Umum
Syathir adalah framework web berperforma tinggi yang dirancang untuk tim yang menginginkan konvensi terstruktur dan jelas di atas **Axum**. Syathir mengadopsi arsitektur **Modular Monolith First**: satu unit deployment mandiri, batas domain (*bounded contexts*) yang terisolasi ketat, keamanan tipe pada level kompilasi, serta jalur ekstraksi microservice yang mulus saat dibutuhkan.

- **[Indeks Dokumentasi](docs/README.md)** — Dokumentasi lengkap framework.
- **[Panduan Memulai](docs/GUIDE.md)** — Panduan langkah demi langkah (*happy path*).
- **[Arsitektur & Spesifikasi](docs/ARCHITECTURE.md)** — Paradigma inti dan prinsip desain.

### Panduan Cepat

#### Skenario 1: Menggunakan CLI Scaffolding
Pasang CLI (`syathir` dan `cargo-syathir`):
```bash
cargo install --path crates/syathir-cli
cargo syathir new myapp
cd myapp && cargo run
```
Atau jalankan langsung melalui Cargo tanpa instalasi global:
```bash
cargo run -p syathir-cli -- new myapp
cd myapp && cargo run
```

#### Skenario 2: Menambahkan ke Proyek yang Sudah Ada
Dari crates.io:
```bash
cargo new myapp && cd myapp
cargo add syathir
```
Dari repositori lokal atau monorepo:
```toml
[dependencies]
syathir = { path = "../syathir/crates/syathir" }
# Build minimalis (hanya HTTP tanpa DB, Mail, dan Queue):
# syathir = { path = "../syathir/crates/syathir", default-features = false, features = ["http"] }
```

### Contoh Kode Aplikasi (`src/main.rs`)

```rust
use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let auth = Auth::memory_user("dev@localhost", "Dev", "password");

    App::new()
        .route("/", get(|| async { Json(serde_json::json!({ "status": "ok" })) }))
        .with_auth(auth)   // Memasang POST /auth/login · GET /auth/me · POST /auth/logout
        .serve()
        .await
}
```

### Contoh Aplikasi Nyata (Modular Monolith)

```bash
cargo run -p syathir-shop   # Toko daring: Users · Orders · Payments dengan database SQLite/PostgreSQL
```

### Lisensi
[MIT](LICENSE)
